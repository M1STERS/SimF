//! The Wi-Fi driver's functions, called one by one as a program would. The program here is
//! only names: the test sets the registers of each call, and stands where the program's
//! own functions (its `wifi_osi_funcs_t`, its callbacks) are, noting what they are given.
//! Real programs are in `simf-netlist`'s `tests/esp32c3_wifi.rs`.
//!
//! What is expected comes from ESP-IDF v5.5.1's Wi-Fi guide (docs/en/api-guides/wifi.rst,
//! "the guide", its sections named), and from the comments of Espressif's header
//! (esp_wifi.h, as the crate esp-wifi-sys-esp32c3 0.3.0 has them, "the header"). No board
//! was used.

mod common;

use common::{DATA, IRAM, IROM, elf, events, segment, warnings};
use simf_core::{NetworkInput, NetworkOutput, Side};
use simf_esp32c3::{Boot, Esp32c3, Esp32c3Error, Firmware, TICK_HZ};
use simf_mcu::{Mcu, Ticks};
use simf_riscv::{Symbol, SymbolKind};

const US: Ticks = TICK_HZ / 1_000_000;
const ETS_DELAY_US: u32 = 0x4000_0050;

/// Where a call returns to, and the program's functions: addresses with no driver.
const RETURN: u32 = IRAM + 0x100;
const SET_ISR: u32 = IRAM + 0x200;
const INTS_ON: u32 = IRAM + 0x210;
const MALLOC: u32 = IRAM + 0x220;
const FREE: u32 = IRAM + 0x230;
const POST: u32 = IRAM + 0x240;
const RECEIVE: [u32; 2] = [IRAM + 0x250, IRAM + 0x260];
const SENT: u32 = IRAM + 0x270;

/// The program's data: its table, the driver's configuration, a place for arguments, a
/// heap and the stack.
const TABLE: u32 = DATA;
const INIT: u32 = DATA + 0x200;
const ARG: u32 = DATA + 0x400;
const HEAP: u32 = DATA + 0x1000;
const STACK: u32 = DATA + 0x8000;

// The header's numbers; tests/wifi_layouts.txt has them as the compiler prints them.
const OK: u32 = 0;
const FAIL: u32 = 0xFFFF_FFFF;
const NO_MEM: u32 = 257;
const INVALID_ARG: u32 = 258;
const NOT_INIT: u32 = 12289;
const NOT_STARTED: u32 = 12290;
const NOT_STOPPED: u32 = 12291;
const IF: u32 = 12292;
const MODE: u32 = 12293;
const STATE: u32 = 12294;
const CONN: u32 = 12295;
const SSID: u32 = 12298;
const PASSWORD: u32 = 12299;
const NOT_CONNECT: u32 = 12303;
const NOT_ASSOC: u32 = 12309;

const SCAN_DONE: u32 = 1;
const STA_START: u32 = 2;
const STA_STOP: u32 = 3;
const STA_CONNECTED: u32 = 4;
const STA_DISCONNECTED: u32 = 5;
const AP_START: u32 = 12;
const AP_STOP: u32 = 13;
const AP_STACONNECTED: u32 = 14;
const AP_STADISCONNECTED: u32 = 15;
const AP_WRONG_PASSWORD: u32 = 45;

const STA: u32 = 1;
const AP: u32 = 2;
const WPA2: u32 = 3;

const NAMES: [&str; 29] = [
    "esp_wifi_init_internal",
    "esp_wifi_deinit_internal",
    "esp_wifi_set_mode",
    "esp_wifi_get_mode",
    "esp_wifi_start",
    "esp_wifi_stop",
    "esp_wifi_set_config",
    "esp_wifi_get_config",
    "esp_wifi_get_mac",
    "esp_wifi_connect_internal",
    "esp_wifi_disconnect_internal",
    "esp_wifi_scan_start",
    "esp_wifi_scan_stop",
    "esp_wifi_scan_get_ap_num",
    "esp_wifi_scan_get_ap_record",
    "esp_wifi_clear_ap_list",
    "esp_wifi_sta_get_ap_info",
    "esp_wifi_sta_get_rssi",
    "esp_wifi_set_channel",
    "esp_wifi_get_channel",
    "esp_wifi_get_bandwidths",
    "esp_wifi_set_country",
    "esp_wifi_set_tx_done_cb",
    "esp_wifi_internal_reg_rxcb",
    "esp_wifi_internal_tx",
    "esp_wifi_internal_free_rx_buffer",
    "esp_supplicant_init",
    // Not answered.
    "esp_wifi_80211_tx",
    "btdm_dispatch_work_to_controller",
];

fn function(name: &str) -> u32 {
    IROM + 16 * (1 + NAMES.iter().position(|n| *n == name).unwrap() as u32)
}

fn symbol(name: &str, value: u32) -> Symbol {
    Symbol {
        name: name.into(),
        value,
        size: 16,
        kind: SymbolKind::Function,
        absolute: false,
        global: true,
    }
}

fn firmware(symbols: Vec<Symbol>) -> Firmware {
    let nops = common::words(&[simf_riscv::asm::addi(0, 0, 0); 0x100]);
    let code = segment(IRAM, nops.clone(), 0x400, 5);
    let flash = segment(IROM, nops, 0x400, 5);
    Firmware::from_elf(&elf(IRAM, vec![code, flash], symbols)).unwrap()
}

/// What the driver did in the program.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Did {
    Event(u32, Vec<u8>),
    Received(Side, Vec<u8>),
    /// A sent frame's callback: its interface, and whether it was sent.
    Sent(u32, bool),
    Freed(u32),
}

struct Program {
    chip: Esp32c3,
    /// The interrupt handler the driver gave.
    handler: u32,
    did: Vec<Did>,
    memory: bool,
}

