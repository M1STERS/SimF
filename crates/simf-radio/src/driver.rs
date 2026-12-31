//! Espressif's radio libraries, answered at their boundary. A program carries them as
//! compiled functions (`esp_wifi_start`, ...) that talk to undocumented radio registers.
//! SimF runs none of them: when a core reaches one, SimF does what its documentation says
//! and returns, as the chips' crates do for the ROM's functions.
//!
//! - **Finding them**: by name, in the ELF's symbols ([`Functions::find`]). The chip's
//!   crate stops the core at each one.
//! - **Calling the program back**: the libraries report by calling functions the program
//!   gave them (its tables of [`os`](crate::os), the receive callbacks). SimF gives the
//!   chip's crate each call to make ([`Next::Call`]) and goes on when it returns
//!   ([`Driver::back`]). Meanwhile it keeps a frame of the program's stack, as the
//!   libraries' own code would (more).
//! - **From where**: with esp-radio's table of functions (version 9), from the interrupt.
//!   With ESP-IDF's (version 8, Arduino's), from a task of the driver, as Espressif's
//!   library does: ESP-IDF's event loop and network stack may not be called from an
//!   interrupt. The interrupt then only wakes the task.
//! - **What it means**: SimF's model of the libraries, not the libraries. The structures
//!   and the numbers are those of Espressif's headers; what a call does, [`crate::wifi`]
//!   says.

mod vhci;

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use simf_core::{Air, NetworkInput, NetworkOutput, Side};
use simf_mcu::Ticks;

use crate::os::{self, Interrupt, Os};
use crate::wifi::{
    ApConfig, Event, Found, Network, PEERS, Packet, Peer, RSSI, Radio, Ready, SECRET_PEERS,
    StationConfig, err,
};

/// The stack SimF takes while it calls the program from esp-radio's interrupt: an event's
/// data at its bottom.
const FRAME: u32 = 128;
/// The same with ESP-IDF, whose settings are kept through it.
const LARGE_FRAME: u32 = 256;

/// `wifi_osi_funcs_t`'s `_version` and `_magic`: ESP_WIFI_OS_ADAPTER_VERSION of esp-radio
/// 1.0.0-beta.1 (esp-wifi-sys-esp32c3 0.3.0) and of ESP-IDF v5.5.5, and
/// ESP_WIFI_OS_ADAPTER_MAGIC.
const RUST: u32 = 9;
const IDF: u32 = 8;
const MAGIC: u32 = 0xDEAD_BEAF;

/// The driver's task, as ESP-IDF's guide tells of Espressif's: priority 23, on core 0 ("Wi-Fi
/// Task": "pinned to Core 0 by default", ESP_TASKD_EVENT_PRIO and esp_task.h). Its stack
/// is the header's default, in bytes (assumed enough: SimF's part of it is small).
const TASK_PRIORITY: u32 = 23;
const TASK_STACK: u32 = 6656;
/// `OSI_FUNCS_TIME_BLOCKING` (wifi_os_adapter.h).
const FOREVER: u32 = 0xffff_ffff;

/// The names of the libraries' functions: Wi-Fi's, the PHY's, the coexistence's and
/// Bluetooth's.
const PREFIXES: [&str; 14] = [
    "esp_wifi_",
    "esp_supplicant_",
    "esp_now_",
    "esp_mesh_",
    "esp_eap_",
    "esp_coex_",
    "coex_",
    "phy_",
    "ant_",
    "register_chipv7_phy",
    "get_phy_version_str",
    "pm_beacon_offset_funcs_empty_init",
    "btdm_",
    "API_vhci",
];

/// The functions whose presence tells that the program has the driver: Wi-Fi's and
/// Bluetooth's first ones.
const WIFI: &str = "esp_wifi_init_internal";
const BLUETOOTH: &str = vhci::INIT;
/// A function only ESP-IDF's open code has: the program is ESP-IDF's (Arduino's).
const OPEN: &str = "esp_wifi_init";
/// The step of ESP-IDF's start-up that starts sharing the radio out.
const SHARING: &str = "__esp_system_init_fn_init_coexist";

/// The functions with the libraries' names that ESP-IDF v5.5.5 has in open code, as the
/// open libraries of Arduino's core 3.3.12 define them (a name that ends in `_`: all that
/// start so): the program runs them.
const OPENS: [&str; 66] = [
    "esp_coex_preference_set",
    "esp_coex_version_get",
    "esp_mesh_send_event_internal",
    "esp_wifi_ap_get_sta_list_with_ip",
    "esp_wifi_bt_power_domain_off",
    "esp_wifi_bt_power_domain_on",
    "esp_wifi_build_rsnxe",
    "esp_wifi_clear_default_wifi_driver_and_handlers",
    "esp_wifi_connect",
    "esp_wifi_create_if_driver",
    "esp_wifi_deinit",
    "esp_wifi_destroy_if_driver",
    "esp_wifi_disconnect",
    "esp_wifi_get_if_mac",
    "esp_wifi_init",
    "esp_wifi_is_if_ready_when_started",
    "esp_wifi_power_domain_off",
    "esp_wifi_power_domain_on",
    "esp_wifi_register_if_rxcb",
    "esp_wifi_register_owe_cb",
    "esp_wifi_register_wpa3_ap_cb",
    "esp_wifi_register_wpa3_cb",
    "esp_wifi_set_default_wifi_ap_handlers",
    "esp_wifi_set_default_wifi_nan_handlers",
    "esp_wifi_set_default_wifi_sta_handlers",
    "esp_wifi_set_okc_support",
    "esp_wifi_sta_enterprise_disable",
    "esp_wifi_sta_enterprise_enable",
    "esp_wifi_unregister_wpa3_cb",
    "esp_wifi_wps_disable",
    "esp_wifi_wps_enable",
    "esp_wifi_wps_start",
    "esp_supplicant_common_deinit",
    "esp_supplicant_common_init",
    "esp_supplicant_disable_pmk_caching",
    "esp_supplicant_handle_scan_done_evt",
    "esp_supplicant_str_to_mac",
    "esp_supplicant_unset_all_appie",
    "coex_module_disable",
    "coex_module_enable",
    "phy_ant_clr_update_flag",
    "phy_ant_need_update",
    "phy_ant_update",
    "phy_clr_modem_flag",
    "phy_enabled_modem_contains",
    "phy_enter_critical",
    "phy_exit_critical",
    "phy_get_lock",
    "phy_get_modem_flag",
    "phy_get_tsens_value",
    "phy_i2c_enter_critical",
    "phy_i2c_exit_critical",
    "phy_module_disable",
    "phy_module_enable",
    "phy_module_has_clock_bits",
    "phy_printf",
    "phy_set_modem_flag",
    "phy_set_pwdet_power",
    "phy_set_tsens_power",
    "phy_track_pll",
    "phy_track_pll_deinit",
    "phy_track_pll_init",
    "phy_wait_freq_hw_hop_done",
    "esp_coex_common_",
    "esp_eap_client_",
    "esp_wifi_sta_wpa2_",
];

/// Of the libraries of an ESP-IDF program, those that only set the radio up, or share it
/// between Wi-Fi and Bluetooth: answered with 0 and nothing else.
const SILENT: [&str; 7] = [
    "phy_",
    "ant_",
    "coex_",
    "esp_coex_",
    "register_chipv7_phy",
    "get_phy_version_str",
    "pm_beacon_offset_funcs_empty_init",
];

