//! A station: it scans, joins "simf-net" with a password, sends a UDP broadcast, leaves,
//! and prints what the driver tells it.

#![no_std]
#![no_main]

use core::net::Ipv4Addr;

use embassy_executor::Spawner;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{Ipv4Cidr, Runner, StackResources, StaticConfigV4};
use embassy_time::{Duration, Timer};
use esp_backtrace as _;
use esp_hal::{clock::CpuClock, ram, timer::timg::TimerGroup};
use esp_println::println;
use esp_radio::wifi::scan::ScanConfig;
use esp_radio::wifi::sta::StationConfig;
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config, ControllerConfig, Interface, WifiController,
};
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

#[embassy_executor::task]
async fn network(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

#[esp_hal::main]
async fn main(spawner: Spawner) -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 36 * 1024);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    let config = StationConfig::default()
        .with_ssid("simf-net".try_into().unwrap())
        .with_authentication(AuthenticationMethodConfig::Wpa2Personal(
            "open sesame".try_into().unwrap(),
        ));
    let device = Interface::station();
    let mut controller = WifiController::new(
        peripherals.WIFI,
        ControllerConfig::default().with_initial_config(Config::Station(config)),
    )
    .unwrap();
    println!("started");

    let config = embassy_net::Config::ipv4_static(StaticConfigV4 {
        address: Ipv4Cidr::new(Ipv4Addr::new(192, 168, 4, 2), 24),
        gateway: None,
        dns_servers: Default::default(),
    });
    static RESOURCES: StaticCell<StackResources<2>> = StaticCell::new();
    let resources = RESOURCES.init(StackResources::new());
    let (stack, runner) = embassy_net::new(device, config, resources, 1);
    spawner.spawn(network(runner).unwrap());

    for ap in controller.scan_async(&ScanConfig::default()).await.unwrap() {
        println!(
            "found {} {:?} {}",
            ap.ssid.as_str(),
            ap.auth_method,
            ap.signal_strength
        );
    }
    match controller.connect_async().await {
        Ok(on) => {
            println!("on {} channel {}", on.ssid.as_str(), on.channel);
            println!("rssi {:?}", controller.rssi());
            let (mut rx, mut tx) = ([0; 64], [0; 64]);
            let (mut rx_meta, mut tx_meta) =
                ([PacketMetadata::EMPTY; 1], [PacketMetadata::EMPTY; 1]);
            let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
            socket.bind(5000).unwrap();
            stack.wait_config_up().await;
            let to = (Ipv4Addr::new(192, 168, 4, 255), 5001);
            socket.send_to(b"hello", to).await.unwrap();
            Timer::after(Duration::from_millis(5)).await;
            let off = controller.disconnect_async().await.unwrap();
            println!("off {} {:?}", off.ssid.as_str(), off.reason);
        }
        Err(e) => println!("refused {e:?}"),
    }
    println!("done");
    loop {
        Timer::after(Duration::from_secs(1)).await;
    }
}