impl Program {
    fn new() -> Program {
        let symbols = NAMES.iter().map(|n| symbol(n, function(n))).collect();
        let mut chip = Esp32c3::new(&firmware(symbols), Boot::Bare).unwrap();
        // (The first step latches the strapping pins and the like.)
        chip.step().unwrap();
        let mut table = [0u32; 120];
        table[0] = 9;
        table[4] = SET_ISR;
        table[5] = INTS_ON;
        table[43] = MALLOC;
        table[44] = FREE;
        table[45] = POST;
        table[119] = 0xDEAD_BEAF;
        chip.poke(TABLE, &common::words(&table));
        chip.poke(INIT, &TABLE.to_le_bytes());
        Program {
            chip,
            handler: 0,
            did: Vec::new(),
            memory: true,
        }
    }

    fn read(&self, at: u32, n: u32) -> Vec<u8> {
        (0..n).map(|k| self.chip.peek(at + k).unwrap()).collect()
    }

    /// Calls `at` with `args`, playing the program's functions: its result.
    fn try_call(&mut self, at: u32, args: &[u32]) -> Result<u32, Esp32c3Error> {
        let hart = self.chip.hart_mut();
        for (k, a) in args.iter().enumerate() {
            hart.set_x(10 + k, *a);
        }
        hart.set_x(1, RETURN);
        hart.set_x(2, STACK);
        hart.set_pc(at);
        loop {
            let pc = self.chip.hart().pc();
            let a: [u32; 5] = std::array::from_fn(|k| self.chip.hart().x(10 + k));
            let mut result = 0;
            match pc {
                RETURN => {
                    assert_eq!(self.chip.hart().x(2), STACK, "the stack is given back");
                    return Ok(a[0]);
                }
                SET_ISR => self.handler = a[1],
                INTS_ON => {}
                MALLOC => result = if self.memory { HEAP } else { 0 },
                FREE => self.did.push(Did::Freed(a[0])),
                POST => {
                    let data = self.read(a[2], a[3]);
                    self.did.push(Did::Event(a[1], data));
                }
                at if RECEIVE.contains(&at) => {
                    let side = [Side::Station, Side::AccessPoint]
                        [RECEIVE.iter().position(|r| *r == at).unwrap()];
                    assert_eq!(a[0], a[2], "the buffer to free is the frame's");
                    let frame = self.read(a[0], a[1]);
                    self.did.push(Did::Received(side, frame));
                }
                SENT => self.did.push(Did::Sent(a[0], a[3] != 0)),
                _ => {
                    self.chip.step()?;
                    continue;
                }
            }
            let hart = self.chip.hart_mut();
            // What a function may change (RISC-V calling convention), changed.
            for r in (5..8).chain(10..18).chain(28..32) {
                hart.set_x(r, 0xDEAD_0000 + r as u32);
            }
            hart.set_x(10, result);
            let back = hart.x(1);
            hart.set_pc(back);
        }
    }

    fn call(&mut self, name: &str, args: &[u32]) -> u32 {
        self.try_call(function(name), args).unwrap()
    }

    fn ok(&mut self, name: &str, args: &[u32]) {
        assert_eq!(self.call(name, args), OK, "{name}");
    }

    /// Lets `us` microseconds pass, then runs the driver's interrupt.
    fn wait(&mut self, us: u32) {
        self.pass(us);
        let handler = self.handler;
        self.try_call(handler, &[0]).unwrap();
    }

    fn pass(&mut self, us: u32) {
        self.try_call(ETS_DELAY_US, &[us]).unwrap();
    }

    fn did(&mut self) -> Vec<Did> {
        std::mem::take(&mut self.did)
    }

    /// The events since the last look, by number.
    fn events(&mut self) -> Vec<u32> {
        let number = |d: Did| match d {
            Did::Event(id, _) => Some(id),
            _ => None,
        };
        self.did().into_iter().filter_map(number).collect()
    }

    /// Initialized, with its callbacks, in `mode`.
    fn ready(mode: u32) -> Program {
        let mut p = Program::new();
        p.ok("esp_wifi_init_internal", &[INIT]);
        p.ok("esp_wifi_set_tx_done_cb", &[SENT]);
        p.ok("esp_wifi_internal_reg_rxcb", &[0, RECEIVE[0]]);
        p.ok("esp_wifi_internal_reg_rxcb", &[1, RECEIVE[1]]);
        p.ok("esp_wifi_set_mode", &[mode]);
        p
    }

    /// Gives the station's settings: the driver's result.
    fn station(&mut self, name: &str, password: &str, threshold: u32) -> u32 {
        let mut config = [0; 184];
        config[..name.len()].copy_from_slice(name.as_bytes());
        config[32..32 + password.len()].copy_from_slice(password.as_bytes());
        config[120..124].copy_from_slice(&threshold.to_le_bytes());
        self.chip.poke(ARG, &config);
        self.call("esp_wifi_set_config", &[0, ARG])
    }

    /// Gives the access point's settings.
    fn ap(&mut self, name: &str, password: &str, auth: u32, most: u8) -> u32 {
        let mut config = [0; 184];
        config[..name.len()].copy_from_slice(name.as_bytes());
        config[32..32 + password.len()].copy_from_slice(password.as_bytes());
        config[96] = name.len() as u8;
        config[97] = 6;
        config[100..104].copy_from_slice(&auth.to_le_bytes());
        config[105] = most;
        self.chip.poke(ARG, &config);
        self.call("esp_wifi_set_config", &[1, ARG])
    }

    /// An access point "here", up, for `most` devices.
    fn access_point(password: &str, most: u8) -> Program {
        let mut p = Program::ready(AP);
        let auth = if password.is_empty() { 0 } else { WPA2 };
        assert_eq!(p.ap("here", password, auth, most), OK);
        p.ok("esp_wifi_start", &[]);
        p.did();
        p.heard();
        p
    }

    /// A station on the network "there".
    fn connected() -> Program {
        let mut p = Program::ready(STA);
        assert_eq!(p.station("there", "open sesame", 0), OK);
        p.ok("esp_wifi_start", &[]);
        p.ok("esp_wifi_connect_internal", &[]);
        p.wait(50_000);
        assert_eq!(p.events(), [STA_START, STA_CONNECTED]);
        p.heard();
        p
    }

    fn network(&mut self, input: NetworkInput) {
        let now = self.chip.now();
        self.chip.send_network(&input, now);
    }

