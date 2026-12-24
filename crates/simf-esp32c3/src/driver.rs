//! Espressif's Wi-Fi driver, answered at its boundary. A program carries the driver as a
//! library of compiled functions (`esp_wifi_start`, ...) that talk to undocumented radio
//! registers. SimF runs none of them: when the core reaches one, SimF does what its
//! documentation says and returns, as [`crate::rom`] does for the ROM's functions.
//!
//! - **Finding them**: by name, in the ELF's symbols ([`functions`]). Each one's first
//!   instruction is replaced by `c.ebreak` in the program's copy in memory, so that the
//!   fast path leaves it to [`Esp32c3::step`], which never runs it.
//! - **Calling the program back**: the driver reports by calling functions the program
//!   gave it (the `wifi_osi_funcs_t` table, the receive callbacks), from inside a call or
//!   from its interrupt, source 0. SimF sets the arguments and the return address,
//!   [`BACK`], and goes on when the core arrives there. Meanwhile it keeps [`FRAME`]
//!   bytes of the program's stack, as the driver's own code would (more).
//! - **What it means**: SimF's model of the driver, not the driver. The structures and
//!   the numbers are those of Espressif's header, as the esp-wifi-sys-esp32c3 crate 0.3.0
//!   gives them (include.rs); what a call does, [`crate::radio`] says.
//! - **Time**: [`CALL`] cycles a call, [`GO_ON`] each time the program returns to it and
//!   [`INTERRUPT`] an interrupt, all assumed.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use simf_core::{NetworkInput, NetworkOutput, Side};
use simf_mcu::Ticks;
use simf_riscv::{Class, Elf, Step, StepKind, SymbolKind};

use crate::chip::Esp32c3;
use crate::error::Esp32c3Error;
use crate::map;
use crate::radio::{
    ApConfig, BSSID, Event, Found, Network, RSSI, Radio, Ready, StationConfig, err,
};

/// Where the program's functions return to SimF, and where the driver's interrupt
/// handler is: addresses in the ROM where Espressif's has no function.
const BACK: u32 = 0x4005_FFF0;
const ISR: u32 = 0x4005_FFE0;

const CALL: u64 = 200;
const GO_ON: u64 = 20;
const INTERRUPT: u64 = 100;

/// The stack SimF takes while it calls the program: an event's data at its bottom.
const FRAME: u32 = 128;

/// `c.ebreak`.
pub(crate) const STOP: [u8; 2] = [0x02, 0x90];

/// `wifi_osi_funcs_t`, by its words: those SimF uses, and the two that tell its version.
mod osi {
    pub(super) const VERSION: u32 = 0;
    pub(super) const SET_ISR: u32 = 4;
    pub(super) const INTS_ON: u32 = 5;
    pub(super) const MALLOC: u32 = 43;
    pub(super) const FREE: u32 = 44;
    pub(super) const EVENT_POST: u32 = 45;
    pub(super) const MAGIC: u32 = 119;
    /// ESP_WIFI_OS_ADAPTER_VERSION and ESP_WIFI_OS_ADAPTER_MAGIC.
    pub(super) const KNOWN: (u32, u32) = (9, 0xDEAD_BEAF);
}

/// The CPU interrupt SimF gives the driver, as a bit of `_ints_on`'s mask. (Its source is 0,
/// WIFI_MAC.)
const INTERRUPT_BIT: u32 = 1 << 1;

/// The names of the driver's functions (and of the PHY's, the coexistence's and
/// Bluetooth's, in the same libraries).
const PREFIXES: [&str; 11] = [
    "esp_wifi_",
    "esp_supplicant_",
    "esp_now_",
    "esp_mesh_",
    "esp_eap_",
    "esp_coex_",
    "coex_",
    "phy_",
    "register_chipv7_phy",
    "btdm_",
    "API_vhci",
];

/// The functions whose presence tells that the program has the driver: Wi-Fi's and
/// Bluetooth's first ones.
const WIFI: &str = "esp_wifi_init_internal";
const BLUETOOTH: &str = "btdm_controller_init";

/// Answered with ESP_OK and nothing else: the radio's own set-up, whose effects SimF does
/// not model.
const NOTHING: [&str; 13] = [
    "esp_supplicant_deinit",
    "esp_supplicant_init",
    "esp_wifi_internal_set_log_level",
    "esp_wifi_internal_update_mac_time",
    "phy_bbpll_en_usb",
    "phy_close_rf",
    "phy_dig_reg_backup",
    "phy_eco_version_sel",
    "phy_init_param_set",
    "phy_wakeup_init",
    "phy_wifi_enable_set",
    "phy_xpd_tsens",
    "register_chipv7_phy",
];

/// Settings SimF takes and does nothing with, which fail before
/// `esp_wifi_init_internal`.
const SETTINGS: [&str; 6] = [
    "esp_wifi_set_band_mode",
    "esp_wifi_set_bandwidths",
    "esp_wifi_set_country",
    "esp_wifi_set_max_tx_power",
    "esp_wifi_set_protocols",
    "esp_wifi_set_ps",
];