/// Answered with ESP_OK and nothing else: the radio's own set-up, whose effects SimF does
/// not model.
const NOTHING: [&str; 15] = [
    "esp_supplicant_deinit",
    "esp_supplicant_init",
    "esp_wifi_internal_reg_netstack_buf_cb",
    "esp_wifi_internal_set_log_level",
    "esp_wifi_internal_set_sta_ip",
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
const SETTINGS: [&str; 18] = [
    "esp_wifi_set_band_mode",
    "esp_wifi_set_bandwidth",
    "esp_wifi_set_bandwidths",
    "esp_wifi_set_country",
    "esp_wifi_set_country_code",
    "esp_wifi_set_event_mask",
    "esp_wifi_set_inactive_time",
    "esp_wifi_set_keep_alive_time",
    "esp_wifi_set_max_tx_power",
    "esp_wifi_set_protocol",
    "esp_wifi_set_protocols",
    "esp_wifi_set_ps",
    "esp_wifi_set_rssi_threshold",
    "esp_wifi_set_sleep_min_active_time",
    "esp_wifi_set_sleep_wait_broadcast_data_time",
    "esp_wifi_config_11b_rate",
    "esp_wifi_config_espnow_rate",
    "esp_now_set_peer_rate_config",
];

/// The other functions SimF answers, in [`Driver::function`].
const ANSWERED: [&str; 55] = [
    WIFI,
    "esp_wifi_ap_get_sta_aid",
    "esp_wifi_ap_get_sta_list",
    "esp_wifi_clear_ap_list",
    "esp_wifi_connect_internal",
    "esp_wifi_deinit_internal",
    "esp_wifi_disconnect_internal",
    "esp_wifi_get_bandwidth",
    "esp_wifi_get_bandwidths",
    "esp_wifi_get_channel",
    "esp_wifi_get_config",
    "esp_wifi_get_country",
    "esp_wifi_get_country_code",
    "esp_wifi_get_mac",
    "esp_wifi_get_max_tx_power",
    "esp_wifi_get_mode",
    "esp_wifi_get_protocol",
    "esp_wifi_get_ps",
    "esp_wifi_get_user_init_flag_internal",
    "esp_wifi_internal_free_rx_buffer",
    "esp_wifi_internal_reg_rxcb",
    "esp_wifi_internal_tx",
    "esp_wifi_scan_get_ap_num",
    "esp_wifi_scan_get_ap_record",
    "esp_wifi_scan_get_ap_records",
    "esp_wifi_scan_start",
    "esp_wifi_set_channel",
    "esp_wifi_set_config",
    "esp_wifi_set_mac",
    "esp_wifi_set_mode",
    "esp_wifi_set_storage",
    "esp_wifi_set_tx_done_cb",
    "esp_wifi_sta_get_aid",
    "esp_wifi_sta_get_ap_info",
    "esp_wifi_sta_get_rssi",
    "esp_wifi_start",
    "esp_wifi_stop",
    // The same without esp-radio's detour, for other programs.
    "esp_wifi_connect",
    "esp_wifi_disconnect",
    "esp_wifi_scan_stop",
    "esp_now_add_peer",
    "esp_now_deinit",
    "esp_now_del_peer",
    "esp_now_get_peer",
    "esp_now_get_peer_num",
    "esp_now_get_version",
    "esp_now_init",
    "esp_now_is_peer_exist",
    "esp_now_mod_peer",
    "esp_now_register_recv_cb",
    "esp_now_register_send_cb",
    "esp_now_send",
    "esp_now_set_pmk",
    "esp_now_unregister_recv_cb",
    "esp_now_unregister_send_cb",
];

/// Whether SimF has an answer to the function `name`.
fn answered(name: &str, idf: bool) -> bool {
    NOTHING.contains(&name)
        || SETTINGS.contains(&name)
        || ANSWERED.contains(&name)
        || (idf && silent(name))
}

/// A symbol of the program's ELF.
#[derive(Debug, Clone, Copy)]
pub struct Symbol<'a> {
    /// Its name.
    pub name: &'a str,
    /// Its address.
    pub at: u32,
    /// Whether it is a function where the program may run (not the ROM's).
    pub runs: bool,
    /// Whether it is seen from the whole program.
    pub global: bool,
}

/// The libraries' functions in a program, by address, and what else SimF needs of its
/// symbols.
#[derive(Debug, Clone, Default)]
pub struct Functions {
    at: BTreeMap<u32, String>,
    /// Where `WIFI_EVENT` is: the variable that names Wi-Fi's events to ESP-IDF's loop.
    event_base: u32,
    /// ESP-IDF's (Arduino's) program.
    idf: bool,
    /// Where [`vhci::KERNEL`]'s functions and [`vhci::ISR`] are: 0 if not there.
    kernel: [u32; vhci::KERNEL.len()],
    isr: u32,
}

impl Functions {
    /// The libraries' functions among a program's symbols: none if it has no driver.
    /// An address that also has a name of the program's own (esp-radio's
    /// `__esp_radio_...`, linked under the driver's names) is not the driver's.
    pub fn find<'a>(symbols: impl Iterator<Item = Symbol<'a>> + Clone) -> Self {
        let has = |name| symbols.clone().any(|s| s.runs && s.name == name);
        // (Every ESP-IDF program for the ESP32-C3 starts the library that shares the radio
        // out, whether it uses the radio or not.)
        if !has(WIFI) && !has(BLUETOOTH) && !has(SHARING) {
            return Functions::default();
        }
        let idf = has(OPEN) || has("esp_bt_controller_init") || has(SHARING);
        let open = |name: &str| {
            idf && !NOTHING.contains(&name)
                && OPENS
                    .iter()
                    .any(|o| name == *o || (o.ends_with('_') && name.starts_with(o)))
        };
        let mut names = BTreeMap::new();
        let mut own = Vec::new();
        let mut event_base = 0;
        let mut kernel = [0; vhci::KERNEL.len()];
        let mut isr = 0;
        for Symbol {
            name,
            at,
            runs,
            global,
        } in symbols
        {
            if name == "WIFI_EVENT" && idf {
                event_base = at;
            }
            if let Some(k) = vhci::KERNEL.iter().position(|n| *n == name) {
                kernel[k] = at;
            }
            // (ESP-IDF's open code has functions of its own, not seen from outside, with
            // names like the libraries'.)
            if !runs || (idf && !global) {
                continue;
            }
            if name.starts_with("__esp_") {
                own.push(at);
            } else if (vhci::OTHERS.contains(&name) || PREFIXES.iter().any(|p| name.starts_with(p)))
                && !open(name)
            {
                if name == vhci::ISR {
                    isr = at;
                }
                // Of several names, one SimF answers.
                let kept: &mut String = names.entry(at).or_insert_with(|| name.to_string());
                if !answered(kept, idf) && answered(name, idf) {
                    *kept = name.to_string();
                }
            }
        }
        names.retain(|at, _| !own.contains(at));
        Functions {
            at: names,
            event_base,
            idf,
            kernel,
            isr,
        }
    }

    /// Whether one is at `address`.
    pub fn has(&self, address: u32) -> bool {
        self.at.contains_key(&address)
    }

    /// Their addresses.
    pub fn addresses(&self) -> impl Iterator<Item = u32> {
        self.at.keys().copied()
    }

    /// Whether the program has the Wi-Fi driver (not Bluetooth's alone).
    fn wifi(&self) -> bool {
        self.at.values().any(|name| name == WIFI)
    }

    /// Whether it has the Bluetooth controller.
    fn bluetooth(&self) -> bool {
        self.at.values().any(|name| name == BLUETOOTH)
    }
}

/// What differs between the chips.
#[derive(Debug, Clone, Copy)]
pub struct Site {
    /// The words of `wifi_osi_funcs_t` where `_nvs_open` and `_magic` are.
    pub nvs_open: u32,
    /// See `nvs_open`.
    pub magic: u32,
    /// The CPU interrupt SimF gives the Wi-Fi driver.
    pub interrupt: u32,
    /// Addresses of SimF's own, where no program or ROM has a function: the interrupt's
    /// handler and the task.
    pub handler: u32,
    /// See `handler`.
    pub task: u32,
    /// Bluetooth's.
    bluetooth: vhci::Site,
}

impl Site {
    /// The addresses of the ESP32's Bluetooth: the interrupt's handler and the task.
    pub const fn bluetooth(&self) -> [u32; 2] {
        [self.bluetooth.handler, self.bluetooth.task]
    }
}

/// The ESP32's.
pub const ESP32: Site = Site {
    nvs_open: 75,
    magic: 120,
    // The one ESP-IDF v5.5.5 leaves to Wi-Fi: a level interrupt of priority 1.
    interrupt: 0,
    handler: 0x4006_9000,
    task: 0x4006_9040,
    bluetooth: vhci::ESP32,
};

/// The ESP32-C3's.
pub const ESP32C3: Site = Site {
    nvs_open: 73,
    magic: 119,
    interrupt: 1,
    handler: 0x4005_FFE0,
    task: 0x4005_FFD0,
    bluetooth: vhci::ESP32C3,
};

/// The program's memory and the simulation's messages, as the chip gives them.
pub trait Program {
    /// `n` bytes from `at` on, if there is memory.
    fn read(&self, at: u32, n: u32) -> Option<Vec<u8>>;
    /// Writes to RAM, all of it or none.
    fn write(&mut self, at: u32, bytes: &[u8]) -> bool;
    /// Something for the simulation's log.
    fn log(&mut self, words: String);
    /// Something for its messages.
    fn warn(&mut self, words: String);
    /// The chip's own address: its Wi-Fi station's.
    fn mac(&self) -> [u8; 6];
}

/// Why a program cannot go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// It called a function SimF does not answer.
    Function(String),
    /// Its table of functions is of a version SimF does not know.
    Version(Option<u32>),
    /// The same of its Bluetooth's.
    BluetoothVersion(u32),
    /// Its stack is not in memory at this address.
    Stack(u32),
}

/// What the core does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// It goes back to the caller with this result.
    Return(u32),
    /// It calls a function of the program, and then [`Driver::back`].
    Call {
        /// The function.
        function: u32,
        /// Its arguments.
        args: [u32; 8],
    },
}

/// A step's argument.
#[derive(Debug, Clone, Copy)]
enum Arg {
    Word(u32),
    /// An address in the frame.
    Frame(u32),
}

/// What follows once a buffer the program gave is filled.
#[derive(Debug, Clone, Copy)]
enum Filled {
    /// The receive callback of an interface takes it, and frees it later.
    Received(Side),
    /// This callback takes (buffer, the buffer from here on, a number); then it is freed.
    Shown {
        function: u32,
        second: Option<u32>,
        third: u32,
    },
    /// An HCI packet, for the Bluetooth host's callback; then it is freed.
    Hci,
}

/// One thing to do in the program, in turn.
#[derive(Debug, Clone)]
enum Op {
    /// Call the function at an address, with these bytes in the frame first.
    Call(u32, Vec<Arg>, Vec<(u32, Vec<u8>)>),
    /// Post an event through `_event_post`.
    Event(u32, Vec<u8>),
    /// Ask for memory for these bytes; each pair is the place of a pointer in them, and
    /// where in them it points.
    Buffer(Vec<u8>, Vec<(u32, u32)>, Filled),
    /// Fill the memory just given.
    Fill(Vec<u8>, Vec<(u32, u32)>, Filled),
    /// Something of SimF's own, with what the last call gave.
    Then(Then),
}