    fn join(&mut self, mac: [u8; 6], password: Option<&str>) {
        self.network(NetworkInput::Join {
            mac,
            password: password.map(str::to_string),
        });
    }

    /// Sends `frame` from interface `n`.
    fn send(&mut self, n: u32, frame: &[u8]) -> u32 {
        self.chip.poke(ARG, frame);
        self.call("esp_wifi_internal_tx", &[n, ARG, frame.len() as u32])
    }

    /// What the network heard since the last look, with its times.
    fn heard_at(&mut self) -> Vec<(Ticks, NetworkOutput)> {
        let mut out = Vec::new();
        self.chip.take_network(&mut out);
        // (What it tells the circuit's other radios, `simf-radio`'s tests read.)
        out.retain(|(_, what)| !matches!(what, NetworkOutput::Air(_)));
        out
    }

    fn heard(&mut self) -> Vec<NetworkOutput> {
        self.heard_at().into_iter().map(|(_, what)| what).collect()
    }
}

const PHONE: [u8; 6] = [2, 0, 0, 0, 0, 0x99];
const LAPTOP: [u8; 6] = [2, 0, 0, 0, 0, 0x98];

/// An Ethernet frame of 60 bytes from `mac`, marked `n`.
fn frame(mac: [u8; 6], n: u8) -> Vec<u8> {
    let mut f = vec![0xff; 6];
    f.extend(mac);
    f.extend([0x08, 0x00]);
    f.resize(60, n);
    f
}

fn sent(side: Side, bytes: Vec<u8>) -> NetworkOutput {
    NetworkOutput::Frame { side, bytes }
}

#[test]
fn before_init_and_before_start_the_functions_say_so() {
    // The header's return values of each.
    let mut p = Program::new();
    for name in [
        "esp_wifi_deinit_internal",
        "esp_wifi_set_mode",
        "esp_wifi_get_mode",
        "esp_wifi_start",
        "esp_wifi_stop",
        "esp_wifi_set_config",
        "esp_wifi_get_config",
        "esp_wifi_connect_internal",
        "esp_wifi_disconnect_internal",
        "esp_wifi_scan_start",
        "esp_wifi_scan_get_ap_num",
        "esp_wifi_get_channel",
        "esp_wifi_set_country",
    ] {
        assert_eq!(p.call(name, &[0, 0]), NOT_INIT, "{name}");
    }
    let mut p = Program::ready(STA);
    for name in [
        "esp_wifi_connect_internal",
        "esp_wifi_disconnect_internal",
        "esp_wifi_scan_start",
        "esp_wifi_scan_get_ap_num",
        "esp_wifi_scan_get_ap_record",
        "esp_wifi_clear_ap_list",
        "esp_wifi_set_channel",
    ] {
        assert_eq!(p.call(name, &[0, 0]), NOT_STARTED, "{name}");
    }
    assert_eq!(p.send(0, &frame(PHONE, 1)), NOT_STARTED);
    assert_eq!(p.did(), []);
}

#[test]
fn starting_and_stopping_give_the_events_of_the_interfaces_of_the_mode() {
    // The guide, WIFI_EVENT_STA_START and the three after it; from inside the call, which
    // esp-radio relies on.
    let both = STA | AP;
    for (mode, start, stop) in [
        (0, vec![], vec![]),
        (STA, vec![STA_START], vec![STA_STOP]),
        (AP, vec![AP_START], vec![AP_STOP]),
        (both, vec![STA_START, AP_START], vec![STA_STOP, AP_STOP]),
    ] {
        let mut p = Program::ready(mode);
        p.ok("esp_wifi_start", &[]);
        assert_eq!(p.events(), start, "mode {mode}");
        p.ok("esp_wifi_start", &[]);
        assert!(p.did().is_empty(), "started already");
        assert_eq!(p.call("esp_wifi_deinit_internal", &[]), NOT_STOPPED);
        p.ok("esp_wifi_stop", &[]);
        assert_eq!(p.events(), stop, "mode {mode}");
        p.ok("esp_wifi_deinit_internal", &[]);
        assert_eq!(p.call("esp_wifi_start", &[]), NOT_INIT);
    }
}

#[test]
fn the_mode_and_the_settings_read_back_and_bad_ones_are_refused() {
    let mut p = Program::ready(STA);
    p.ok("esp_wifi_get_mode", &[ARG]);
    assert_eq!(p.read(ARG, 4), [1, 0, 0, 0]);
    assert_eq!(p.call("esp_wifi_set_mode", &[7]), INVALID_ARG);

    // "This API can be called only when specified interface is enabled" (set_config).
    assert_eq!(p.ap("here", "", 0, 4), MODE);
    assert_eq!(p.call("esp_wifi_set_config", &[2, ARG]), IF);
    assert_eq!(p.station("there", "open sesame", WPA2), OK);
    p.ok("esp_wifi_get_config", &[0, ARG + 256]);
    assert_eq!(p.read(ARG + 256, 184), p.read(ARG, 184));

    p.ok("esp_wifi_set_mode", &[AP]);
    assert_eq!(p.station("there", "", 0), MODE);
    // "Do not support AUTH_WEP, AUTH_WAPI_PSK and AUTH_OWE in soft-AP mode".
    for auth in [1, 8, 9] {
        assert_eq!(p.ap("here", "open sesame", auth, 4), INVALID_ARG, "{auth}");
    }
    assert_eq!(p.ap("here", "seven..", WPA2, 4), PASSWORD);
    assert_eq!(p.ap("here", "eight...", WPA2, 4), OK);
    p.ok("esp_wifi_get_channel", &[ARG, ARG + 4]);
    assert_eq!(p.read(ARG, 1), [6], "the access point's");
}