/// The driver's functions in `elf`, by address: none if it has no driver. An address
/// that also has a name of the program's own (esp-radio's `__esp_radio_...`, linked under
/// the driver's names) is not the driver's.
pub(crate) fn functions(elf: &Elf) -> BTreeMap<u32, String> {
    let has = |name| elf.symbols.iter().any(|s| s.name == name);
    if !has(WIFI) && !has(BLUETOOTH) {
        return BTreeMap::new();
    }
    let mut names = BTreeMap::new();
    let mut own = Vec::new();
    for s in &elf.symbols {
        let runs = map::IROM.contains(s.value) || map::SRAM1_IBUS.contains(s.value);
        if s.kind != SymbolKind::Function || s.absolute || !runs {
            continue;
        }
        if s.name.starts_with("__esp_") {
            own.push(s.value);
        } else if PREFIXES.iter().any(|p| s.name.starts_with(p)) {
            // Of several names, one SimF answers.
            let name = names.entry(s.value).or_insert_with(|| s.name.clone());
            if !answered(name) && answered(&s.name) {
                name.clone_from(&s.name);
            }
        }
    }
    names.retain(|at, _| !own.contains(at));
    names
}

fn answered(name: &str) -> bool {
    NOTHING.contains(&name) || SETTINGS.contains(&name) || ANSWERED.contains(&name)
}

/// The other functions SimF answers, in [`Esp32c3::answer`].
const ANSWERED: [&str; 26] = [
    WIFI,
    "esp_wifi_clear_ap_list",
    "esp_wifi_connect_internal",
    "esp_wifi_deinit_internal",
    "esp_wifi_disconnect_internal",
    "esp_wifi_get_bandwidths",
    "esp_wifi_get_channel",
    "esp_wifi_get_config",
    "esp_wifi_get_mode",
    "esp_wifi_internal_free_rx_buffer",
    "esp_wifi_internal_reg_rxcb",
    "esp_wifi_internal_tx",
    "esp_wifi_scan_get_ap_num",
    "esp_wifi_scan_get_ap_record",
    "esp_wifi_scan_start",
    "esp_wifi_set_channel",
    "esp_wifi_set_config",
    "esp_wifi_set_mode",
    "esp_wifi_set_tx_done_cb",
    "esp_wifi_sta_get_ap_info",
    "esp_wifi_sta_get_rssi",
    "esp_wifi_start",
    "esp_wifi_stop",
    // The same without esp-radio's detour, for other programs.
    "esp_wifi_connect",
    "esp_wifi_disconnect",
    "esp_wifi_scan_stop",
];

/// One thing to do in the program, in turn.
#[derive(Debug, Clone)]
enum Op {
    /// Call the function at an address.
    Call(u32, [u32; 4]),
    /// Post an event through `_event_post`.
    Event(u32, Vec<u8>),
    /// Ask `_malloc` for a received frame's buffer.
    Frame(Side, Vec<u8>),
    /// Put the frame in the buffer just given, and call the receive callback.
    Give(Side, Vec<u8>),
}

/// A call into the program under way, by the stack pointer SimF left it.
#[derive(Debug, Clone)]
struct Nest {
    /// Where the driver's function returns, and what.
    ra: u32,
    result: u32,
    ops: VecDeque<Op>,
}

/// The driver's own state, beside the radio's.
#[derive(Debug, Clone, Default)]
struct Calls {
    nests: BTreeMap<u32, Nest>,
    /// `wifi_osi_funcs_t`'s address.
    osi: u32,
    /// The program's callbacks: received frames, by interface; a sent one.
    receive: [u32; 2],
    sent: u32,
    /// The interfaces' settings as the program gave them, for `esp_wifi_get_config`.
    config: [Vec<u8>; 2],
}

/// The driver a program has.
#[derive(Clone)]
pub(crate) struct Driver {
    functions: Arc<BTreeMap<u32, String>>,
    pub(crate) radio: Radio,
    calls: Calls,
}

/// Not what it holds: the networks' passwords are in it.
impl std::fmt::Debug for Driver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

impl Driver {
    pub(crate) fn new(functions: &Arc<BTreeMap<u32, String>>) -> Option<Box<Driver>> {
        (!functions.is_empty()).then(|| {
            Box::new(Driver {
                functions: Arc::clone(functions),
                radio: Radio::default(),
                calls: Calls::default(),
            })
        })
    }

    /// Whether the program has the Wi-Fi driver (not Bluetooth's alone).
    fn wifi(&self) -> bool {
        self.functions.values().any(|name| name == WIFI)
    }
}

/// `wifi_config_t`'s size: the larger of its members', the station's.
const CONFIG: u32 = 184;
/// `wifi_ap_record_t`'s size.
const RECORD: usize = 92;

/// wifi_interface_t: the interface `n` names.
fn side(n: u32) -> Result<Side, u32> {
    match n {
        0 => Ok(Side::Station),
        1 => Ok(Side::AccessPoint),
        _ => Err(err::IF),
    }
}

