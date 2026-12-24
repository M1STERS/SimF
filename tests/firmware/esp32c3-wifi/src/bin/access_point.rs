//! An access point with a password, at 192.168.4.1: it answers ARP and sends back what
//! comes to UDP port 7, and prints the devices that join and leave.

#![no_std]
#![no_main]

use core::net::Ipv4Addr;

use embassy_executor::Spawner;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{Ipv4Cidr, Runner, StackResources, StaticConfigV4};
use esp_backtrace as _;
use esp_hal::{clock::CpuClock, ram, timer::timg::TimerGroup};
use esp_println::println;
use esp_radio::wifi::ap::{AccessPointConfig, EventInfo};
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config, ControllerConfig, Interface, WifiController,
};
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

#[embassy_executor::task]
async fn network(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

#[embassy_executor::task]
async fn devices(controller: WifiController<'static>) {
    loop {
        match controller
            .wait_for_access_point_connected_event_async()
            .await
        {
            Ok(EventInfo::Connected(d)) => println!("joined {:02x?} {}", d.mac, d.aid),
            Ok(EventInfo::Disconnected(d)) => println!("left {:02x?} {}", d.mac, d.aid),
            _ => println!("something else"),
        }
    }
}

#[esp_hal::main]
async fn main(spawner: Spawner) -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 36 * 1024);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    let config = AccessPointConfig::default()
        .with_ssid("simf-ap".try_into().unwrap())
        .with_authentication(AuthenticationMethodConfig::Wpa2Personal(
            "open sesame".try_into().unwrap(),
        ));
    let device = Interface::access_point();
    println!("mac {:02x?}", device.mac_address());
    let controller = WifiController::new(
        peripherals.WIFI,
        ControllerConfig::default().with_initial_config(Config::AccessPoint(config)),
    )
    .unwrap();
    println!("started");

    let address = Ipv4Addr::new(192, 168, 4, 1);
    let config = embassy_net::Config::ipv4_static(StaticConfigV4 {
        address: Ipv4Cidr::new(address, 24),
        gateway: None,
        dns_servers: Default::default(),
    });
    static RESOURCES: StaticCell<StackResources<2>> = StaticCell::new();
    let resources = RESOURCES.init(StackResources::new());
    let (stack, runner) = embassy_net::new(device, config, resources, 1);
    spawner.spawn(network(runner).unwrap());
    spawner.spawn(devices(controller).unwrap());

    let (mut rx, mut tx) = ([0; 1600], [0; 1600]);
    let (mut rx_meta, mut tx_meta) = ([PacketMetadata::EMPTY; 4], [PacketMetadata::EMPTY; 4]);
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
    socket.bind(7).unwrap();
    let mut buffer = [0; 1500];
    loop {
        let (n, from) = socket.recv_from(&mut buffer).await.unwrap();
        println!("echo {n}");
        socket.send_to(&buffer[..n], from).await.unwrap();
    }
}
