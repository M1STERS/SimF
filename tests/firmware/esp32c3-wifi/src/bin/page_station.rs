//! A station that joins "simf-net", gets an address by DHCP, tries to leave the network (a
//! name, an address outside, and port 45678 of its router), and then serves two answers on
//! port 8080: `/` is "a page of the station", and `/big` a million bytes, byte n being
//! n + n / 256 modulo 256.

#![no_std]
#![no_main]

use core::net::Ipv4Addr;

use embassy_executor::Spawner;
use embassy_net::dns::DnsQueryType;
use embassy_net::tcp::TcpSocket;
use embassy_net::{Runner, Stack, StackResources};
use embassy_time::Duration;
use esp_backtrace as _;
use esp_hal::{clock::CpuClock, ram, timer::timg::TimerGroup};
use esp_println::println;
use esp_radio::wifi::sta::StationConfig;
use esp_radio::wifi::{Config, ControllerConfig, Interface, WifiController};
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

#[embassy_executor::task]
async fn network(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

async fn reaches(stack: Stack<'static>, to: Ipv4Addr, port: u16) -> bool {
    let (mut rx, mut tx) = ([0; 64], [0; 64]);
    let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
    socket.set_timeout(Some(Duration::from_millis(200)));
    socket.connect((to, port)).await.is_ok()
}

async fn serve(stack: Stack<'static>) -> ! {
    let (mut rx, mut tx) = ([0; 1024], [0; 8192]);
    'next: loop {
        let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
        socket.set_timeout(Some(Duration::from_secs(10)));
        if socket.accept(8080).await.is_err() {
            continue;
        }
        let mut head = [0; 512];
        let mut len = 0;
        while !head[..len].ends_with(b"\r\n\r\n") {
            match socket.read(&mut head[len..]).await {
                Ok(n) if n > 0 => len += n,
                _ => break,
            }
        }
        if head.starts_with(b"GET /big ") {
            let mut n = 0u32;
            while n < 1_000_000 {
                let mut part = [0; 1000];
                for b in &mut part {
                    *b = (n + n / 256) as u8;
                    n += 1;
                }
                let mut rest = &part[..];
                while !rest.is_empty() {
                    match socket.write(rest).await {
                        Ok(sent) => rest = &rest[sent..],
                        Err(_) => continue 'next,
                    }
                }
            }
        } else {
            let _ = socket.write(b"a page of the station").await;
        }
        socket.close();
        let _ = socket.flush().await;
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

    let config = StationConfig::default().with_ssid("simf-net".try_into().unwrap());
    let config = ControllerConfig::default().with_initial_config(Config::Station(config));
    let mut controller = WifiController::new(peripherals.WIFI, config).unwrap();
    static RESOURCES: StaticCell<StackResources<5>> = StaticCell::new();
    let resources = RESOURCES.init(StackResources::new());
    let config = embassy_net::Config::dhcpv4(Default::default());
    let (stack, runner) = embassy_net::new(Interface::station(), config, resources, 1);
    spawner.spawn(network(runner).unwrap());
    controller.connect_async().await.unwrap();
    stack.wait_config_up().await;
    let config = stack.config_v4().unwrap();
    let router = config.gateway.unwrap();
    println!("address {} router {router}", config.address);

    let found = stack.dns_query("example.com", DnsQueryType::A).await;
    println!("example.com {}", found.is_ok_and(|a| !a.is_empty()));
    let outside = Ipv4Addr::new(93, 184, 216, 34);
    println!("outside {}", reaches(stack, outside, 80).await);
    println!("router {}", reaches(stack, router, 45678).await);
    serve(stack).await
}