fn number(side: Side) -> u32 {
    match side {
        Side::Station => 0,
        Side::AccessPoint => 1,
    }
}

/// The text in a field: up to its first zero.
fn field(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().copied().take_while(|b| *b != 0).collect()
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// `wifi_sta_config_t`.
fn station_config(bytes: &[u8]) -> StationConfig {
    StationConfig {
        ssid: field(&bytes[..32]),
        password: field(&bytes[32..96]),
        threshold: word(bytes, 120),
    }
}

/// `wifi_ap_config_t`.
fn ap_config(bytes: &[u8]) -> ApConfig {
    let len = usize::from(bytes[96]).min(32);
    ApConfig {
        ssid: if len == 0 {
            field(&bytes[..32])
        } else {
            bytes[..len].to_vec()
        },
        password: field(&bytes[32..96]),
        channel: bytes[97],
        authmode: word(bytes, 100),
        max_connection: bytes[105],
    }
}

/// A name in 32 bytes, zeros after it, and its length.
fn ssid(name: &[u8]) -> ([u8; 32], u8) {
    let mut out = [0; 32];
    let n = name.len().min(32);
    out[..n].copy_from_slice(&name[..n]);
    (out, n as u8)
}

/// `wifi_ap_record_t`, what SimF does not say left 0.
fn record(found: &Found, channel: u8) -> Vec<u8> {
    /// wifi_cipher_type_t's none and CCMP.
    const CIPHER: [u32; 2] = [0, 4];
    let cipher = CIPHER[usize::from(found.authmode != 0)].to_le_bytes();
    let mut out = vec![0; RECORD];
    out[..6].copy_from_slice(&BSSID);
    out[6..38].copy_from_slice(&ssid(&found.ssid).0);
    out[39] = channel;
    out[44] = RSSI as u8;
    out[48..52].copy_from_slice(&found.authmode.to_le_bytes());
    out[52..56].copy_from_slice(&cipher);
    out[56..60].copy_from_slice(&cipher);
    out
}

/// An event's number (`wifi_event_t`) and its data (`wifi_event_..._t`).
fn event(event: &Event, channel: u8) -> (u32, Vec<u8>) {
    let device = |mac: &[u8; 6], aid: u8| [&mac[..], &[aid, 0]].concat();
    match event {
        Event::ScanDone { found } => (1, vec![0, 0, 0, 0, *found, 0, 0, 0]),
        Event::StationStart => (2, Vec::new()),
        Event::StationStop => (3, Vec::new()),
        Event::StationConnected(found) => {
            let (name, len) = ssid(&found.ssid);
            let mut data = name.to_vec();
            data.push(len);
            data.extend(BSSID);
            data.push(channel);
            data.extend(found.authmode.to_le_bytes());
            // The association number, 1.
            data.extend([1, 0, 0, 0]);
            (4, data)
        }
        Event::StationDisconnected { ssid: name, reason } => {
            let (name, len) = ssid(name);
            let mut data = name.to_vec();
            data.push(len);
            data.extend(BSSID);
            data.extend([*reason, RSSI as u8]);
            (5, data)
        }
        Event::ApStart => (12, Vec::new()),
        Event::ApStop => (13, Vec::new()),
        Event::ApJoined { mac, aid } => (14, device(mac, *aid)),
        Event::ApLeft { mac, aid, reason } => {
            let mut data = device(mac, *aid);
            data.extend([*reason, 0]);
            (15, data)
        }
        Event::ApWrongPassword { mac } => (45, mac.to_vec()),
    }
}

/// The event in words, for the simulation's log. No password is ever told.
fn words(event: &Event) -> Option<String> {
    let device = |mac: &[u8; 6]| {
        let hex: Vec<_> = mac.iter().map(|b| format!("{b:02x}")).collect();
        hex.join(":")
    };
    let name = |ssid: &[u8]| format!("\"{}\"", String::from_utf8_lossy(ssid));
    Some(match event {
        Event::ScanDone { .. } | Event::StationStart | Event::StationStop => return None,
        Event::StationConnected(found) => format!("Wi-Fi: joined {}", name(&found.ssid)),
        Event::StationDisconnected { ssid, reason } => {
            format!("Wi-Fi: off {} (reason {reason})", name(ssid))
        }
        Event::ApStart => "Wi-Fi: access point started".into(),
        Event::ApStop => "Wi-Fi: access point stopped".into(),
        Event::ApJoined { mac, .. } => format!("Wi-Fi: {} joined", device(mac)),
        Event::ApLeft { mac, .. } => format!("Wi-Fi: {} left", device(mac)),
        Event::ApWrongPassword { mac } => {
            format!("Wi-Fi: {} gave a wrong password", device(mac))
        }
    })
}

fn retired(cycles: u64) -> (Step, u64) {
    let step = Step {
        cycles: cycles as u32,
        kind: StepKind::Retired,
        class: Class::default(),
    };
    (step, cycles)
}

/// What a driver's function gives: its result, and what it does in the program before
/// it returns.
type Answer = Result<Vec<Op>, u32>;

const A0: usize = 10;

/// wifi_bandwidths_t: 20 MHz (WIFI_BW20) in both bands.
const BANDWIDTHS: [u8; 8] = [1, 0, 0, 0, 1, 0, 0, 0];

impl Esp32c3 {
    /// The Wi-Fi network the program's station finds: its name, and its password if it
    /// has one. Without this (`None`, as at the start) there is one of whatever name the
    /// program looks for, which takes any password. It lasts through resets. A network
    /// the station is on already, it stays on.
    pub fn set_wifi_network(&mut self, network: Option<(&str, Option<&str>)>) {
        let now = self.now;
        if let Some(driver) = &mut self.driver {
            // A connection due by now is to the network there was.
            driver.radio.settle(now);
            driver.radio.network = network.map(|(name, password)| Network {
                name: name.into(),
                password: password.map(str::to_string),
            });
        }
    }

    /// Whether the program can use a network, and why not.
    pub(crate) fn has_wifi(&self) -> Result<(), String> {
        match &self.driver {
            Some(driver) if driver.wifi() => Ok(()),
            _ if !self.firmware().has_symbols() => Err(
                "its program has no symbols, by which SimF finds the Wi-Fi driver in it: \
                 build it without `strip`"
                    .into(),
            ),
            _ => Err("its program has no Wi-Fi driver (esp-radio)".into()),
        }
    }

    /// The network outside does `input` at `at`.
    pub(crate) fn network_input(&mut self, input: NetworkInput, at: Ticks) {
        if let Some(driver) = &mut self.driver {
            driver.radio.receive(at, input);
            if let Some(next) = driver.radio.next() {
                self.soc.peripherals.expect_radio(next.max(at));
            }
        }
    }

    pub(crate) fn network_output(&mut self, out: &mut Vec<(Ticks, NetworkOutput)>) {
        if let Some(driver) = &mut self.driver {
            driver.radio.take(self.now, out);
        }
    }

    /// The radio stops now, by a reset.
    pub(crate) fn radio_off(&mut self) {
        if let Some(driver) = &mut self.driver {
            driver.radio.power_off(self.now);
            driver.calls = Calls::default();
            self.soc.peripherals.set_radio(self.now, None);
        }
    }

    /// Whether the core, about to run the instruction at `pc`, calls the driver there.
    /// (Asked at every step outside the fast path.)
    #[inline]
    pub(crate) fn at_driver(&self, pc: u32) -> bool {
        match &self.driver {
            Some(driver) => driver.functions.contains_key(&pc) && !self.hart.waiting(),
            None => false,
        }
    }

    /// If the core is at one of the driver's functions, or at an address of SimF's own
    /// for them: what running it gives.
    pub(crate) fn driver_step(&mut self, pc: u32) -> Option<Result<(Step, u64), Esp32c3Error>> {
        let driver = self.driver.as_mut()?;
        match pc {
            BACK => {
                let nest = driver.calls.nests.remove(&self.hart.x(2))?;
                let given = self.hart.x(A0);
                Some(self.go_on(nest, given).map(|()| retired(GO_ON)))
            }
            ISR if driver.calls.osi != 0 => {
                driver.radio.settle(self.now);
                let ready = driver.radio.take_ready();
                let ops = ready.into_iter().map(|r| self.hand_over(r)).collect();
                self.update_line();
                Some(self.leave(0, ops).map(|()| retired(INTERRUPT)))
            }
            _ => {
                let functions = Arc::clone(&driver.functions);
                let name = functions.get(&pc)?;
                driver.radio.settle(self.now);
                Some(self.answer(pc, name).map(|()| retired(CALL)))
            }
        }
    }

    /// The interrupt's line, after something changed in the radio.
    fn update_line(&mut self) {
        let next = self.driver.as_ref().and_then(|d| d.radio.next());
        self.soc.peripherals.set_radio(self.now, next);
    }

    fn hand_over(&mut self, ready: Ready) -> Op {
        let driver = self.driver.as_ref().expect("a driver that runs");
        match ready {
            Ready::Event(e) => self.post(&e),
            Ready::Frame(side, bytes) => Op::Frame(side, bytes),
            // wifi_tx_done_cb_t's (ifidx, data, data_len, txStatus). SimF has no copy of
            // the frame in the program's memory: null pointers.
            Ready::Sent(side, sent) => {
                Op::Call(driver.calls.sent, [number(side), 0, 0, u32::from(sent)])
            }
        }
    }

    /// The posting of an event, told of in the simulation's log.
    fn post(&mut self, e: &Event) -> Op {
        let channel = self.driver.as_ref().map_or(1, |d| d.radio.channel());
        let (id, data) = event(e, channel);
        if let Some(words) = words(e) {
            self.soc.peripherals.events.push((self.now, words));
        }
        Op::Event(id, data)
    }

    /// Runs the driver's function `name`: sets its result and goes back to the program,
    /// after what it does there.
    fn answer(&mut self, pc: u32, name: &str) -> Result<(), Esp32c3Error> {
        let a: [u32; 4] = std::array::from_fn(|k| self.hart.x(A0 + k));
        let unanswered = || Esp32c3Error::DriverFunction {
            pc,
            name: name.to_string(),
        };
        if name == WIFI {
            self.check_version(a[0])?;
        }
        // It would wait inside for the scan's end.
        if name == "esp_wifi_scan_start" && a[1] & 0xff != 0 {
            return Err(Esp32c3Error::DriverFunction {
                pc,
                name: format!("{name}, blocking"),
            });
        }
        if !answered(name) {
            return Err(unanswered());
        }
        let answer = self.function(name, a);
        self.update_line();
        match answer {
            Ok(ops) => self.leave(err::OK, ops.into()),
            Err(code) => self.leave(code, VecDeque::new()),
        }
    }

    /// The table of the program's functions must be the one SimF knows: another version
    /// may have them in another order.
    fn check_version(&self, config: u32) -> Result<(), Esp32c3Error> {
        let osi = self.word_at(config);
        let at = |n: u32| osi.and_then(|osi| self.word_at(osi.wrapping_add(4 * n)));
        match (at(osi::VERSION), at(osi::MAGIC)) {
            (Some(version), Some(magic)) if (version, magic) == osi::KNOWN => Ok(()),
            (version, _) => Err(Esp32c3Error::DriverVersion { found: version }),
        }
    }

    fn function(&mut self, name: &str, a: [u32; 4]) -> Answer {
        let now = self.now;
        if NOTHING.contains(&name) {
            return Ok(Vec::new());
        }
        let radio = &mut self.driver.as_mut().expect("a driver called").radio;
        if SETTINGS.contains(&name) {
            return radio.initialized().map(|()| Vec::new());
        }
        let mut events = Vec::new();
        match name {
            WIFI => {
                radio.init();
                let osi = self.word_at(a[0]).ok_or(err::INVALID_ARG)?;
                self.calls().osi = osi;
                return Ok(vec![
                    Op::Call(
                        self.program(osi::SET_ISR),
                        [INTERRUPT_BIT.trailing_zeros(), ISR, 0, 0],
                    ),
                    Op::Call(self.program(osi::INTS_ON), [INTERRUPT_BIT, 0, 0, 0]),
                ]);
            }
            "esp_wifi_deinit_internal" => {
                radio.deinit()?;
                // Its callbacks go with it; the table stays for buffers freed later.
                let osi = self.calls().osi;
                let nests = std::mem::take(&mut self.calls().nests);
                *self.calls() = Calls {
                    osi,
                    nests,
                    ..Calls::default()
                };
            }
            "esp_wifi_set_mode" => events = radio.set_mode(now, a[0])?,
            "esp_wifi_get_mode" => {
                radio.initialized()?;
                let mode = radio.mode();
                self.give(a[0], &mode.to_le_bytes())?;
            }
            "esp_wifi_start" => events = radio.start(now)?,
            "esp_wifi_stop" => events = radio.stop(now)?,
            "esp_wifi_set_config" => {
                radio.initialized()?;
                let side = side(a[0])?;
                let bytes = self.bytes_at(a[1], CONFIG).ok_or(err::INVALID_ARG)?;
                let radio = self.radio();
                match side {
                    Side::Station => radio.set_station(station_config(&bytes))?,
                    Side::AccessPoint => radio.set_ap(now, ap_config(&bytes))?,
                }
                self.calls().config[number(side) as usize] = bytes;
            }
            "esp_wifi_get_config" => {
                radio.initialized()?;
                let side = side(a[0])?;
                let mut bytes = self.calls().config[number(side) as usize].clone();
                bytes.resize(CONFIG as usize, 0);
                self.give(a[1], &bytes)?;
            }
            "esp_wifi_get_bandwidths" => {
                radio.initialized()?;
                side(a[0])?;
                self.give(a[1], &BANDWIDTHS)?;
            }
            "esp_wifi_get_channel" => {
                radio.initialized()?;
                let channel = radio.channel();
                self.give(a[0], &[channel])?;
                self.give(a[1], &[0; 4])?;
            }
            "esp_wifi_set_channel" => radio.set_channel(a[0] as u8)?,
            "esp_wifi_connect" | "esp_wifi_connect_internal" => radio.connect(now)?,
            "esp_wifi_disconnect" | "esp_wifi_disconnect_internal" => radio.disconnect(now)?,
            "esp_wifi_scan_start" => {
                // wifi_scan_config_t's first field: the name to look for, or null.
                let name = match a[0] {
                    0 => 0,
                    config => self.word_at(config).ok_or(err::INVALID_ARG)?,
                };
                let name = match name {
                    0 => None,
                    at => Some(field(&self.bytes_at(at, 33).ok_or(err::INVALID_ARG)?)),
                };
                self.radio().start_scan(now, name)?;
            }
            "esp_wifi_scan_stop" => radio.stop_scan(now)?,
            "esp_wifi_scan_get_ap_num" => {
                radio.started()?;
                let n = radio.found().len() as u16;
                self.give(a[0], &n.to_le_bytes())?;
            }
            "esp_wifi_scan_get_ap_record" => {
                radio.started()?;
                let channel = radio.channel();
                let found = radio.found().pop_front().ok_or(err::FAIL)?;
                self.give(a[0], &record(&found, channel))?;
            }
            "esp_wifi_clear_ap_list" => {
                radio.started()?;
                radio.found().clear();
            }
            "esp_wifi_sta_get_ap_info" => {
                let found = radio.joined()?;
                let channel = radio.channel();
                self.give(a[0], &record(&found, channel))?;
            }
            "esp_wifi_sta_get_rssi" => {
                radio.joined().map_err(|_| err::FAIL)?;
                self.give(a[0], &i32::from(RSSI).to_le_bytes())?;
            }
            "esp_wifi_set_tx_done_cb" => {
                radio.initialized()?;
                self.calls().sent = a[0];
            }
            "esp_wifi_internal_reg_rxcb" => {
                let side = side(a[0])?;
                self.calls().receive[number(side) as usize] = a[1];
            }
            "esp_wifi_internal_tx" => {
                let side = side(a[0])?;
                let len = a[2] & 0xffff;
                radio.can_send(side, len as usize)?;
                let bytes = self.bytes_at(a[1], len).ok_or(err::INVALID_ARG)?;
                self.radio().send(now, side, bytes);
            }
            "esp_wifi_internal_free_rx_buffer" => {
                return Ok(vec![Op::Call(self.program(osi::FREE), [a[0], 0, 0, 0])]);
            }
            _ => unreachable!("every function of the tables is answered"),
        }
        // The interfaces' events are posted from inside the call: esp-radio 1.0.0-beta.1
        // (wifi/mod.rs) relies on esp_wifi_start's coming before it returns.
        Ok(events.iter().map(|e| self.post(e)).collect())
    }

    fn calls(&mut self) -> &mut Calls {
        &mut self.driver.as_mut().expect("a driver called").calls
    }

    fn radio(&mut self) -> &mut Radio {
        &mut self.driver.as_mut().expect("a driver called").radio
    }

    /// The address of the program's function at word `n` of its table.
    fn program(&mut self, n: u32) -> u32 {
        let osi = self.calls().osi;
        self.word_at(osi.wrapping_add(4 * n)).unwrap_or(0)
    }

    fn bytes_at(&self, at: u32, n: u32) -> Option<Vec<u8>> {
        (0..n).map(|k| self.soc.peek(at.wrapping_add(k))).collect()
    }

    fn word_at(&self, at: u32) -> Option<u32> {
        self.bytes_at(at, 4).map(|b| word(&b, 0))
    }

    /// Writes to the program's memory, all of it or none.
    fn give(&mut self, at: u32, bytes: &[u8]) -> Result<(), u32> {
        let ram = |a| {
            [map::SRAM1_DBUS, map::SRAM1_IBUS, map::RTC_FAST]
                .iter()
                .any(|r| r.contains(a))
        };
        if !(0..bytes.len() as u32).all(|k| ram(at.wrapping_add(k))) {
            return Err(err::INVALID_ARG);
        }
        for (k, b) in bytes.iter().enumerate() {
            self.soc.poke(at + k as u32, *b);
        }
        Ok(())
    }

    /// Leaves the driver's function for its caller, with `result`, after `ops`.
    fn leave(&mut self, result: u32, ops: VecDeque<Op>) -> Result<(), Esp32c3Error> {
        let ra = self.hart.x(1);
        if ops.is_empty() {
            self.hart.set_x(A0, result);
            self.hart.set_pc(ra);
            return Ok(());
        }
        let sp = self.hart.x(2).wrapping_sub(FRAME);
        if self.give(sp, &[0; FRAME as usize]).is_err() {
            return Err(Esp32c3Error::RomFault {
                function: "Wi-Fi driver",
                address: sp,
                write: true,
            });
        }
        self.hart.set_x(2, sp);
        self.go_on(Nest { ra, result, ops }, 0)
    }

    /// Goes on with a call into the program, whose last function gave `given`: the next
    /// one, or back to the driver's caller.
    fn go_on(&mut self, mut nest: Nest, given: u32) -> Result<(), Esp32c3Error> {
        let sp = self.hart.x(2);
        let (function, args) = loop {
            let Some(op) = nest.ops.pop_front() else {
                self.hart.set_x(2, sp.wrapping_add(FRAME));
                self.hart.set_x(A0, nest.result);
                self.hart.set_pc(nest.ra);
                return Ok(());
            };
            let (function, args) = match op {
                Op::Call(function, args) => (function, args),
                Op::Event(id, data) => {
                    let n = data.len() as u32;
                    // (The stack was checked when the frame was taken.)
                    let _ = self.give(sp, &data);
                    let data = if n == 0 { 0 } else { sp };
                    (self.program(osi::EVENT_POST), [0, id, data, n])
                }
                Op::Frame(side, bytes) => {
                    let n = bytes.len() as u32;
                    if self.calls().receive[number(side) as usize] == 0 {
                        continue;
                    }
                    nest.ops.push_front(Op::Give(side, bytes));
                    (self.program(osi::MALLOC), [n, 0, 0, 0])
                }
                Op::Give(side, bytes) => {
                    if self.give(given, &bytes).is_err() {
                        // No memory: the frame is lost, as on a board.
                        self.soc.peripherals.tell(
                            self.now,
                            "the program had no memory for a frame its Wi-Fi received: the \
                             frame is lost. Give its heap more memory"
                                .into(),
                        );
                        continue;
                    }
                    let function = self.calls().receive[number(side) as usize];
                    (function, [given, bytes.len() as u32, given, 0])
                }
            };
            // A callback the program did not give: nothing to call.
            if function != 0 {
                break (function, args);
            }
        };
        for (k, v) in args.into_iter().enumerate() {
            self.hart.set_x(A0 + k, v);
        }
        // _event_post's ticks_to_wait.
        self.hart.set_x(A0 + 4, 0);
        self.hart.set_x(1, BACK);
        self.hart.set_pc(function);
        self.calls().nests.insert(sp, nest);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! The structures written and read here against `tests/wifi_layouts.txt`: what the
    //! program `layouts` of `tests/firmware/esp32c3-wifi` prints of Espressif's header, as
    //! the compiler lays it out (`simf-netlist`'s `esp32c3_wifi` test compares the file
    //! with the program).

    use super::*;
    use crate::radio;

    /// The number the header has for `name`.
    fn header(name: &str) -> usize {
        include_str!("../tests/wifi_layouts.txt")
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(' '))
            .unwrap_or_else(|| panic!("no {name}"))
            .parse::<i64>()
            .unwrap() as u32 as usize
    }

    const PEER: [u8; 6] = [1, 2, 3, 4, 5, 6];

    fn found() -> Found {
        Found {
            ssid: b"name".to_vec(),
            authmode: 3,
        }
    }

    #[test]
    fn the_bandwidths_are_laid_out_as_the_header_says() {
        assert_eq!(BANDWIDTHS.len(), header("wifi_bandwidths_t"));
        for band in ["ghz_2g", "ghz_5g"] {
            let at = header(&format!("wifi_bandwidths_t.{band}"));
            let width = word(&BANDWIDTHS, at) as usize;
            assert_eq!(width, header("wifi_bandwidth_t_WIFI_BW20"), "{band}");
        }
    }

    #[test]
    fn the_events_are_laid_out_as_the_header_says() {
        let ssid = b"name".to_vec();
        // (The event; its number and structure; each field with its value.)
        type Fields<'a> = &'a [(&'a str, &'a [u8])];
        let cases: [(Event, &str, &str, Fields); 6] = [
            (
                Event::ScanDone { found: 7 },
                "SCAN_DONE",
                "sta_scan_done",
                &[("status", &[0; 4]), ("number", &[7])],
            ),
            (
                Event::StationConnected(found()),
                "STA_CONNECTED",
                "sta_connected",
                &[
                    ("ssid", b"name\0"),
                    ("ssid_len", &[4]),
                    ("bssid", &BSSID),
                    ("channel", &[11]),
                    ("authmode", &[3, 0, 0, 0]),
                    ("aid", &[1, 0]),
                ],
            ),
            (
                Event::StationDisconnected { ssid, reason: 204 },
                "STA_DISCONNECTED",
                "sta_disconnected",
                &[
                    ("ssid", b"name\0"),
                    ("ssid_len", &[4]),
                    ("bssid", &BSSID),
                    ("reason", &[204]),
                    ("rssi", &[RSSI as u8]),
                ],
            ),
            (
                Event::ApJoined { mac: PEER, aid: 2 },
                "AP_STACONNECTED",
                "ap_staconnected",
                &[("mac", &PEER), ("aid", &[2]), ("is_mesh_child", &[0])],
            ),
            (
                Event::ApLeft {
                    mac: PEER,
                    aid: 2,
                    reason: 8,
                },
                "AP_STADISCONNECTED",
                "ap_stadisconnected",
                &[("mac", &PEER), ("aid", &[2]), ("reason", &[8, 0])],
            ),
            (
                Event::ApWrongPassword { mac: PEER },
                "AP_WRONG_PASSWORD",
                "ap_wrong_password",
                &[("mac", &PEER)],
            ),
        ];
        for (e, number, name, fields) in &cases {
            let (id, data) = event(e, 11);
            assert_eq!(
                id as usize,
                header(&format!("wifi_event_t_WIFI_EVENT_{number}"))
            );
            let name = format!("wifi_event_{name}_t");
            assert_eq!(data.len(), header(&name), "{name}");
            for (field, value) in *fields {
                let at = header(&format!("{name}.{field}"));
                assert_eq!(&data[at..at + value.len()], *value, "{name}.{field}");
            }
        }
        for (e, number) in [
            (Event::StationStart, "STA_START"),
            (Event::StationStop, "STA_STOP"),
            (Event::ApStart, "AP_START"),
            (Event::ApStop, "AP_STOP"),
        ] {
            let number = header(&format!("wifi_event_t_WIFI_EVENT_{number}"));
            assert_eq!(event(&e, 1), (number as u32, Vec::new()));
        }
    }

    #[test]
    fn the_settings_and_records_are_laid_out_as_the_header_says() {
        assert_eq!(CONFIG as usize, header("wifi_config_t"));
        let mut bytes = vec![0; CONFIG as usize];
        let mut put = |name: &str, value: &[u8]| {
            let at = header(name);
            bytes[at..at + value.len()].copy_from_slice(value);
        };
        put("wifi_sta_config_t.ssid", b"name");
        put("wifi_sta_config_t.password", b"open sesame");
        let config = station_config(&bytes);
        assert_eq!(
            (&config.ssid[..], &config.password[..]),
            (&b"name"[..], &b"open sesame"[..])
        );
        let at = header("wifi_sta_config_t.threshold") + header("wifi_scan_threshold_t.authmode");
        bytes[at] = 6;
        assert_eq!(station_config(&bytes).threshold, 6);

        let mut bytes = vec![0; CONFIG as usize];
        let mut put = |name: &str, value: &[u8]| {
            let at = header(&format!("wifi_ap_config_t.{name}"));
            bytes[at..at + value.len()].copy_from_slice(value);
        };
        // A name may hold zeros where its length is given.
        put("ssid", b"na\0me");
        put("password", b"open sesame");
        put("ssid_len", &[5]);
        put("channel", &[11]);
        put("authmode", &[3]);
        put("max_connection", &[4]);
        let config = ap_config(&bytes);
        let expected = ApConfig {
            ssid: b"na\0me".to_vec(),
            password: b"open sesame".to_vec(),
            authmode: 3,
            channel: 11,
            max_connection: 4,
        };
        assert_eq!(config, expected);

        let record = record(&found(), 11);
        assert_eq!(record.len(), header("wifi_ap_record_t"));
        let ccmp = [header("wifi_cipher_type_t_WIFI_CIPHER_TYPE_CCMP") as u8];
        for (field, value) in [
            ("bssid", &BSSID[..]),
            ("ssid", b"name\0"),
            ("primary", &[11]),
            ("rssi", &[RSSI as u8]),
            ("authmode", &[3]),
            ("pairwise_cipher", &ccmp),
            ("group_cipher", &ccmp),
        ] {
            let at = header(&format!("wifi_ap_record_t.{field}"));
            assert_eq!(&record[at..at + value.len()], value, "{field}");
        }
    }

    #[test]
    fn the_numbers_are_the_headers() {
        for (ours, name) in [
            (4 * osi::VERSION, "wifi_osi_funcs_t._version"),
            (4 * osi::SET_ISR, "wifi_osi_funcs_t._set_isr"),
            (4 * osi::INTS_ON, "wifi_osi_funcs_t._ints_on"),
            (4 * osi::MALLOC, "wifi_osi_funcs_t._malloc"),
            (4 * osi::FREE, "wifi_osi_funcs_t._free"),
            (4 * osi::EVENT_POST, "wifi_osi_funcs_t._event_post"),
            (4 * osi::MAGIC, "wifi_osi_funcs_t._magic"),
            (osi::KNOWN.0, "ESP_WIFI_OS_ADAPTER_VERSION"),
            (osi::KNOWN.1, "ESP_WIFI_OS_ADAPTER_MAGIC"),
            (0, "wifi_init_config_t.osi_funcs"),
            (0, "wifi_scan_config_t.ssid"),
            (err::OK, "ESP_OK"),
            (err::FAIL, "ESP_FAIL"),
            (err::NO_MEM, "ESP_ERR_NO_MEM"),
            (err::INVALID_ARG, "ESP_ERR_INVALID_ARG"),
            (err::NOT_INIT, "ESP_ERR_WIFI_NOT_INIT"),
            (err::NOT_STARTED, "ESP_ERR_WIFI_NOT_STARTED"),
            (err::NOT_STOPPED, "ESP_ERR_WIFI_NOT_STOPPED"),
            (err::IF, "ESP_ERR_WIFI_IF"),
            (err::MODE, "ESP_ERR_WIFI_MODE"),
            (err::STATE, "ESP_ERR_WIFI_STATE"),
            (err::CONN, "ESP_ERR_WIFI_CONN"),
            (err::SSID, "ESP_ERR_WIFI_SSID"),
            (err::PASSWORD, "ESP_ERR_WIFI_PASSWORD"),
            (err::NOT_CONNECT, "ESP_ERR_WIFI_NOT_CONNECT"),
            (err::NOT_ASSOC, "ESP_ERR_WIFI_NOT_ASSOC"),
            (number(Side::Station), "wifi_interface_t_WIFI_IF_STA"),
            (number(Side::AccessPoint), "wifi_interface_t_WIFI_IF_AP"),
        ] {
            assert_eq!(ours as usize, header(name), "{name}");
        }
        for (ours, name) in radio::NUMBERS {
            assert_eq!(ours as usize, header(name), "{name}");
        }
    }
}