#[test]
fn an_access_point_that_no_program_named_has_the_name_of_its_address() {
    // What a real board answers (an ESP32-D0WD-V3 with the Arduino core 3): "ESP_" and the
    // last three bytes of the access point's address in capitals, their count, channel 1,
    // open, shown, and a beacon each 100 units (wifi_ap_config_t's fields).
    let mut p = Program::ready(AP);
    p.ok("esp_wifi_get_mac", &[1, ARG]);
    let mac = p.read(ARG, 6);
    let name = format!("ESP_{:02X}{:02X}{:02X}", mac[3], mac[4], mac[5]);
    p.ok("esp_wifi_get_config", &[1, ARG]);
    let config = p.read(ARG, 184);
    assert_eq!(config[..11], [name.as_bytes(), &[0]].concat());
    assert_eq!(config[32..96], [0; 64], "no password");
    assert_eq!(config[96..98], [10, 1], "its length and channel");
    assert_eq!(config[100..105], [0; 5], "open and shown");
    assert_eq!(config[105], 10, "devices");
    assert_eq!(config[106..108], 100_u16.to_le_bytes());

    // A program's own stays.
    assert_eq!(p.ap("here", "eight...", WPA2, 4), OK);
    p.ok("esp_wifi_init_internal", &[INIT]);
    p.ok("esp_wifi_get_config", &[1, ARG + 256]);
    assert_eq!(p.read(ARG + 256, 5), *b"here\0");
}

#[test]
fn an_address_that_is_no_memory_is_an_invalid_argument() {
    let mut p = Program::ready(STA);
    p.ok("esp_wifi_start", &[]);
    // Null, a peripheral, the flash (to write), and the last bytes of the RAM.
    for bad in [0, 0x6000_0000, IROM, 0x3FCD_FFFF] {
        for (name, args) in [
            ("esp_wifi_get_mode", [bad, 0]),
            ("esp_wifi_get_config", [0, bad]),
            ("esp_wifi_scan_get_ap_num", [bad, 0]),
            ("esp_wifi_get_bandwidths", [0, bad]),
        ] {
            assert_eq!(p.call(name, &args), INVALID_ARG, "{name} {bad:#x}");
        }
    }
    assert_eq!(p.call("esp_wifi_set_config", &[0, 0]), INVALID_ARG);
    assert_eq!(p.call("esp_wifi_scan_start", &[0x10, 0]), INVALID_ARG);
}

#[test]
fn a_station_joins_whatever_network_it_looks_for_and_says_so() {
    let mut p = Program::ready(STA);
    p.ok("esp_wifi_start", &[]);
    assert_eq!(p.call("esp_wifi_connect_internal", &[]), SSID, "no name");
    assert_eq!(p.station("there", "open sesame", 0), OK);
    assert_eq!(p.call("esp_wifi_sta_get_ap_info", &[ARG]), NOT_CONNECT);
    assert_eq!(p.call("esp_wifi_sta_get_rssi", &[ARG]), FAIL);
    assert_eq!(p.send(0, &frame(PHONE, 1)), NOT_ASSOC);
    p.did();

    let at = p.chip.now();
    p.ok("esp_wifi_connect_internal", &[]);
    assert_eq!(p.call("esp_wifi_connect_internal", &[]), CONN, "trying");
    assert_eq!(p.station("other", "", 0), STATE, "still connecting");
    p.wait(49_000);
    assert_eq!((p.did(), p.heard()), (vec![], vec![]));
    p.wait(1_000);
    let did = p.did();
    let [Did::Event(STA_CONNECTED, data)] = &did[..] else {
        panic!("{did:?}");
    };
    // wifi_event_sta_connected_t.
    assert_eq!(data.len(), 48);
    assert_eq!(&data[..6], b"there\0");
    assert_eq!((data[32], data[40]), (5, WPA2 as u8));
    let name = "there".to_string();
    // 50 ms, SimF's assumption, from the call.
    assert_eq!(
        p.heard_at(),
        [(at + 50_000 * US, NetworkOutput::Connected { name })]
    );
    p.ok("esp_wifi_sta_get_ap_info", &[ARG]);
    assert_eq!(p.read(ARG + 6, 6), b"there\0");
    let log = format!("{:?}", events(&mut p.chip));
    assert!(log.contains("Wi-Fi: joined \\\"there\\\""), "{log}");
    assert!(!log.contains("sesame"), "no password is told: {log}");
}

#[test]
fn a_connection_refused_has_the_guides_reason() {
    // "Wi-Fi Reason Code": 201 NO_AP_FOUND; 204 HANDSHAKE_TIMEOUT, as "wrong password"
    // gives; 210 "configured in Open mode; however, the Access Point is broadcasting in
    // secure mode", and the reverse; 211 when the "authmode threshold set in the
    // wifi_config_t is not met", more important than 210. The header: with no threshold
    // and a password of 8 characters or more, the threshold is WPA2.
    let secure = ("there", Some("open sesame"));
    let open = ("there", None);
    for (network, name, password, threshold, reason) in [
        (secure, "nowhere", "open sesame", 0, 201),
        (secure, "there", "open barley", 0, 204),
        (secure, "there", "", 0, 210),
        (secure, "there", "open sesame", 6, 211),
        (open, "there", "short", 0, 210),
        (open, "there", "open sesame", 0, 211),
        (open, "there", "", WPA2, 211),
    ] {
        let mut p = Program::ready(STA);
        p.chip.set_wifi_network(Some(network));
        assert_eq!(p.station(name, password, threshold), OK);
        p.ok("esp_wifi_start", &[]);
        p.did();
        p.ok("esp_wifi_connect_internal", &[]);
        p.wait(50_000);
        let did = p.did();
        let [Did::Event(STA_DISCONNECTED, data)] = &did[..] else {
            panic!("{did:?}");
        };
        assert_eq!(data.len(), 41);
        assert_eq!(
            data[39], reason,
            "{network:?} {name} {password} {threshold}"
        );
        assert_eq!(p.heard(), []);
        // It may try again.
        p.ok("esp_wifi_connect_internal", &[]);
    }
    for (network, password) in [(secure, "open sesame"), (open, "")] {
        let mut p = Program::ready(STA);
        p.chip.set_wifi_network(Some(network));
        p.station("there", password, 0);
        p.ok("esp_wifi_start", &[]);
        p.ok("esp_wifi_connect_internal", &[]);
        p.wait(50_000);
        assert_eq!(p.events(), [STA_START, STA_CONNECTED], "{network:?}");
    }
}

