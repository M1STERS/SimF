//! A web page on an ESP32-C3 DevKit: the chip makes the open network "SimF-C3", lends
//! addresses to who joins it, and serves a page at http://192.168.4.1 with a button for
//! the LED on GPIO4 and the reading of the knob on GPIO3.
//!
//! The page's links are relative, so that it also works through SimF's address for it.

#![no_std]
#![no_main]

mod dhcp;

use core::cell::{Cell, RefCell};
use core::fmt::Write;
use core::net::Ipv4Addr;

use embassy_executor::Spawner;
use embassy_net::tcp::TcpSocket;
use embassy_net::{Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4};
use embassy_time::Duration;
use esp_backtrace as _;
use esp_hal::Blocking;
use esp_hal::analog::adc::{Adc, AdcConfig, AdcPin, Attenuation};
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::peripherals::{ADC1, GPIO3};
use esp_hal::ram;
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;
use esp_radio::wifi::ap::AccessPointConfig;
use esp_radio::wifi::{Config, ControllerConfig, Interface, WifiController};
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

/// The page, at `/`.
const PAGE: &str = include_str!("index.html");
/// The chip's address on its network.
const HERE: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);
/// Requests answered at once: a browser opens more than one connection.
const SERVERS: usize = 3;

/// What the page works.
struct Board {
    led: RefCell<Output<'static>>,
    presses: Cell<u32>,
    adc: RefCell<Adc<'static, ADC1<'static>, Blocking>>,
    knob: RefCell<AdcPin<GPIO3<'static>, ADC1<'static>>>,
}

impl Board {
    /// The knob's reading, 0 to 4095.
    fn knob(&self) -> u16 {
        let (mut adc, mut knob) = (self.adc.borrow_mut(), self.knob.borrow_mut());
        loop {
            if let Ok(code) = adc.read_oneshot(&mut knob) {
                return code;
            }
        }
    }

    /// The board as the page reads it (JSON).
    fn state(&self, text: &mut Text) {
        let (led, presses) = (self.led.borrow().is_set_high(), self.presses.get());
        let knob = self.knob();
        let _ = write!(
            text,
            "{{\"led\":{led},\"presses\":{presses},\"knob\":{knob}}}"
        );
    }
}

/// A short text, written with `write!`.
struct Text {
    bytes: [u8; 160],
    len: usize,
}

impl Text {
    fn new() -> Text {
        let bytes = [0; 160];
        Text { bytes, len: 0 }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl Write for Text {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let room = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        room.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[embassy_executor::task]
async fn network(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

/// Answers requests, one after another.
#[embassy_executor::task(pool_size = SERVERS)]
async fn serve(stack: Stack<'static>, board: &'static Board) {
    let (mut rx, mut tx) = ([0; 1536], [0; 2048]);
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
        socket.set_timeout(Some(Duration::from_secs(10)));
        if socket.accept(80).await.is_err() {
            continue;
        }
        if answer(&mut socket, board).await.is_ok() {
            socket.close();
            let _ = socket.flush().await;
        }
        socket.abort();
        let _ = socket.flush().await;
    }
}

/// Reads a request's head and answers it.
async fn answer(socket: &mut TcpSocket<'_>, board: &Board) -> Result<(), embassy_net::tcp::Error> {
    let mut head = [0; 1024];
    let mut len = 0;
    while !head[..len].windows(4).any(|w| w == b"\r\n\r\n") {
        match socket.read(&mut head[len..]).await? {
            // The end, or no more room.
            0 => return Ok(()),
            n => len += n,
        }
    }
    let mut state = Text::new();
    let (status, kind, body) = if head.starts_with(b"GET / ") {
        ("200 OK", "text/html; charset=utf-8", PAGE.as_bytes())
    } else if head.starts_with(b"GET /state ") {
        board.state(&mut state);
        ("200 OK", "application/json", state.as_bytes())
    } else if head.starts_with(b"POST /led ") {
        board.led.borrow_mut().toggle();
        board.presses.set(board.presses.get() + 1);
        board.state(&mut state);
        ("200 OK", "application/json", state.as_bytes())
    } else {
        ("404 Not Found", "text/plain", &b"nothing here"[..])
    };
    let mut head = Text::new();
    let _ = write!(
        head,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    for part in [head.as_bytes(), body] {
        let mut rest = part;
        while !rest.is_empty() {
            let n = socket.write(rest).await?;
            rest = &rest[n..];
        }
    }
    Ok(())
}

#[esp_hal::main]
async fn main(spawner: Spawner) {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    // The memory Wi-Fi takes its buffers from.
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 36 * 1024);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    let led = Output::new(peripherals.GPIO4, Level::Low, OutputConfig::default());
    let mut config = AdcConfig::new();
    let knob = config.enable_pin(peripherals.GPIO3, Attenuation::_11dB);
    static BOARD: StaticCell<Board> = StaticCell::new();
    let board = BOARD.init(Board {
        led: RefCell::new(led),
        presses: Cell::new(0),
        adc: RefCell::new(Adc::new(peripherals.ADC1, config)),
        knob: RefCell::new(knob),
    });

    let config = AccessPointConfig::default().with_ssid("SimF-C3".try_into().unwrap());
    let config = ControllerConfig::default().with_initial_config(Config::AccessPoint(config));
    let _controller = WifiController::new(peripherals.WIFI, config).unwrap();

    let config = embassy_net::Config::ipv4_static(StaticConfigV4 {
        address: Ipv4Cidr::new(HERE, 24),
        gateway: None,
        dns_servers: Default::default(),
    });
    static RESOURCES: StaticCell<StackResources<{ SERVERS + 2 }>> = StaticCell::new();
    let resources = RESOURCES.init(StackResources::new());
    let (stack, runner) = embassy_net::new(Interface::access_point(), config, resources, 1);
    spawner.spawn(network(runner).unwrap());
    spawner.spawn(dhcp::serve(stack, HERE).unwrap());
    for _ in 0..SERVERS {
        spawner.spawn(serve(stack, board).unwrap());
    }
    println!("The page is at http://{HERE} on the network SimF-C3");
    // The network stays up as long as the controller is here.
    core::future::pending::<()>().await;
}
