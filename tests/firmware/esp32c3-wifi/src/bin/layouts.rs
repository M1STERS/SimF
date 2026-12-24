//! Prints the numbers and layouts of Espressif's Wi-Fi header, as the compiler lays them
//! out for the chip: what SimF's model of the driver writes by hand is compared with them.

#![no_std]
#![no_main]

use core::mem::{offset_of, size_of};

use esp_backtrace as _;
use esp_hal::main;
use esp_println::println;
use esp_wifi_sys_esp32c3::include::*;

esp_bootloader_esp_idf::esp_app_desc!();

macro_rules! offsets {
    ($t:ident: $($field:ident)*) => {
        println!("{} {}", stringify!($t), size_of::<$t>());
        $(println!("{}.{} {}", stringify!($t), stringify!($field), offset_of!($t, $field));)*
    };
}

macro_rules! numbers {
    ($($name:ident)*) => {
        $(println!("{} {}", stringify!($name), $name as i64);)*
    };
}

#[main]
fn main() -> ! {
    let _peripherals = esp_hal::init(esp_hal::Config::default());
    offsets!(wifi_osi_funcs_t: _version _set_isr _ints_on _malloc _free _event_post _magic);
    offsets!(wifi_init_config_t: osi_funcs);
    offsets!(wifi_config_t:);
    offsets!(wifi_sta_config_t: ssid password threshold);
    offsets!(wifi_scan_threshold_t: authmode);
    offsets!(wifi_ap_config_t: ssid password ssid_len channel authmode max_connection);
    offsets!(wifi_scan_config_t: ssid);
    offsets!(wifi_ap_record_t: bssid ssid primary rssi authmode pairwise_cipher group_cipher);
    offsets!(wifi_bandwidths_t: ghz_2g ghz_5g);
    offsets!(wifi_event_sta_scan_done_t: status number scan_id);
    offsets!(wifi_event_sta_connected_t: ssid ssid_len bssid channel authmode aid);
    offsets!(wifi_event_sta_disconnected_t: ssid ssid_len bssid reason rssi);
    offsets!(wifi_event_ap_staconnected_t: mac aid is_mesh_child);
    offsets!(wifi_event_ap_stadisconnected_t: mac aid is_mesh_child reason);
    offsets!(wifi_event_ap_wrong_password_t: mac);
    numbers!(
        ESP_WIFI_OS_ADAPTER_VERSION ESP_WIFI_OS_ADAPTER_MAGIC
        ESP_OK ESP_FAIL ESP_ERR_NO_MEM ESP_ERR_INVALID_ARG
        ESP_ERR_WIFI_NOT_INIT ESP_ERR_WIFI_NOT_STARTED ESP_ERR_WIFI_NOT_STOPPED ESP_ERR_WIFI_IF
        ESP_ERR_WIFI_MODE ESP_ERR_WIFI_STATE ESP_ERR_WIFI_CONN ESP_ERR_WIFI_SSID
        ESP_ERR_WIFI_PASSWORD ESP_ERR_WIFI_NOT_CONNECT ESP_ERR_WIFI_NOT_ASSOC
        wifi_event_t_WIFI_EVENT_SCAN_DONE
        wifi_event_t_WIFI_EVENT_STA_START
        wifi_event_t_WIFI_EVENT_STA_STOP
        wifi_event_t_WIFI_EVENT_STA_CONNECTED
        wifi_event_t_WIFI_EVENT_STA_DISCONNECTED
        wifi_event_t_WIFI_EVENT_AP_START
        wifi_event_t_WIFI_EVENT_AP_STOP
        wifi_event_t_WIFI_EVENT_AP_STACONNECTED
        wifi_event_t_WIFI_EVENT_AP_STADISCONNECTED
        wifi_event_t_WIFI_EVENT_AP_WRONG_PASSWORD
        wifi_err_reason_t_WIFI_REASON_ASSOC_LEAVE
        wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND
        wifi_err_reason_t_WIFI_REASON_HANDSHAKE_TIMEOUT
        wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND_W_COMPATIBLE_SECURITY
        wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND_IN_AUTHMODE_THRESHOLD
        wifi_auth_mode_t_WIFI_AUTH_OPEN wifi_auth_mode_t_WIFI_AUTH_WEP
        wifi_auth_mode_t_WIFI_AUTH_WPA2_PSK wifi_auth_mode_t_WIFI_AUTH_WPA2_WPA3_PSK
        wifi_mode_t_WIFI_MODE_STA wifi_mode_t_WIFI_MODE_AP wifi_mode_t_WIFI_MODE_APSTA
        wifi_interface_t_WIFI_IF_STA wifi_interface_t_WIFI_IF_AP
        wifi_cipher_type_t_WIFI_CIPHER_TYPE_NONE wifi_cipher_type_t_WIFI_CIPHER_TYPE_CCMP
        wifi_bandwidth_t_WIFI_BW20
        ESP_WIFI_MAX_CONN_NUM
        CONFIG_ESP_WIFI_DYNAMIC_TX_BUFFER_NUM CONFIG_ESP_WIFI_DYNAMIC_RX_BUFFER_NUM
    );
    println!("done");
    loop {
        core::hint::spin_loop();
    }
}