#[test]
fn leaving_a_network_gives_its_event_with_reason_8() {
    // The guide, WIFI_EVENT_STA_DISCONNECTED: "when esp_wifi_disconnect() or
    // esp_wifi_stop() is called and the station is already connected"; ASSOC_LEAVE is 8.
    let mut p = Program::connected();
    p.ok("esp_wifi_disconnect_internal", &[]);
    assert_eq!(p.heard(), [NetworkOutput::Disconnected]);
    p.wait(100);
    let did = p.did();
    let [Did::Event(STA_DISCONNECTED, data)] = &did[..] else {
        panic!("{did:?}");
    };
    assert_eq!((&data[..5], data[32], data[39]), (&b"there"[..], 5, 8));
    p.ok("esp_wifi_disconnect_internal", &[]);
    p.wait(1_000);
    assert_eq!(p.did(), [], "on no network already");

    let mut p = Program::connected();
    p.ok("esp_wifi_stop", &[]);
    assert_eq!(p.events(), [STA_DISCONNECTED, STA_STOP]);
    assert_eq!(p.heard(), [NetworkOutput::Disconnected]);

    // Given up while trying: nothing joins later.
    let mut p = Program::ready(STA);
    p.station("there", "", 0);
    p.ok("esp_wifi_start", &[]);
    p.ok("esp_wifi_connect_internal", &[]);
    p.ok("esp_wifi_disconnect_internal", &[]);
    p.wait(60_000);
    assert_eq!(p.events(), [STA_START, STA_DISCONNECTED]);
    assert_eq!(p.heard(), []);
}

#[test]
fn a_scan_finds_the_network_and_its_records_run_out() {
    let mut p = Program::ready(STA);
    p.chip
        .set_wifi_network(Some(("there", Some("open sesame"))));
    p.ok("esp_wifi_start", &[]);
    p.did();
    p.ok("esp_wifi_scan_start", &[0, 0]);
    p.wait(100_000);
    // wifi_event_sta_scan_done_t: status 0 (success), one found.
    assert_eq!(
        p.did(),
        [Did::Event(SCAN_DONE, vec![0, 0, 0, 0, 1, 0, 0, 0])]
    );
    p.ok("esp_wifi_scan_get_ap_num", &[ARG]);
    assert_eq!(p.read(ARG, 2), [1, 0]);
    p.ok("esp_wifi_scan_get_ap_record", &[ARG]);
    let record = p.read(ARG, 92);
    assert_eq!(&record[6..12], b"there\0");
    assert_eq!((record[39], record[44] as i8, record[48]), (1, -50, 3));
    // "ESP_FAIL: ... all AP records fetched or no AP found".
    assert_eq!(p.call("esp_wifi_scan_get_ap_record", &[ARG]), FAIL);

    // A scan for a name (wifi_scan_config_t.ssid) finds only that one.
    for (name, found) in [(&b"there\0"[..], 1), (b"nowhere\0", 0)] {
        p.chip.poke(ARG, &(ARG + 64).to_le_bytes());
        p.chip.poke(ARG + 64, name);
        p.ok("esp_wifi_scan_start", &[ARG, 0]);
        p.wait(100_000);
        assert_eq!(
            p.did(),
            [Did::Event(SCAN_DONE, vec![0, 0, 0, 0, found, 0, 0, 0])]
        );
    }

    // The guide, WIFI_EVENT_SCAN_DONE: also when stopped, and when "a new scan will
    // override the current scan".
    p.ok("esp_wifi_scan_start", &[0, 0]);
    p.ok("esp_wifi_scan_stop", &[]);
    p.wait(200_000);
    assert_eq!(p.events(), [SCAN_DONE]);
    p.ok("esp_wifi_scan_start", &[0, 0]);
    p.ok("esp_wifi_scan_start", &[0, 0]);
    p.wait(200_000);
    assert_eq!(p.events(), [SCAN_DONE, SCAN_DONE]);
}

#[test]
fn devices_join_the_access_point_with_its_password_up_to_its_limit() {
    let mut p = Program::ready(AP);
    p.join(PHONE, Some("open sesame"));
    p.wait(1);
    let refused = |mac, why: &str| NetworkOutput::Refused {
        mac,
        why: why.into(),
    };
    assert_eq!(p.heard(), [refused(PHONE, "the access point is off")]);

    assert_eq!(p.ap("here", "open sesame", WPA2, 1), OK);
    p.ok("esp_wifi_start", &[]);
    let name = "here".to_string();
    let up = NetworkOutput::AccessPoint {
        name,
        password: true,
    };
    assert_eq!((p.events(), p.heard()), (vec![AP_START], vec![up]));

    p.join(PHONE, None);
    p.join(PHONE, Some("open barley"));
    p.join(PHONE, Some("open sesame"));
    p.join(LAPTOP, Some("open sesame"));
    p.wait(1);
    // The header's wifi_event_ap_wrong_password_t and wifi_event_ap_staconnected_t: the
    // address, then the association number.
    let joined = [&PHONE[..], &[1, 0]].concat();
    assert_eq!(
        p.did(),
        [
            Did::Event(AP_WRONG_PASSWORD, PHONE.to_vec()),
            Did::Event(AP_STACONNECTED, joined.clone()),
        ]
    );
    assert_eq!(
        p.heard(),
        [
            refused(PHONE, "it needs a password"),
            refused(PHONE, "the password is wrong"),
            NetworkOutput::Joined { mac: PHONE },
            refused(LAPTOP, "it takes no more than 1 devices"),
        ]
    );

    // One leaves, and the other fits. wifi_event_ap_stadisconnected_t ends in the reason.
    p.network(NetworkInput::Leave { mac: PHONE });
    p.join(LAPTOP, Some("open sesame"));
    p.wait(1);
    let left = [&joined[..], &[8, 0]].concat();
    assert_eq!(
        p.did(),
        [
            Did::Event(AP_STADISCONNECTED, left),
            Did::Event(AP_STACONNECTED, [&LAPTOP[..], &[1, 0]].concat()),
        ]
    );
    p.heard();
    p.ok("esp_wifi_stop", &[]);
    assert_eq!(p.events(), [AP_STOP]);
    assert_eq!(p.heard(), [NetworkOutput::AccessPointStopped]);
}