#[derive(Debug, Clone, Copy)]
enum Then {
    /// The queue the task waits on was made.
    Queue,
    /// The task was made: its handle is in the frame.
    Task,
    /// The task waits for the interrupt.
    Wait,
    /// It hands over the first thing that waits, if any does.
    Work,
    /// Yield, if the interrupt woke a task (the frame's first word).
    Yield,
    /// The saved settings were opened: read interface `n`'s, or close them.
    Load(u32),
    /// They were read.
    Loaded(u32),
    /// The saved settings were opened to write interface `n`'s.
    Save(u32),
    /// A scan's caller waits for it, on the queue just made.
    AwaitScan,
    /// Of the Bluetooth controller's.
    Bluetooth(vhci::Step),
}

/// A call into the program under way, by its frame.
#[derive(Debug, Clone)]
struct Nest {
    result: u32,
    ops: VecDeque<Op>,
    /// Whether it may wait: a task of the driver's.
    task: bool,
}

/// The libraries' own state, beside the radio's.
#[derive(Debug, Clone, Default)]
struct Calls {
    nests: BTreeMap<u32, Nest>,
    /// `wifi_osi_funcs_t`'s address.
    osi: u32,
    /// The driver's task and the queue it waits on: ESP-IDF's way.
    in_task: bool,
    task: u32,
    queue: u32,
    /// The task's frame.
    task_frame: u32,
    /// Whether the interrupt woke the task since it last looked.
    told: bool,
    /// The queue on which a scan's caller waits.
    scan: u32,
    /// Whether settings are saved in the flash (WIFI_STORAGE_FLASH, the default).
    save: bool,
    /// The program's callbacks: received frames, by interface; a sent one; ESP-NOW's.
    receive: [u32; 2],
    sent: u32,
    now_receive: u32,
    now_sent: u32,
    /// The interfaces' settings as the program gave them, for `esp_wifi_get_config`.
    config: [Vec<u8>; 2],
    /// esp_wifi_set_ps's, for esp_wifi_get_ps.
    power_save: u32,
}

/// The libraries of one chip's program.
#[derive(Clone)]
pub struct Driver {
    functions: Arc<Functions>,
    site: Site,
    radio: Radio,
    calls: Calls,
    vhci: vhci::Vhci,
}

/// Not what it holds: the networks' passwords are in it.
impl std::fmt::Debug for Driver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

/// `wifi_config_t`'s size: the larger of its members', the station's.
const CONFIG: u32 = 184;
/// `wifi_ap_record_t`'s size.
const RECORD: usize = 92;
/// "Beacon interval, which should be multiples of 100. Unit: TU(time unit, 1 TU = 1024 us)",
/// 100 unless the program sets another (the header's `wifi_ap_config_t`).
const BEACON: Ticks = 100 * 1024 * (crate::TICK_HZ / 1_000_000);
/// The devices an access point takes: ESP_WIFI_MAX_CONN_NUM of ESP-IDF's header, for both
/// chips, and of esp-radio's for the ESP32-C3.
const DEVICES: usize = 15;
const RUST_DEVICES: usize = 10;
/// `wifi_sta_info_t`'s size, and how many of them `wifi_sta_list_t` has before their number.
const DEVICE: usize = 12;
const LIST: usize = DEVICES;
/// `esp_now_peer_info_t`'s size.
const PEER_INFO: u32 = 36;

/// The settings in the flash, through the program's own functions: the space Espressif's
/// driver uses, with names of SimF's in it.
const SPACE: &[u8] = b"nvs.net80211\0";
const KEYS: [&[u8]; 2] = [b"simf.sta\0", b"simf.ap\0"];
/// NVS_READWRITE.
const READ_WRITE: u32 = 1;
/// Where each thing is in the frame: the space's name or the key, the handle, a length,
/// the settings.
const AT_NAME: u32 = 0;
const AT_HANDLE: u32 = 16;
const AT_LENGTH: u32 = 20;
const AT_CONFIG: u32 = 24;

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