#[test]
fn frames_pass_both_ways_only_for_who_is_on_the_network() {
    let mut p = Program::access_point("", 4);
    let give = |p: &mut Program, side, bytes| p.network(NetworkInput::Frame { side, bytes });
    give(&mut p, Side::AccessPoint, frame(PHONE, 1));
    p.join(PHONE, None);
    give(&mut p, Side::AccessPoint, frame(PHONE, 2));
    give(&mut p, Side::AccessPoint, frame(LAPTOP, 3));
    give(&mut p, Side::Station, frame(PHONE, 4));
    p.wait(1);
    assert_eq!(
        p.did(),
        [
            Did::Event(AP_STACONNECTED, [&PHONE[..], &[1, 0]].concat()),
            Did::Received(Side::AccessPoint, frame(PHONE, 2)),
        ]
    );
    p.heard();
    // The program gives the buffer back: the driver frees it as it allocated it.
    p.ok("esp_wifi_internal_free_rx_buffer", &[HEAP]);
    assert_eq!(p.did(), [Did::Freed(HEAP)]);

    // Two sent together leave one after the other: 200 µs each, SimF's assumption.
    assert_eq!(p.send(0, &frame(PHONE, 5)), CONN, "it has no station");
    assert_eq!(p.send(2, &frame(PHONE, 5)), IF);
    assert_eq!(p.send(1, &frame(PHONE, 5)[..13]), INVALID_ARG);
    let at = p.chip.now();
    assert_eq!(p.send(1, &frame(PHONE, 6)), OK);
    assert_eq!(p.send(1, &frame(PHONE, 7)), OK);
    assert_eq!(p.heard(), [], "not whole yet");
    p.wait(400);
    let ap = Side::AccessPoint;
    assert_eq!(
        p.heard_at(),
        [
            (at + 200 * US, sent(ap, frame(PHONE, 6))),
            (at + 400 * US, sent(ap, frame(PHONE, 7))),
        ]
    );
    assert_eq!(p.did(), [Did::Sent(1, true), Did::Sent(1, true)]);
}

#[test]
fn a_full_queue_refuses_what_is_sent_and_loses_what_comes() {
    // 32 buffers each way, the header's CONFIG_ESP_WIFI_DYNAMIC_TX_BUFFER_NUM and
    // ..._RX_BUFFER_NUM.
    let mut p = Program::connected();
    let mut taken = 0;
    // (A call takes 10 µs here and a frame leaves in 200: none leaves meanwhile but the
    // first few.)
    let first = p.chip.now();
    while p.send(0, &frame(PHONE, taken as u8)) == OK {
        taken += 1;
        assert!(taken < 100, "it never fills");
    }
    let left = ((p.chip.now() - first) / (200 * US)) as usize;
    assert_eq!(taken, 32 + left);
    assert_eq!(p.send(0, &frame(PHONE, 0)), NO_MEM);
    p.wait(10_000);
    assert_eq!(p.did(), vec![Did::Sent(0, true); taken]);
    assert_eq!(p.heard().len(), taken);

    for n in 0..40 {
        p.network(NetworkInput::Frame {
            side: Side::Station,
            bytes: frame(PHONE, n),
        });
    }
    p.wait(1);
    let kept = (0..32).map(|n| Did::Received(Side::Station, frame(PHONE, n)));
    assert_eq!(p.did(), kept.collect::<Vec<_>>());
}

#[test]
fn a_frame_the_program_has_no_memory_for_is_lost_and_told() {
    let mut p = Program::connected();
    p.memory = false;
    p.network(NetworkInput::Frame {
        side: Side::Station,
        bytes: frame(PHONE, 1),
    });
    p.wait(1);
    assert_eq!(p.did(), []);
    let told = warnings(&mut p.chip);
    assert!(
        told.iter().any(|w| w.contains("no memory for a frame")),
        "{told:?}"
    );
}

#[test]
fn a_stop_or_a_reset_in_the_middle_of_a_frame_loses_it() {
    let mut p = Program::connected();
    assert_eq!(p.send(0, &frame(PHONE, 1)), OK);
    p.pass(250);
    assert_eq!(p.send(0, &frame(PHONE, 2)), OK);
    p.pass(100);
    p.did();
    p.ok("esp_wifi_stop", &[]);
    p.wait(1_000);
    assert_eq!(
        p.heard(),
        [
            sent(Side::Station, frame(PHONE, 1)),
            NetworkOutput::Disconnected
        ]
    );
    let sent_or_not = p.did().into_iter();
    let sent_or_not = sent_or_not.filter(|d| matches!(d, Did::Sent(..)));
    assert_eq!(
        sent_or_not.collect::<Vec<_>>(),
        [Did::Sent(0, true), Did::Sent(0, false)]
    );

    // RTC_CNTL_OPTIONS0_REG's SW_SYS_RST, bit 31 (TRM v1.4 Register 9.1).
    let mut p = Program::access_point("open sesame", 4);
    p.join(PHONE, Some("open sesame"));
    p.wait(1);
    p.heard();
    assert_eq!(p.send(1, &frame(PHONE, 1)), OK);
    p.pass(100);
    assert!(p.chip.store_word(0x6000_8000, 1 << 31));
    p.chip.step().unwrap();
    assert_eq!(p.heard(), [NetworkOutput::AccessPointStopped]);
    // The driver starts again from nothing.
    p.did();
    assert_eq!(p.call("esp_wifi_start", &[]), NOT_INIT);
    p.join(PHONE, Some("open sesame"));
    p.pass(1_000);
    let why = "the access point is off".to_string();
    assert_eq!(p.heard(), [NetworkOutput::Refused { mac: PHONE, why }]);
}

#[test]
fn a_program_without_the_driver_or_without_symbols_has_no_network() {
    let chip = Esp32c3::new(&firmware(vec![symbol("main", IRAM)]), Boot::Bare).unwrap();
    let why = chip.takes_network().unwrap_err();
    assert!(why.contains("no Wi-Fi or Bluetooth driver"), "{why}");

    let mut chip = Esp32c3::new(&firmware(vec![]), Boot::Bare).unwrap();
    let why = chip.takes_network().unwrap_err();
    assert!(why.contains("strip"), "{why}");
    // The driver's own code runs there, and soon calls the ROM.
    chip.step().unwrap();
    chip.hart_mut().set_pc(0x4000_1900);
    let e = chip.step().unwrap_err();
    assert_eq!(e, Esp32c3Error::NoSymbols { pc: 0x4000_1900 });
    assert!(e.to_string().contains("strip"), "{e}");
}

#[test]
fn what_simf_does_not_answer_stops_the_run_by_name() {
    let mut p = Program::ready(STA);
    let e = p
        .try_call(function("esp_wifi_80211_tx"), &[0; 4])
        .unwrap_err();
    assert!(e.to_string().contains("`esp_wifi_80211_tx`"), "{e}");
    let e = p
        .try_call(function("btdm_dispatch_work_to_controller"), &[0; 4])
        .unwrap_err();
    assert!(
        e.to_string().contains("`btdm_dispatch_work_to_controller`"),
        "{e}"
    );

    // Another version's table may have its functions elsewhere.
    for (at, value) in [(TABLE, 8u32), (TABLE + 4 * 119, 0)] {
        let mut p = Program::new();
        p.chip.poke(at, &value.to_le_bytes());
        let e = p
            .try_call(function("esp_wifi_init_internal"), &[INIT])
            .unwrap_err();
        assert!(e.to_string().contains("version"), "{e}");
        // It does not say of version 9 that it is not version 9.
        let says_nine = e.to_string().contains("is version 9");
        assert!(!says_nine, "{e}");
    }
}

#[test]
fn a_program_that_names_its_own_functions_so_keeps_them() {
    // Without the driver, `phy_reset` is the program's own; with it, so is a function
    // that also has esp-radio's name (its own `phy_enter_critical`).
    let own = |symbols: Vec<Symbol>| {
        let mut chip = Esp32c3::new(&firmware(symbols), Boot::Bare).unwrap();
        chip.step().unwrap();
        chip.hart_mut().set_pc(IROM + 0x100);
        chip.step().unwrap().kind == simf_riscv::StepKind::Retired
    };
    assert!(own(vec![symbol("phy_reset", IROM + 0x100)]));
    let init = symbol("esp_wifi_init_internal", IROM);
    assert!(own(vec![
        init,
        symbol("phy_enter_critical", IROM + 0x100),
        symbol("__esp_radio_phy_enter_critical", IROM + 0x100),
    ]));
}

#[test]
fn stopping_gives_the_events_still_waiting_before_the_stop() {
    // The guide's station scenario, "8. Wi-Fi Deinit Phase", s8.1 to s8.3: disconnect, then
    // stop, then deinit. The disconnection comes before the stop, and is not lost.
    let mut p = Program::connected();
    p.ok("esp_wifi_disconnect_internal", &[]);
    p.ok("esp_wifi_stop", &[]);
    assert_eq!(p.events(), [STA_DISCONNECTED, STA_STOP]);
    p.wait(1_000);
    p.ok("esp_wifi_deinit_internal", &[]);
    assert!(p.events().is_empty());

    // What happened with the interrupt not served yet.
    let mut p = Program::ready(STA);
    p.station("there", "", 0);
    p.ok("esp_wifi_start", &[]);
    p.ok("esp_wifi_connect_internal", &[]);
    p.pass(50_000);
    p.did();
    p.ok("esp_wifi_stop", &[]);
    assert_eq!(p.events(), [STA_CONNECTED, STA_DISCONNECTED, STA_STOP]);
    p.wait(1_000);
    assert!(p.events().is_empty());

    // The station's go with the station, the access point's stay for the interrupt.
    let mut p = Program::ready(STA | AP);
    assert_eq!(p.ap("here", "", 0, 4), OK);
    p.ok("esp_wifi_start", &[]);
    p.did();
    p.ok("esp_wifi_scan_start", &[0, 0]);
    p.pass(100_000);
    p.join(PHONE, None);
    p.pass(1);
    p.ok("esp_wifi_set_mode", &[AP]);
    assert_eq!(p.events(), [SCAN_DONE, STA_STOP]);
    p.ok("esp_wifi_stop", &[]);
    assert_eq!(p.events(), [AP_STACONNECTED, AP_STOP]);
    p.wait(1_000);
    assert!(p.events().is_empty());
}

#[test]
fn a_mode_set_after_the_start_starts_and_stops_the_interfaces() {
    // esp_wifi_start's comment in the header: which mode starts what.
    let mut p = Program::ready(STA);
    p.ok("esp_wifi_start", &[]);
    assert_eq!(p.events(), [STA_START]);
    for (mode, events) in [
        (STA | AP, vec![AP_START]),
        (STA | AP, vec![]),
        (AP, vec![STA_STOP]),
        (STA, vec![STA_START, AP_STOP]),
        (0, vec![STA_STOP]),
    ] {
        p.ok("esp_wifi_set_mode", &[mode]);
        assert_eq!(p.events(), events, "mode {mode}");
    }

    // A scan ends with its station: no network is found after it.
    p.ok("esp_wifi_set_mode", &[STA]);
    p.ok("esp_wifi_scan_start", &[0, 0]);
    p.ok("esp_wifi_set_mode", &[AP]);
    p.wait(200_000);
    assert_eq!(p.events(), [STA_START, STA_STOP, AP_START]);
}