fn mac(bytes: &[u8]) -> [u8; 6] {
    std::array::from_fn(|k| bytes[k])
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

/// The `wifi_ap_config_t` of an access point that no program has set, as a DevKit's driver
/// gives it (read from an ESP32-D0WD-V3 with the Arduino core 3): `ESP_` and the last three
/// bytes of its address, open, on channel 1, for 10 devices, with a beacon each 100 units.
fn first_ap_config(mac: [u8; 6]) -> Vec<u8> {
    let name = format!("ESP_{:02X}{:02X}{:02X}", mac[3], mac[4], mac[5]);
    let mut bytes = vec![0; CONFIG as usize];
    bytes[..name.len()].copy_from_slice(name.as_bytes());
    bytes[96] = name.len() as u8;
    bytes[97] = 1;
    bytes[105] = 10;
    bytes[106..108].copy_from_slice(&100_u16.to_le_bytes());
    bytes
}

/// `esp_now_peer_info_t`.
fn peer(bytes: &[u8]) -> Result<Peer, u32> {
    Ok(Peer {
        mac: mac(bytes),
        key: std::array::from_fn(|k| bytes[6 + k]),
        channel: bytes[22],
        side: side(word(bytes, 24)).map_err(|_| err::now::ARG)?,
        encrypt: bytes[28] != 0,
        private: word(bytes, 32),
    })
}

fn peer_info(peer: &Peer) -> Vec<u8> {
    let mut out = vec![0; PEER_INFO as usize];
    out[..6].copy_from_slice(&peer.mac);
    out[6..22].copy_from_slice(&peer.key);
    out[22] = peer.channel;
    out[24..28].copy_from_slice(&number(peer.side).to_le_bytes());
    out[28] = peer.encrypt.into();
    out[32..].copy_from_slice(&peer.private.to_le_bytes());
    out
}

/// `esp_now_recv_info_t`, then what it points to: `wifi_pkt_rx_ctrl_t` (its signal strength
/// in the first byte, its rate and the rest left 0), the two addresses, the data. With its
/// pointers, and where the data is.
fn received(packet: &Packet) -> (Vec<u8>, Vec<(u32, u32)>, u32) {
    /// The larger of the two chips' `wifi_pkt_rx_ctrl_t`.
    const CTRL: u32 = 48;
    let mut out = vec![0; 12 + CTRL as usize];
    out[12] = RSSI as u8;
    out.extend(packet.from);
    out.extend(packet.to);
    out.extend(&packet.bytes);
    let from = 12 + CTRL;
    (out, vec![(0, from), (4, from + 6), (8, 12)], from + 12)
}

/// `wifi_tx_info_t`, then what it points to.
fn packet_sent(packet: &Packet, side: Side, arrived: bool) -> (Vec<u8>, Vec<(u32, u32)>) {
    let mut out = vec![0; 28];
    out[8..12].copy_from_slice(&number(side).to_le_bytes());
    out[16] = packet.bytes.len() as u8;
    out[24..28].copy_from_slice(&u32::from(!arrived).to_le_bytes());
    out.extend(packet.to);
    out.extend(packet.from);
    out.extend(&packet.bytes);
    (out, vec![(0, 28), (4, 34), (12, 40)])
}

/// A name in 32 bytes, zeros after it, and its length.
fn ssid(name: &[u8]) -> ([u8; 32], u8) {
    let mut out = [0; 32];
    let n = name.len().min(32);
    out[..n].copy_from_slice(&name[..n]);
    (out, n as u8)
}

/// `wifi_ap_record_t`, what SimF does not say left 0.
fn record(found: &Found) -> Vec<u8> {
    /// wifi_cipher_type_t's none and CCMP.
    const CIPHER: [u32; 2] = [0, 4];
    let cipher = CIPHER[usize::from(found.authmode != 0)].to_le_bytes();
    let mut out = vec![0; RECORD];
    out[..6].copy_from_slice(&found.bssid);
    out[6..38].copy_from_slice(&ssid(&found.ssid).0);
    out[39] = found.channel;
    out[44] = RSSI as u8;
    out[48..52].copy_from_slice(&found.authmode.to_le_bytes());
    out[52..56].copy_from_slice(&cipher);
    out[56..60].copy_from_slice(&cipher);
    out
}

/// An event's number (`wifi_event_t`) and its data (`wifi_event_..._t`).
fn event(event: &Event) -> (u32, Vec<u8>) {
    let device = |mac: &[u8; 6], aid: u8| [&mac[..], &[aid, 0]].concat();
    match event {
        Event::ScanDone { found } => (1, vec![0, 0, 0, 0, *found, 0, 0, 0]),
        Event::StationStart => (2, Vec::new()),
        Event::StationStop => (3, Vec::new()),
        Event::StationConnected(found) => {
            let (name, len) = ssid(&found.ssid);
            let mut data = name.to_vec();
            data.push(len);
            data.extend(found.bssid);
            data.push(found.channel);
            data.extend(found.authmode.to_le_bytes());
            // The association number, 1.
            data.extend([1, 0, 0, 0]);
            (4, data)
        }
        Event::StationDisconnected {
            ssid: name,
            reason,
            bssid,
        } => {
            let (name, len) = ssid(name);
            let mut data = name.to_vec();
            data.push(len);
            data.extend(bssid);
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
        Event::StationDisconnected { ssid, reason, .. } => {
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

/// What a function gives: its result, and what it does in the program before it returns.
type Answer = Result<Vec<Op>, u32>;

/// wifi_bandwidths_t: 20 MHz (WIFI_BW20) in both bands.
const BANDWIDTHS: [u8; 8] = [1, 0, 0, 0, 1, 0, 0, 0];
/// 802.11 b, g and n (WIFI_PROTOCOL_11B, ..._11G, ..._11N), the header's default.
const PROTOCOLS: u8 = 7;
/// esp_wifi_get_max_tx_power's, in quarters of a dBm: 20 dBm.
const POWER: u8 = 80;
/// wifi_country_t's default: "01", channels 1 to 11, 20 dBm, by the access point's
/// (esp_wifi_set_country's header).
const COUNTRY: [u8; 12] = [b'0', b'1', 0, 1, 11, 20, 0, 0, 0, 0, 0, 0];

fn read_word(program: &impl Program, at: u32) -> Option<u32> {
    program.read(at, 4).map(|b| word(&b, 0))
}

/// Writes what a function gives, or fails as Espressif's do with a null pointer.
fn give(program: &mut impl Program, at: u32, bytes: &[u8]) -> Result<(), u32> {
    if program.write(at, bytes) {
        Ok(())
    } else {
        Err(err::INVALID_ARG)
    }
}

impl Driver {
    /// The libraries of a program that has them, the radio off.
    pub fn new(functions: &Arc<Functions>, site: Site) -> Option<Box<Driver>> {
        (!functions.at.is_empty()).then(|| {
            Box::new(Driver {
                functions: Arc::clone(functions),
                site,
                radio: Radio::new(if functions.idf { DEVICES } else { RUST_DEVICES }),
                calls: Calls::default(),
                vhci: vhci::Vhci::new(site.bluetooth),
            })
        })
    }

    /// Whether the program has the Wi-Fi driver, not Bluetooth's alone.
    pub fn has_wifi(&self) -> bool {
        self.functions.wifi()
    }

    /// Whether the program has the Bluetooth controller.
    pub fn has_bluetooth(&self) -> bool {
        self.functions.bluetooth()
    }

    /// The Wi-Fi network the program's station finds at `now`: its name, and its password
    /// if it has one; `None` for one of whatever name it looks for, which takes any
    /// password. It lasts through resets. A network the station is on, it stays on.
    pub fn set_network(&mut self, now: Ticks, network: Option<(&str, Option<&str>)>) {
        // A connection due by now is to the network there was.
        self.radio.settle(now);
        self.radio.network = network.map(|(name, password)| Network {
            name: name.into(),
            password: password.map(str::to_string),
        });
    }

    /// The network outside does `input` at `at`.
    pub fn receive(&mut self, at: Ticks, input: NetworkInput) {
        match input {
            NetworkInput::Air(Air::Bluetooth(air)) => self.vhci.controller.receive(at, air),
            input => self.radio.receive(at, input),
        }
    }

    /// Pushes what the radio did up to `now`.
    pub fn take(&mut self, now: Ticks, out: &mut Vec<(Ticks, NetworkOutput)>) {
        let before = out.len();
        self.radio.take(now, out);
        let sent = self.vhci.controller.take(now);
        if !sent.is_empty() {
            out.extend(
                sent.into_iter()
                    .map(|(at, air)| (at, NetworkOutput::Air(Air::Bluetooth(air)))),
            );
            out[before..].sort_by_key(|(at, _)| *at);
        }
    }

    /// The radio stops now, by a reset.
    pub fn off(&mut self, now: Ticks) {
        self.radio.power_off(now);
        self.vhci.off(now);
        self.calls = Calls::default();
    }

    /// When Wi-Fi's interrupt and Bluetooth's have something to do: now or before, if
    /// something waits.
    pub fn next(&self) -> [Option<Ticks>; 2] {
        let waits = self.calls.in_task && (self.calls.told || self.calls.task == 0);
        let wifi = if waits { None } else { self.radio.next() };
        [wifi, self.vhci.next()]
    }

    /// Whether the driver has the core run something at `pc`.
    #[inline]
    pub fn at(&self, pc: u32) -> bool {
        self.functions.at.contains_key(&pc)
    }

    /// Whether `pc` is SimF's own address for the interrupt's handler.
    pub fn is_handler(&self, pc: u32) -> bool {
        (pc == self.site.handler && self.calls.osi != 0) || self.is_vhci_handler(pc)
    }

    /// Whether `pc` is SimF's own address for the driver's task.
    pub fn is_task(&self, pc: u32) -> bool {
        (pc == self.site.task && self.calls.osi != 0) || self.is_vhci_task(pc)
    }

    /// The stack a call into the program takes: what [`Driver::enter`] writes to.
    pub fn frame(&self) -> u32 {
        if self.functions.idf {
            LARGE_FRAME
        } else {
            FRAME
        }
    }

    /// The core is at `pc`, one of the libraries' functions or one of SimF's own
    /// addresses, with these arguments; `frame` is where [`Driver::frame`] bytes of its
    /// stack are free. Nothing if it is none of them.
    pub fn enter(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        pc: u32,
        args: [u32; 8],
        frame: u32,
    ) -> Option<Result<Next, Fault>> {
        self.vhci.controller.set_mac(program.mac());
        if self.is_vhci_handler(pc) {
            return Some(self.vhci_interrupt(program, now, frame));
        }
        if self.is_vhci_task(pc) {
            return Some(self.vhci_task(program, now, frame));
        }
        if self.is_handler(pc) {
            return Some(self.interrupt(program, now, frame));
        }
        if self.is_task(pc) {
            // As Espressif's: it takes the interrupt on the core its task runs on.
            let mut ops = self.take_interrupt(program, Some(0));
            ops.push(Op::Then(Then::Wait));
            return Some(self.leave(program, now, 0, ops, frame, true));
        }
        let functions = Arc::clone(&self.functions);
        let name = functions.at.get(&pc)?;
        self.radio.mac = program.mac();
        self.radio.settle(now);
        Some(self.answer(program, now, name, args, frame))
    }

    /// Whether a function of the program is under way with this frame.
    pub fn called(&self, frame: u32) -> bool {
        self.calls.nests.contains_key(&frame)
    }

    /// The function of the program called with this frame returned `given`.
    pub fn back(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        given: u32,
        frame: u32,
    ) -> Option<Next> {
        let nest = self.calls.nests.remove(&frame)?;
        Some(self.go_on(program, now, nest, given, frame))
    }

    /// The interrupt's handler: esp-radio's program takes all that waits from here.
    /// ESP-IDF's is told through the queue of the driver's task.
    fn interrupt(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        frame: u32,
    ) -> Result<Next, Fault> {
        self.radio.settle(now);
        let ops = if self.calls.in_task {
            self.calls.told = true;
            let send = self.osi(program, os::WIFI.queue_send_from_isr);
            let queue = Arg::Word(self.calls.queue);
            vec![
                // The item: any word. The frame's first word: whether a task woke.
                Op::Call(send, vec![queue, Arg::Frame(4), Arg::Frame(0)], Vec::new()),
                Op::Then(Then::Yield),
            ]
        } else {
            let ready = self.radio.take_ready();
            ready
                .into_iter()
                .flat_map(|r| self.hand_over(program, r))
                .collect()
        };
        self.leave(program, now, 0, ops, frame, false)
    }

    /// What hands something that waits to the program.
    fn hand_over(&mut self, program: &mut impl Program, ready: Ready) -> Vec<Op> {
        match ready {
            Ready::Event(e) => {
                let ended = matches!(e, Event::ScanDone { .. });
                let mut ops = vec![self.post(program, &e)];
                if ended {
                    ops.extend(self.scan_ended(program));
                }
                ops
            }
            Ready::Frame(side, bytes) => {
                if self.calls.receive[number(side) as usize] == 0 {
                    return Vec::new();
                }
                vec![Op::Buffer(bytes, Vec::new(), Filled::Received(side))]
            }
            // wifi_tx_done_cb_t's (ifidx, data, data_len, txStatus). SimF has no copy of
            // the frame in the program's memory: null pointers.
            Ready::Sent(side, sent) => {
                let args = [number(side), 0, 0, u32::from(sent)];
                vec![call(self.calls.sent, &args)]
            }
            Ready::Packet(packet) if self.calls.now_receive != 0 => {
                let n = packet.bytes.len() as u32;
                let (bytes, pointers, data) = received(&packet);
                let shown = Filled::Shown {
                    function: self.calls.now_receive,
                    second: Some(data),
                    third: n,
                };
                vec![Op::Buffer(bytes, pointers, shown)]
            }
            Ready::PacketSent(packet, arrived) if self.calls.now_sent != 0 => {
                let ap = packet.from == self.radio.ap_mac();
                let side = if ap { Side::AccessPoint } else { Side::Station };
                let (bytes, pointers) = packet_sent(&packet, side, arrived);
                let shown = Filled::Shown {
                    function: self.calls.now_sent,
                    second: None,
                    // ESP_NOW_SEND_SUCCESS is 0, ESP_NOW_SEND_FAIL 1.
                    third: u32::from(!arrived),
                };
                vec![Op::Buffer(bytes, pointers, shown)]
            }
            Ready::Packet(_) | Ready::PacketSent(..) => Vec::new(),
        }
    }

    /// Lets go on who waits for a scan's end.
    fn scan_ended(&mut self, program: &impl Program) -> Option<Op> {
        let queue = std::mem::take(&mut self.calls.scan);
        let send = self.osi(program, os::WIFI.queue_send);
        let args = vec![Arg::Word(queue), Arg::Frame(4), Arg::Word(0)];
        (queue != 0).then(|| Op::Call(send, args, Vec::new()))
    }

    /// The posting of an event, told of in the simulation's log.
    fn post(&mut self, program: &mut impl Program, e: &Event) -> Op {
        let (id, data) = event(e);
        if let Some(words) = words(e) {
            program.log(words);
        }
        Op::Event(id, data)
    }

    /// Runs the libraries' function `name`: its result, after what it does in the program.
    fn answer(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        name: &str,
        a: [u32; 8],
        frame: u32,
    ) -> Result<Next, Fault> {
        if let Some(next) = self.vhci_function(program, now, name, a, frame) {
            return next;
        }
        if name == WIFI {
            self.check_version(program, a[0])?;
        }
        // It waits inside for the scan's end: from esp-radio's program there is no way.
        if name == "esp_wifi_scan_start" && a[1] & 0xff != 0 && !self.calls.in_task {
            return Err(Fault::Function(format!("{name}, blocking")));
        }
        if !answered(name, self.functions.idf) {
            return Err(Fault::Function(name.to_string()));
        }
        // Those whose result is no error code.
        let result = match name {
            "esp_wifi_get_user_init_flag_internal" => self.radio.started().is_ok().into(),
            "esp_now_is_peer_exist" => {
                let there = program.read(a[0], 6).is_some_and(|b| {
                    let peers = self.radio.peers();
                    peers.is_ok_and(|p| p.iter().any(|p| p.mac == mac(&b)))
                });
                there.into()
            }
            _ => err::OK,
        };
        match self.function(program, now, name, a) {
            Ok(ops) => self.leave(program, now, result, ops, frame, false),
            Err(code) => Ok(Next::Return(code)),
        }
    }

    /// The table of the program's functions must be one SimF knows: another version may
    /// have them in another order.
    fn check_version(&mut self, program: &impl Program, config: u32) -> Result<(), Fault> {
        let osi = read_word(program, config);
        let at = |n: u32| osi.and_then(|osi| read_word(program, osi.wrapping_add(4 * n)));
        let known = if self.functions.idf { IDF } else { RUST };
        let version = at(0);
        if version == Some(known) && at(self.site.magic) == Some(MAGIC) {
            Ok(())
        } else {
            Err(Fault::Version(version))
        }
    }

    fn function(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        name: &str,
        a: [u32; 8],
    ) -> Answer {
        if name == "esp_wifi_set_ps" {
            self.radio.initialized()?;
            self.calls.power_save = a[0];
        }
        if NOTHING.contains(&name) || (self.functions.idf && silent(name)) {
            return Ok(Vec::new());
        }
        if SETTINGS.contains(&name) {
            return self.radio.initialized().map(|()| Vec::new());
        }
        if name.starts_with("esp_now_") {
            return self.esp_now(program, now, name, a);
        }
        let radio = &mut self.radio;
        let mut events = Vec::new();
        match name {
            WIFI => {
                radio.init();
                if self.calls.config[1].is_empty() {
                    let bytes = first_ap_config(radio.ap_mac());
                    radio.keep_ap(ap_config(&bytes));
                    self.calls.config[1] = bytes;
                }
                if self.functions.idf {
                    radio.beacon = BEACON;
                }
                self.calls.osi = read_word(program, a[0]).ok_or(err::INVALID_ARG)?;
                self.calls.save = self.functions.idf;
                self.calls.in_task = self.functions.idf;
                return Ok(if self.calls.in_task {
                    self.make_task(program)
                } else {
                    self.take_interrupt(program, None)
                });
            }
            "esp_wifi_deinit_internal" => {
                radio.deinit()?;
                let mut ops = Vec::new();
                if self.calls.in_task {
                    self.calls.nests.remove(&self.calls.task_frame);
                    let delete = self.osi(program, os::WIFI.task_delete);
                    ops.push(call(delete, &[self.calls.task]));
                    let delete = self.osi(program, os::WIFI.queue_delete);
                    ops.push(call(delete, &[self.calls.queue]));
                }
                // Its callbacks go with it; the table stays for buffers freed later.
                self.calls = Calls {
                    osi: self.calls.osi,
                    nests: std::mem::take(&mut self.calls.nests),
                    ..Calls::default()
                };
                return Ok(ops);
            }
            "esp_wifi_set_mode" => events = radio.set_mode(now, a[0])?,
            "esp_wifi_get_mode" => {
                radio.initialized()?;
                give(program, a[0], &radio.mode().to_le_bytes())?;
            }
            "esp_wifi_start" => events = radio.start(now)?,
            "esp_wifi_stop" => events = radio.stop(now)?,
            "esp_wifi_set_storage" => {
                radio.initialized()?;
                // wifi_storage_t: WIFI_STORAGE_FLASH, WIFI_STORAGE_RAM.
                self.calls.save = a[0] == 0;
            }
            "esp_wifi_set_config" => {
                radio.initialized()?;
                let side = side(a[0])?;
                let bytes = program.read(a[1], CONFIG).ok_or(err::INVALID_ARG)?;
                self.configure(now, side, &bytes)?;
                let n = number(side);
                let changed = self.calls.config[n as usize] != bytes;
                self.calls.config[n as usize] = bytes;
                if self.calls.save && changed {
                    return Ok(self.open_settings(program, Then::Save(n)));
                }
            }
            "esp_wifi_get_config" => {
                radio.initialized()?;
                let side = side(a[0])?;
                let mut bytes = self.calls.config[number(side) as usize].clone();
                bytes.resize(CONFIG as usize, 0);
                give(program, a[1], &bytes)?;
            }
            "esp_wifi_get_ps" => {
                radio.initialized()?;
                give(program, a[0], &self.calls.power_save.to_le_bytes())?;
            }
            "esp_wifi_get_bandwidth" => {
                radio.initialized()?;
                side(a[0])?;
                give(program, a[1], &BANDWIDTHS[..4])?;
            }
            "esp_wifi_get_bandwidths" => {
                radio.initialized()?;
                side(a[0])?;
                give(program, a[1], &BANDWIDTHS)?;
            }
            "esp_wifi_get_protocol" => {
                radio.initialized()?;
                side(a[0])?;
                give(program, a[1], &[PROTOCOLS])?;
            }
            "esp_wifi_get_max_tx_power" => {
                radio.started()?;
                give(program, a[0], &[POWER])?;
            }
            "esp_wifi_get_country" => {
                radio.initialized()?;
                give(program, a[0], &COUNTRY)?;
            }
            "esp_wifi_get_country_code" => {
                radio.initialized()?;
                give(program, a[0], &COUNTRY[..3])?;
            }
            "esp_wifi_get_mac" => {
                let mac = radio.address(side(a[0])?);
                give(program, a[1], &mac)?;
            }
            // Another address would have to reach the network stack, which asked already.
            "esp_wifi_set_mac" => {
                radio.initialized()?;
                let same = Some(radio.address(side(a[0])?).to_vec()) == program.read(a[1], 6);
                if !same {
                    program.warn(
                        "the program sets a Wi-Fi address of its own, which SimF does not \
                         do: the radio keeps the chip's"
                            .into(),
                    );
                }
            }
            "esp_wifi_get_user_init_flag_internal" => {}
            "esp_wifi_get_channel" => {
                radio.initialized()?;
                give(program, a[0], &[radio.channel()])?;
                give(program, a[1], &[0; 4])?;
            }
            "esp_wifi_set_channel" => radio.set_channel(a[0] as u8)?,
            "esp_wifi_connect" | "esp_wifi_connect_internal" => radio.connect(now)?,
            "esp_wifi_disconnect" | "esp_wifi_disconnect_internal" => radio.disconnect(now)?,
            "esp_wifi_scan_start" => {
                // wifi_scan_config_t's first field: the name to look for, or null.
                let name = match a[0] {
                    0 => 0,
                    config => read_word(program, config).ok_or(err::INVALID_ARG)?,
                };
                let name = match name {
                    0 => None,
                    at => Some(field(&program.read(at, 33).ok_or(err::INVALID_ARG)?)),
                };
                radio.start_scan(now, name)?;
                if a[1] & 0xff != 0 {
                    let create = self.osi(program, os::WIFI.queue_create);
                    return Ok(vec![call(create, &[1, 4]), Op::Then(Then::AwaitScan)]);
                }
            }
            "esp_wifi_scan_stop" => radio.stop_scan(now)?,
            "esp_wifi_scan_get_ap_num" => {
                radio.started()?;
                let n = radio.found().len() as u16;
                give(program, a[0], &n.to_le_bytes())?;
            }
            "esp_wifi_scan_get_ap_record" => {
                radio.started()?;
                let found = radio.found().pop_front().ok_or(err::FAIL)?;
                give(program, a[0], &record(&found))?;
            }
            // "It will return the maximum number of records that can be stored" and
            // "will free the memory occupied by scanned AP list" (the header).
            "esp_wifi_scan_get_ap_records" => {
                radio.started()?;
                let most = program.read(a[0], 2).ok_or(err::INVALID_ARG)?;
                let most = usize::from(u16::from_le_bytes([most[0], most[1]]));
                let found = radio.found();
                let n = most.min(found.len());
                let bytes: Vec<u8> = found.iter().take(n).flat_map(record).collect();
                give(program, a[1], &bytes)?;
                give(program, a[0], &(n as u16).to_le_bytes())?;
                found.clear();
            }
            "esp_wifi_clear_ap_list" => {
                radio.started()?;
                radio.found().clear();
            }
            "esp_wifi_sta_get_ap_info" => {
                let found = radio.joined()?;
                give(program, a[0], &record(&found))?;
            }
            "esp_wifi_sta_get_rssi" => {
                radio.joined().map_err(|_| err::FAIL)?;
                give(program, a[0], &i32::from(RSSI).to_le_bytes())?;
            }
            "esp_wifi_sta_get_aid" => {
                let aid = u16::from(radio.joined().is_ok());
                give(program, a[0], &aid.to_le_bytes())?;
            }
            "esp_wifi_ap_get_sta_list" => {
                radio.started()?;
                let mut bytes = vec![0; LIST * DEVICE + 4];
                let devices = radio.devices();
                for (k, mac) in devices.iter().enumerate() {
                    bytes[k * DEVICE..][..6].copy_from_slice(mac);
                    bytes[k * DEVICE + 6] = RSSI as u8;
                }
                bytes[LIST * DEVICE] = devices.len() as u8;
                give(program, a[0], &bytes)?;
            }
            "esp_wifi_ap_get_sta_aid" => {
                let of = program.read(a[0], 6).ok_or(err::INVALID_ARG)?;
                let aid = radio.number_of(mac(&of)).ok_or(err::NOT_FOUND)?;
                give(program, a[1], &aid.to_le_bytes())?;
            }
            "esp_wifi_set_tx_done_cb" => {
                radio.initialized()?;
                self.calls.sent = a[0];
            }
            "esp_wifi_internal_reg_rxcb" => {
                let side = side(a[0])?;
                self.calls.receive[number(side) as usize] = a[1];
            }
            "esp_wifi_internal_tx" => {
                let side = side(a[0])?;
                let len = a[2] & 0xffff;
                radio.can_send(side, len as usize)?;
                let bytes = program.read(a[1], len).ok_or(err::INVALID_ARG)?;
                radio.send(now, side, bytes);
            }
            "esp_wifi_internal_free_rx_buffer" => {
                return Ok(vec![call(self.osi(program, os::WIFI.free), &[a[0]])]);
            }
            _ => unreachable!("every function of the tables is answered"),
        }
        // The interfaces' events are posted from inside the call: esp-radio 1.0.0-beta.1
        // (wifi/mod.rs) relies on esp_wifi_start's coming before it returns.
        let mut ops: Vec<Op> = events.iter().map(|e| self.post(program, e)).collect();
        if !self.radio.scanning() && name != "esp_wifi_scan_stop" && !events.is_empty() {
            ops.extend(self.scan_ended(program));
        }
        Ok(ops)
    }

    /// ESP-NOW's functions (esp_now.h).
    fn esp_now(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        name: &str,
        a: [u32; 8],
    ) -> Answer {
        let radio = &mut self.radio;
        let at = |program: &dyn Fn(u32, u32) -> Option<Vec<u8>>, at, n| {
            program(at, n).filter(|_| at != 0).ok_or(err::now::ARG)
        };
        match name {
            "esp_now_init" => radio.now_init()?,
            "esp_now_deinit" => {
                radio.now_deinit();
                self.calls.now_receive = 0;
                self.calls.now_sent = 0;
            }
            // ESP-IDF v5.5's is ESP-NOW 2.0.
            "esp_now_get_version" => {
                give(program, a[0], &2u32.to_le_bytes()).map_err(|_| err::now::ARG)?;
            }
            "esp_now_register_recv_cb" | "esp_now_unregister_recv_cb" => {
                radio.peers()?;
                let on = name == "esp_now_register_recv_cb";
                self.calls.now_receive = if on { a[0] } else { 0 };
            }
            "esp_now_register_send_cb" | "esp_now_unregister_send_cb" => {
                radio.peers()?;
                let on = name == "esp_now_register_send_cb";
                self.calls.now_sent = if on { a[0] } else { 0 };
            }
            "esp_now_set_pmk" => {
                let key = at(&|at, n| program.read(at, n), a[0], 16)?;
                radio.now_key(std::array::from_fn(|k| key[k]))?;
            }
            "esp_now_add_peer" | "esp_now_mod_peer" => {
                radio.peers()?;
                let info = at(&|at, n| program.read(at, n), a[0], PEER_INFO)?;
                radio.set_peer(peer(&info)?, name == "esp_now_mod_peer")?;
            }
            "esp_now_del_peer" => {
                radio.peers()?;
                radio.remove_peer(mac(&at(&|at, n| program.read(at, n), a[0], 6)?))?;
            }
            "esp_now_get_peer" => {
                radio.peers()?;
                let of = mac(&at(&|at, n| program.read(at, n), a[0], 6)?);
                let peers = radio.peers()?;
                let found = peers.iter().find(|p| p.mac == of);
                let info = peer_info(found.ok_or(err::now::NOT_FOUND)?);
                give(program, a[1], &info).map_err(|_| err::now::ARG)?;
            }
            "esp_now_get_peer_num" => {
                let peers = radio.peers()?;
                let secret = peers.iter().filter(|p| p.encrypt).count();
                debug_assert!(peers.len() <= PEERS && secret <= SECRET_PEERS);
                let mut bytes = (peers.len() as u32).to_le_bytes().to_vec();
                bytes.extend((secret as u32).to_le_bytes());
                give(program, a[0], &bytes).map_err(|_| err::now::ARG)?;
            }
            "esp_now_send" => {
                radio.peers()?;
                let to = match a[0] {
                    0 => None,
                    to => Some(mac(&at(&|at, n| program.read(at, n), to, 6)?)),
                };
                let data = at(&|at, n| program.read(at, n), a[1], a[2].min(0xffff))?;
                radio.send_packet(now, to, &data)?;
            }
            // esp_now_is_peer_exist: its result is made already.
            _ => {}
        }
        Ok(Vec::new())
    }

    fn configure(&mut self, now: Ticks, side: Side, bytes: &[u8]) -> Result<(), u32> {
        match side {
            Side::Station => self.radio.set_station(station_config(bytes)),
            Side::AccessPoint => self.radio.set_ap(now, ap_config(bytes)),
        }
    }

    /// The driver has its interrupt: esp-radio's program asks for the handler and lets it
    /// in; ESP-IDF's routes its source too.
    fn take_interrupt(&self, program: &impl Program, core: Option<u32>) -> Vec<Op> {
        let Interrupt::Routed { route, handler, on } = os::WIFI.interrupt else {
            unreachable!("Wi-Fi's table routes");
        };
        let n = self.site.interrupt;
        let mut ops = Vec::new();
        if let Some(core) = core {
            // Its source is 0, WIFI_MAC, in both chips; its priority 1.
            ops.push(call(self.osi(program, route), &[core, 0, n, 1]));
        }
        ops.push(call(self.osi(program, handler), &[n, self.site.handler, 0]));
        ops.push(call(self.osi(program, on), &[1 << n]));
        ops
    }

    /// Makes the queue and the task, and reads the saved settings.
    fn make_task(&mut self, program: &impl Program) -> Vec<Op> {
        let mut ops = vec![
            call(self.osi(program, os::WIFI.queue_create), &[1, 4]),
            Op::Then(Then::Queue),
        ];
        ops.extend(self.open_settings(program, Then::Load(0)));
        ops
    }

    /// Opens the settings in the flash.
    fn open_settings(&self, program: &impl Program, then: Then) -> Vec<Op> {
        let open = self.osi(program, self.site.nvs_open);
        let args = vec![
            Arg::Frame(AT_NAME),
            Arg::Word(READ_WRITE),
            Arg::Frame(AT_HANDLE),
        ];
        vec![
            Op::Call(open, args, vec![(AT_NAME, SPACE.to_vec())]),
            Op::Then(then),
        ]
    }

    /// The address of the program's function at word `n` of Wi-Fi's table.
    fn osi(&self, program: &impl Program, n: u32) -> u32 {
        read_word(program, self.calls.osi.wrapping_add(4 * n)).unwrap_or(0)
    }

    /// Leaves a function for its caller, with `result`, after `ops`.
    fn leave(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        result: u32,
        ops: Vec<Op>,
        frame: u32,
        task: bool,
    ) -> Result<Next, Fault> {
        if ops.is_empty() {
            return Ok(Next::Return(result));
        }
        if !program.write(frame, &vec![0; self.frame() as usize]) {
            return Err(Fault::Stack(frame));
        }
        let nest = Nest {
            result,
            ops: ops.into(),
            task,
        };
        Ok(self.go_on(program, now, nest, 0, frame))
    }

    /// Goes on with a call into the program, whose last function gave `given`: the next
    /// one, or back to the libraries' caller.
    fn go_on(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        mut nest: Nest,
        mut given: u32,
        frame: u32,
    ) -> Next {
        loop {
            let Some(op) = nest.ops.pop_front() else {
                return Next::Return(nest.result);
            };
            let (function, args) = match op {
                Op::Call(function, args, data) => {
                    for (at, bytes) in data {
                        // (The stack was checked when the frame was taken.)
                        program.write(frame + at, &bytes);
                    }
                    (function, args)
                }
                Op::Event(id, data) => {
                    let n = data.len() as u32;
                    program.write(frame, &data);
                    let data = if n == 0 { 0 } else { frame };
                    let base = match self.functions.event_base {
                        0 => 0,
                        at => read_word(program, at).unwrap_or(0),
                    };
                    let wait = if nest.task { FOREVER } else { 0 };
                    let args = [base, id, data, n, wait].map(Arg::Word).to_vec();
                    (self.osi(program, os::EVENT_POST), args)
                }
                Op::Buffer(bytes, pointers, filled) => {
                    let n = bytes.len() as u32;
                    let malloc = match filled {
                        Filled::Hci => self.vhci.malloc(program),
                        _ => self.osi(program, os::WIFI.malloc),
                    };
                    nest.ops.push_front(Op::Fill(bytes, pointers, filled));
                    (malloc, vec![Arg::Word(n)])
                }
                Op::Fill(mut bytes, pointers, filled) => {
                    let n = bytes.len() as u32;
                    for (at, to) in pointers {
                        bytes[at as usize..][..4]
                            .copy_from_slice(&given.wrapping_add(to).to_le_bytes());
                    }
                    if !program.write(given, &bytes) {
                        // No memory: the frame is lost, as on a board.
                        program.warn(
                            "the program had no memory for a frame its radio received: the \
                             frame is lost. Give its heap more memory"
                                .into(),
                        );
                        continue;
                    }
                    match filled {
                        Filled::Hci => {
                            nest.ops.push_front(call(self.vhci.free(program), &[given]));
                            (self.vhci.receive(), [given, n].map(Arg::Word).to_vec())
                        }
                        Filled::Received(side) => {
                            let function = self.calls.receive[number(side) as usize];
                            (function, [given, n, given].map(Arg::Word).to_vec())
                        }
                        Filled::Shown {
                            function,
                            second,
                            third,
                        } => {
                            let free = self.osi(program, os::WIFI.free);
                            nest.ops.push_front(call(free, &[given]));
                            let mut args = vec![Arg::Word(given)];
                            args.extend(second.map(|at| Arg::Word(given.wrapping_add(at))));
                            args.push(Arg::Word(third));
                            (function, args)
                        }
                    }
                }
                Op::Then(then) => {
                    let ops = self.then(program, now, then, given, frame);
                    ops.into_iter().rev().for_each(|op| nest.ops.push_front(op));
                    given = 0;
                    continue;
                }
            };
            // A callback the program did not give: nothing to call.
            if function == 0 {
                continue;
            }
            let args = std::array::from_fn(|k| match args.get(k) {
                Some(Arg::Word(v)) => *v,
                Some(Arg::Frame(at)) => frame + at,
                None => 0,
            });
            self.calls.nests.insert(frame, nest);
            return Next::Call { function, args };
        }
    }

    /// What a step of SimF's own leads to.
    fn then(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        then: Then,
        given: u32,
        frame: u32,
    ) -> Vec<Op> {
        let queues: Os = os::WIFI;
        match then {
            Then::Queue => {
                self.calls.queue = given;
                let create = self.osi(program, queues.task_create);
                let args = vec![
                    Arg::Word(self.site.task),
                    Arg::Frame(AT_NAME),
                    Arg::Word(TASK_STACK),
                    Arg::Word(0),
                    Arg::Word(TASK_PRIORITY),
                    Arg::Frame(AT_HANDLE),
                    Arg::Word(0),
                ];
                vec![
                    Op::Call(create, args, vec![(AT_NAME, b"wifi\0".to_vec())]),
                    Op::Then(Then::Task),
                ]
            }
            Then::Task => {
                self.calls.task = read_word(program, frame + AT_HANDLE).unwrap_or(0);
                Vec::new()
            }
            Then::Wait => {
                self.calls.task_frame = frame;
                let recv = self.osi(program, queues.queue_recv);
                let args = vec![
                    Arg::Word(self.calls.queue),
                    Arg::Frame(0),
                    Arg::Word(FOREVER),
                ];
                vec![Op::Call(recv, args, Vec::new()), Op::Then(Then::Work)]
            }
            Then::Work => {
                self.calls.told = false;
                self.radio.settle(now);
                match self.radio.take_first() {
                    Some(ready) => {
                        let mut ops = self.hand_over(program, ready);
                        ops.push(Op::Then(Then::Work));
                        ops
                    }
                    None => vec![Op::Then(Then::Wait)],
                }
            }
            Then::Yield => {
                let woke = read_word(program, frame).unwrap_or(0) != 0;
                let yields = self.osi(program, queues.yield_from_isr);
                woke.then(|| call(yields, &[])).into_iter().collect()
            }
            Then::Load(n) => {
                // Not opened: the program has no such memory.
                if given != 0 && n == 0 {
                    return Vec::new();
                }
                let handle = Arg::Word(read_word(program, frame + AT_HANDLE).unwrap_or(0));
                let Some(key) = KEYS.get(n as usize) else {
                    let close = self.osi(program, self.site.nvs_open + 1);
                    return vec![Op::Call(close, vec![handle], Vec::new())];
                };
                let get = self.osi(program, self.site.nvs_open + 4);
                let args = vec![
                    handle,
                    Arg::Frame(AT_NAME),
                    Arg::Frame(AT_CONFIG),
                    Arg::Frame(AT_LENGTH),
                ];
                let data = vec![
                    (AT_NAME, key.to_vec()),
                    (AT_LENGTH, CONFIG.to_le_bytes().to_vec()),
                ];
                vec![Op::Call(get, args, data), Op::Then(Then::Loaded(n))]
            }
            Then::Loaded(n) => {
                if given == 0
                    && let Some(bytes) = program.read(frame + AT_CONFIG, CONFIG)
                {
                    let side = [Side::Station, Side::AccessPoint][n as usize];
                    match side {
                        Side::Station => self.radio.keep_station(station_config(&bytes)),
                        Side::AccessPoint => self.radio.keep_ap(ap_config(&bytes)),
                    }
                    self.calls.config[n as usize] = bytes;
                }
                vec![Op::Then(Then::Load(n + 1))]
            }
            Then::Save(n) => {
                if given != 0 {
                    return Vec::new();
                }
                let handle = Arg::Word(read_word(program, frame + AT_HANDLE).unwrap_or(0));
                let function = |k| self.osi(program, self.site.nvs_open + k);
                let args = vec![
                    handle,
                    Arg::Frame(AT_NAME),
                    Arg::Frame(AT_CONFIG),
                    Arg::Word(CONFIG),
                ];
                let data = vec![
                    (AT_NAME, KEYS[n as usize].to_vec()),
                    (AT_CONFIG, self.calls.config[n as usize].clone()),
                ];
                vec![
                    Op::Call(function(3), args, data),
                    Op::Call(function(2), vec![handle], Vec::new()),
                    Op::Call(function(1), vec![handle], Vec::new()),
                ]
            }
            Then::Bluetooth(step) => self.vhci_step(program, now, step, given, frame),
            Then::AwaitScan => {
                self.calls.scan = given;
                let recv = self.osi(program, queues.queue_recv);
                let delete = self.osi(program, queues.queue_delete);
                let args = vec![Arg::Word(given), Arg::Frame(0), Arg::Word(FOREVER)];
                vec![Op::Call(recv, args, Vec::new()), call(delete, &[given])]
            }
        }
    }
}

fn silent(name: &str) -> bool {
    SILENT.iter().any(|p| name.starts_with(p))
}

/// A call with words for arguments.
fn call(function: u32, args: &[u32]) -> Op {
    Op::Call(
        function,
        args.iter().copied().map(Arg::Word).collect(),
        Vec::new(),
    )
}
#[cfg(test)]
mod tests {
    //! The structures written and read here against what Espressif's headers say, as the
    //! boards' compilers lay them out: `tests/wifi_layouts.txt` is what the program `layouts`
    //! of `crates/simf-esp32c3`'s firmware prints of esp-radio's (`simf-netlist`'s
    //! `esp32c3_wifi` test compares it with the program), and `tests/idf_layouts_*.txt` what
    //! the sketch `simf-netlist/tests/esp32/layouts` prints of ESP-IDF v5.5.5's, in Arduino's
    //! core 3.3.12, for each chip.

    use super::*;
    use crate::wifi::{self, BSSID};

    const RUST_C3: &str = include_str!("../tests/wifi_layouts.txt");
    const IDF_ESP32: &str = include_str!("../tests/idf_layouts_esp32.txt");
    const IDF_C3: &str = include_str!("../tests/idf_layouts_esp32c3.txt");

    /// The number the header behind `file` has for `name`.
    fn in_file(file: &str, name: &str) -> Option<usize> {
        file.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(' '))
            .map(|v| v.parse::<i64>().unwrap() as u32 as usize)
    }

    /// The number every header has for `name`.
    fn header(name: &str) -> usize {
        let mut all: Vec<_> = [RUST_C3, IDF_ESP32, IDF_C3]
            .iter()
            .filter_map(|f| in_file(f, name))
            .collect();
        assert!(!all.is_empty(), "no {name}");
        all.dedup();
        assert_eq!(all.len(), 1, "the headers differ in {name}: {all:?}");
        all[0]
    }

    const PEER: [u8; 6] = [1, 2, 3, 4, 5, 6];

    fn found() -> Found {
        Found {
            ssid: b"name".to_vec(),
            authmode: 3,
            bssid: BSSID,
            channel: 11,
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
                Event::StationDisconnected {
                    ssid,
                    reason: 204,
                    bssid: BSSID,
                },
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
            let (id, data) = event(e);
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
            assert_eq!(event(&e), (number as u32, Vec::new()));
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

        let record = record(&found());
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
        let Interrupt::Routed { handler, on, .. } = os::WIFI.interrupt else {
            panic!("Wi-Fi's table routes");
        };
        for (ours, name) in [
            (0, "wifi_osi_funcs_t._version"),
            (4 * handler, "wifi_osi_funcs_t._set_isr"),
            (4 * on, "wifi_osi_funcs_t._ints_on"),
            (4 * os::WIFI.malloc, "wifi_osi_funcs_t._malloc"),
            (4 * os::WIFI.free, "wifi_osi_funcs_t._free"),
            (4 * os::EVENT_POST, "wifi_osi_funcs_t._event_post"),
            (4 * 2, "wifi_osi_funcs_t._set_intr"),
            (
                4 * os::WIFI.yield_from_isr,
                "wifi_osi_funcs_t._task_yield_from_isr",
            ),
            (4 * os::WIFI.queue_create, "wifi_osi_funcs_t._queue_create"),
            (4 * os::WIFI.queue_delete, "wifi_osi_funcs_t._queue_delete"),
            (4 * os::WIFI.queue_send, "wifi_osi_funcs_t._queue_send"),
            (
                4 * os::WIFI.queue_send_from_isr,
                "wifi_osi_funcs_t._queue_send_from_isr",
            ),
            (4 * os::WIFI.queue_recv, "wifi_osi_funcs_t._queue_recv"),
            (
                4 * os::WIFI.task_create,
                "wifi_osi_funcs_t._task_create_pinned_to_core",
            ),
            (4 * os::WIFI.task_delete, "wifi_osi_funcs_t._task_delete"),
            (READ_WRITE, "NVS_READWRITE"),
            (err::NOT_FOUND, "ESP_ERR_NOT_FOUND"),
            (err::now::NOT_INIT, "ESP_ERR_ESPNOW_NOT_INIT"),
            (err::now::ARG, "ESP_ERR_ESPNOW_ARG"),
            (err::now::NO_MEM, "ESP_ERR_ESPNOW_NO_MEM"),
            (err::now::FULL, "ESP_ERR_ESPNOW_FULL"),
            (err::now::NOT_FOUND, "ESP_ERR_ESPNOW_NOT_FOUND"),
            (err::now::EXIST, "ESP_ERR_ESPNOW_EXIST"),
            (err::now::IF, "ESP_ERR_ESPNOW_IF"),
            (err::now::CHAN, "ESP_ERR_ESPNOW_CHAN"),
            (PEERS as u32, "ESP_NOW_MAX_TOTAL_PEER_NUM"),
            (SECRET_PEERS as u32, "ESP_NOW_MAX_ENCRYPT_PEER_NUM"),
            (wifi::NOW_LONGEST as u32, "ESP_NOW_MAX_DATA_LEN_V2"),
            (0, "WIFI_STORAGE_FLASH"),
            (0, "WIFI_SEND_SUCCESS"),
            (1, "WIFI_SEND_FAIL"),
            (MAGIC, "ESP_WIFI_OS_ADAPTER_MAGIC"),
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
        for (ours, name) in wifi::NUMBERS {
            // (Two of them only the sketch prints, by their own names.)
            let short = name.trim_start_matches("wifi_err_reason_t_");
            let name = if in_file(IDF_C3, short).is_some() {
                short
            } else {
                name
            };
            assert_eq!(ours as usize, header(name), "{name}");
        }
        let protocols = ["11B", "11G", "11N"].map(|p| header(&format!("WIFI_PROTOCOL_{p}")));
        assert_eq!(usize::from(PROTOCOLS), protocols.iter().sum::<usize>());
    }

    /// What differs between the headers.
    #[test]
    fn each_programs_table_is_its_headers() {
        let version = |file| in_file(file, "ESP_WIFI_OS_ADAPTER_VERSION").unwrap() as u32;
        assert_eq!(version(RUST_C3), RUST);
        let most = |file| in_file(file, "ESP_WIFI_MAX_CONN_NUM").unwrap();
        assert_eq!(most(RUST_C3), RUST_DEVICES);
        assert_eq!([IDF_ESP32, IDF_C3].map(most), [DEVICES; 2]);
        for (file, site) in [(IDF_ESP32, crate::ESP32), (IDF_C3, crate::ESP32C3)] {
            let at =
                |name: &str| in_file(file, &format!("wifi_osi_funcs_t.{name}")).unwrap() as u32 / 4;
            assert_eq!(version(file), IDF);
            assert_eq!(at("_magic"), site.magic);
            for (k, name) in ["open", "close", "commit", "set_blob", "get_blob"]
                .iter()
                .enumerate()
            {
                assert_eq!(at(&format!("_nvs_{name}")), site.nvs_open + k as u32);
            }
        }
    }

    #[test]
    fn esp_nows_structures_are_laid_out_as_the_header_says() {
        let mut bytes = vec![0; header("esp_now_peer_info_t")];
        assert_eq!(bytes.len(), PEER_INFO as usize);
        let key: Vec<u8> = (1..=16).collect();
        for (field, value) in [
            ("peer_addr", &PEER[..]),
            ("lmk", &key),
            ("channel", &[7]),
            ("ifidx", &[1, 0, 0, 0]),
            ("encrypt", &[1]),
            ("priv", &[1, 2, 3, 4]),
        ] {
            let at = header(&format!("esp_now_peer_info_t.{field}"));
            bytes[at..at + value.len()].copy_from_slice(value);
        }
        let read = peer(&bytes).unwrap();
        let expected = Peer {
            mac: PEER,
            key: std::array::from_fn(|k| k as u8 + 1),
            channel: 7,
            side: Side::AccessPoint,
            encrypt: true,
            private: 0x0403_0201,
        };
        assert_eq!(read, expected);
        assert_eq!(peer_info(&read), bytes);

        let packet = Packet {
            from: PEER,
            to: [9; 6],
            bytes: b"hello".to_vec(),
        };
        let (bytes, pointers, data) = received(&packet);
        let at = |bytes: &[u8], pointers: &[(u32, u32)], field: &str, n: usize| {
            let from = header(field) as u32;
            let to = pointers.iter().find(|p| p.0 == from).unwrap().1 as usize;
            bytes[to..to + n].to_vec()
        };
        let info = |field: &str, n| {
            at(
                &bytes,
                &pointers,
                &format!("esp_now_recv_info_t.{field}"),
                n,
            )
        };
        assert_eq!(info("src_addr", 6), PEER);
        assert_eq!(info("des_addr", 6), [9; 6]);
        // Its signal strength is the first byte of both chips' wifi_pkt_rx_ctrl_t.
        assert_eq!(info("rx_ctrl", 1), [RSSI as u8]);
        for file in [IDF_ESP32, IDF_C3] {
            let ctrl = in_file(file, "wifi_pkt_rx_ctrl_t").unwrap();
            assert!(ctrl <= 48, "{ctrl}");
        }
        assert_eq!(&bytes[data as usize..], b"hello");

        let (bytes, pointers) = packet_sent(&packet, Side::AccessPoint, false);
        let info = |field: &str, n| at(&bytes, &pointers, &format!("wifi_tx_info_t.{field}"), n);
        assert_eq!(info("des_addr", 6), [9; 6]);
        assert_eq!(info("src_addr", 6), PEER);
        assert_eq!(info("data", 5), b"hello");
        for (field, value) in [("ifidx", 1), ("data_len", 5), ("tx_status", 1)] {
            let at = header(&format!("wifi_tx_info_t.{field}"));
            assert_eq!(bytes[at], value, "{field}");
        }
        assert_eq!(header("wifi_tx_info_t"), 28);
    }

    #[test]
    fn the_list_of_devices_and_the_country_are_laid_out_as_the_header_says() {
        assert_eq!(header("wifi_sta_info_t"), DEVICE);
        assert_eq!(header("wifi_sta_info_t.mac"), 0);
        assert_eq!(header("wifi_sta_info_t.rssi"), 6);
        assert_eq!(header("wifi_sta_list_t.sta"), 0);
        assert_eq!(header("wifi_sta_list_t.num"), LIST * DEVICE);
        assert_eq!(header("wifi_country_t"), COUNTRY.len());
        for (field, value) in [("schan", 1), ("nchan", 11), ("max_tx_power", 20)] {
            assert_eq!(COUNTRY[header(&format!("wifi_country_t.{field}"))], value);
        }
    }
}