#[test]
fn settings_for_the_next_connection_leave_the_one_it_has() {
    let mut p = Program::connected();
    assert_eq!(p.station("other", "", 0), OK);
    let on_there = |p: &mut Program| {
        p.ok("esp_wifi_sta_get_ap_info", &[ARG]);
        assert_eq!(p.read(ARG + 6, 6), b"there\0");
        assert_eq!(p.read(ARG + 48, 1), [WPA2 as u8]);
    };
    on_there(&mut p);
    // Nor does another network outside.
    p.chip.set_wifi_network(Some(("elsewhere", None)));
    on_there(&mut p);
    p.ok("esp_wifi_disconnect_internal", &[]);
    p.wait(100);
    let did = p.did();
    let [Did::Event(STA_DISCONNECTED, data)] = &did[..] else {
        panic!("{did:?}");
    };
    assert_eq!(&data[..6], b"there\0");

    // A connection whose time has come is made to the network there was at that time,
    // whether or not anyone had looked.
    let mut p = Program::ready(STA);
    p.station("there", "", 0);
    p.ok("esp_wifi_start", &[]);
    p.ok("esp_wifi_connect_internal", &[]);
    p.pass(50_000);
    p.chip.set_wifi_network(Some(("elsewhere", None)));
    p.wait(1);
    assert_eq!(p.events(), [STA_START, STA_CONNECTED]);
}

#[test]
fn the_network_around_the_chip_can_change_as_it_runs() {
    let around = |name: Option<&str>, password: Option<&str>| NetworkInput::Around {
        name: name.map(str::to_string),
        password: password.map(str::to_string),
    };
    let mut p = Program::ready(STA);
    p.ok("esp_wifi_start", &[]);
    // The password is another: reason 204 (the guide's "Wi-Fi Reason Code").
    p.network(around(Some("there"), Some("another one")));
    assert_eq!(p.station("there", "open sesame", 0), OK);
    p.ok("esp_wifi_connect_internal", &[]);
    p.wait(50_000);
    assert_eq!(p.events(), [STA_START, STA_DISCONNECTED]);
    assert!(p.heard().is_empty());
    // The right one; and on a network, a change matters only to the next connection.
    p.network(around(Some("there"), Some("open sesame")));
    p.ok("esp_wifi_connect_internal", &[]);
    p.wait(50_000);
    p.network(around(Some("elsewhere"), None));
    p.wait(1_000);
    assert_eq!(p.events(), [STA_CONNECTED]);
    p.ok("esp_wifi_disconnect_internal", &[]);
    p.ok("esp_wifi_connect_internal", &[]);
    p.wait(50_000);
    assert_eq!(p.events(), [STA_DISCONNECTED, STA_DISCONNECTED]);
    // And any network again.
    p.network(around(None, None));
    p.ok("esp_wifi_connect_internal", &[]);
    p.wait(50_000);
    assert_eq!(p.events(), [STA_CONNECTED]);
}

#[test]
fn connecting_and_scanning_exclude_each_other() {
    // esp_wifi_scan_start's and esp_wifi_scan_stop's ESP_ERR_WIFI_STATE: "WiFi is still
    // connecting".
    let mut p = Program::ready(STA);
    p.station("there", "", 0);
    p.ok("esp_wifi_start", &[]);
    p.ok("esp_wifi_connect_internal", &[]);
    assert_eq!(p.call("esp_wifi_scan_start", &[0, 0]), STATE);
    assert_eq!(p.call("esp_wifi_scan_stop", &[]), STATE);
    p.wait(50_000);
    assert_eq!(p.events(), [STA_START, STA_CONNECTED]);

    // esp_wifi_connect, attention 3: "it will abort scanning".
    let mut p = Program::ready(STA);
    p.station("there", "", 0);
    p.ok("esp_wifi_start", &[]);
    p.ok("esp_wifi_scan_start", &[0, 0]);
    p.ok("esp_wifi_connect_internal", &[]);
    p.wait(200_000);
    let ended = Did::Event(SCAN_DONE, vec![0; 8]);
    assert_eq!(p.did()[1], ended, "with none found");
    p.ok("esp_wifi_scan_get_ap_num", &[ARG]);
    assert_eq!(p.read(ARG, 2), [0, 0]);
}

#[test]
fn the_channel_and_the_bandwidths_read_back() {
    let mut p = Program::ready(STA);
    p.ok("esp_wifi_start", &[]);
    for (channel, result) in [(14, OK), (15, INVALID_ARG), (0, INVALID_ARG), (1, OK)] {
        assert_eq!(p.call("esp_wifi_set_channel", &[channel, 0]), result);
        p.ok("esp_wifi_get_channel", &[ARG, ARG + 4]);
        let now = if channel == 1 { 1 } else { 14 };
        assert_eq!(p.read(ARG, 1), [now], "after {channel}");
    }
    // wifi_bandwidths_t of WIFI_BW20, 1.
    p.ok("esp_wifi_get_bandwidths", &[0, ARG]);
    assert_eq!(p.read(ARG, 8), [1, 0, 0, 0, 1, 0, 0, 0]);
}

#[test]
fn frames_lost_by_a_stop_take_no_time_from_those_after_it() {
    let mut p = Program::access_point("", 4);
    for n in 0..30 {
        assert_eq!(p.send(1, &frame(PHONE, n)), OK);
    }
    p.ok("esp_wifi_stop", &[]);
    p.ok("esp_wifi_start", &[]);
    p.heard();
    let at = p.chip.now();
    assert_eq!(p.send(1, &frame(PHONE, 99)), OK);
    p.wait(10_000);
    assert_eq!(
        p.heard_at(),
        [(at + 200 * US, sent(Side::AccessPoint, frame(PHONE, 99)))]
    );
}

#[test]
fn passwords_are_not_shown_by_debug() {
    let mut p = Program::connected();
    p.chip
        .set_wifi_network(Some(("there", Some("open barley"))));
    // (Of the driver alone: the program's memory is the program's.)
    let all = format!("{:?}", p.chip);
    let bytes = format!("{:?}", b"open sesame".to_vec());
    let bytes = bytes.trim_matches(['[', ']']);
    let driver = &all[all.find("driver: ").unwrap()..];
    let driver = &driver[..driver.len().min(2_000)];
    assert!(!all.contains("open barley"));
    assert!(!driver.contains(bytes), "{driver}");
    let join = NetworkInput::Join {
        mac: PHONE,
        password: Some("open sesame".into()),
    };
    let around = NetworkInput::Around {
        name: Some("there".into()),
        password: Some("open sesame".into()),
    };
    for (input, kind) in [(join, "Join"), (around, "Around")] {
        let shown = format!("{input:?}");
        assert!(shown.contains(kind) && !shown.contains("sesame"), "{shown}");
    }
}
