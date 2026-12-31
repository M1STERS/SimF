//! Bluetooth: Espressif's host stacks, compiled into the sketches (Bluedroid on the ESP32,
//! NimBLE on the ESP32-C3), against SimF's controllers and its phone. They are what judges
//! the phone's side of the protocols here, and it theirs.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use simf_core::{BluetoothAddress, BluetoothKind};
use simf_mcu::cargo::{self, BuildError, Builder};
use simf_radio::phone::{Action, Characteristic, Connected, Question, Uuid};

use super::*;

const SERVICE: &str = "4fafc201-1fb5-459e-8fcc-c5c9c331914b";
const VALUE: &str = "beb5483e-36e1-4688-b7f5-ea07361b26a8";

impl Bench {
    fn act(&mut self, action: Action) -> Result<(), String> {
        let now = self.now() as f64 / (1000 * MS) as f64;
        self.phone.act(now, action)
    }

    /// Goes on for `ms` milliseconds.
    fn wait(&mut self, ms: u64) {
        (0..ms).for_each(|_| self.step());
    }

    /// The phone looks for the device called `name` and connects to it.
    fn meet(&mut self, name: &str) -> BluetoothAddress {
        self.act(Action::Look(true)).unwrap();
        let mut address = None;
        self.until(name, 6000, |b| {
            let mut found = b.phone.view().found.iter();
            let found = found.find(|f| f.name.as_deref() == Some(name));
            address = found.map(|f| f.address);
            address.is_some()
        });
        let address = address.unwrap();
        self.act(Action::Connect(address)).unwrap();
        self.until("connected", 3000, |b| b.phone.view().connected.is_some());
        address
    }

    /// Until the phone knows all the device's services.
    fn explored(&mut self) -> Connected {
        self.until("explored", 5000, |b| {
            b.phone
                .view()
                .connected
                .as_ref()
                .is_some_and(|c| !c.looking)
        });
        self.phone.view().connected.clone().unwrap()
    }

    fn characteristic(&self, uuid: &str) -> Characteristic {
        let connected = self.phone.view().connected.as_ref().unwrap();
        let mut all = connected.services.iter().flat_map(|s| &s.characteristics);
        all.find(|c| c.uuid.to_string() == uuid).unwrap().clone()
    }

    fn read(&mut self, uuid: &str) -> Vec<u8> {
        let handle = self.characteristic(uuid).handle;
        self.act(Action::Read(handle)).unwrap();
        self.wait(150);
        self.characteristic(uuid).value.unwrap_or_default()
    }
}

/// What an ESP32's controller answered to each command on a bench, SimF's answers, through
/// Espressif's own way to it (`esp_vhci_host_send_packet`).
#[test]
fn the_controller_answers_as_a_boards() {
    let sketch = include_str!("../esp32/hci/hci.ino");
    let board = include_str!("../../../simf-radio/tests/hci_esp32.txt").replace('\r', "");
    let Some(mut b) = Bench::new("esp32", &[("hci", sketch)]) else {
        return;
    };
    b.printed(0, "\nend\r\n", 5000);
    let printed: Vec<String> = b.boards[0]
        .printed
        .lines()
        .skip_while(|l| !l.starts_with("start"))
        .filter(|l| !l.starts_with("1009") && !l.starts_with("2018"))
        // (The time each took, between brackets.)
        .map(|l| match (l.split_once('['), l.split_once(']')) {
            (Some((op, _)), Some((_, answer))) => format!("{op}{answer}"),
            _ => l.to_string(),
        })
        .collect();
    assert_eq!(printed, board.lines().collect::<Vec<_>>());
}

const SERVER: &str = r#"
#include <BLEDevice.h>
#include <BLEServer.h>
#include <BLE2902.h>
BLECharacteristic *value;
struct Connections : BLEServerCallbacks {
  void onConnect(BLEServer *) override { Serial.println("in"); }
  void onDisconnect(BLEServer *s) override { Serial.println("out"); s->startAdvertising(); }
};
struct Value : BLECharacteristicCallbacks {
  void onWrite(BLECharacteristic *c) override {
    String v = c->getValue();
    Serial.printf("wrote %u %s\n", v.length(), v.substring(0, 12).c_str());
  }
};
void setup() {
  Serial.begin(115200);
  BLEDevice::init("lamp");
  BLEServer *server = BLEDevice::createServer();
  server->setCallbacks(new Connections());
  BLEService *service = server->createService("4fafc201-1fb5-459e-8fcc-c5c9c331914b");
  value = service->createCharacteristic("beb5483e-36e1-4688-b7f5-ea07361b26a8",
    BLECharacteristic::PROPERTY_READ | BLECharacteristic::PROPERTY_WRITE | BLECharacteristic::PROPERTY_NOTIFY);
  value->setCallbacks(new Value());
  value->addDescriptor(new BLE2902());
  value->setValue("off");
  service->start();
  BLEAdvertising *a = BLEDevice::getAdvertising();
  a->addServiceUUID("4fafc201-1fb5-459e-8fcc-c5c9c331914b");
  a->setScanResponse(true);
  BLEDevice::startAdvertising();
  Serial.println("ready " + BLEDevice::getAddress().toString());
}
int n = 0;
void loop() {
  delay(200);
  String t = "n" + String(++n);
  if (n % 5 == 0) { value->setValue(t); value->notify(); }
}
"#;

/// The core's own server library: the phone finds it by the name and the service it
/// advertises, reads, writes (also more than one packet of 23 bytes holds), and is told of
/// new values once it asks for them.
#[test]
fn the_phone_uses_a_sketchs_service() {
    for (chip, _) in CHIPS {
        let Some(mut b) = Bench::new(chip, &[("ble_server", SERVER)]) else {
            return;
        };
        // The Bluetooth address is the chip's plus 2 (ESP-IDF's guide, "MAC Address").
        b.printed(0, "ready 02:00:00:00:10:02", 3000);
        assert!(b.phone.awake());
        let address = b.meet("lamp");
        assert_eq!(address.kind, BluetoothKind::Public);
        let found = b.phone.view().found[0].clone();
        assert!(found.connectable);
        assert_eq!(found.services[0].to_string(), SERVICE);
        b.printed(0, "in\r\n", 200);

        let connected = b.explored();
        let mut services = connected.services.iter();
        assert!(services.any(|s| s.uuid == Uuid::short(0x1800)), "{chip}");
        assert_eq!(connected.services.last().unwrap().uuid.to_string(), SERVICE);
        let value = b.characteristic(VALUE);
        // Read, write and notify (Vol 3 Part G, Table 3.5).
        assert_eq!(value.properties, 0x02 | 0x08 | 0x10);
        // Generic Access's name (0x2A00) is the one the sketch gave.
        assert_eq!(b.read("2A00"), b"lamp");

        b.act(Action::Write(value.handle, b"on".to_vec())).unwrap();
        b.printed(0, "wrote 2 on\n", 500);
        b.act(Action::Write(value.handle, vec![b'x'; 300])).unwrap();
        b.printed(0, "wrote 300 xxxxxxxxxxxx\n", 1000);

        assert_eq!(b.characteristic(VALUE).told, 0);
        b.act(Action::Follow(value.handle, true)).unwrap();
        b.wait(3500);
        let told = b.characteristic(VALUE);
        assert!(told.subscribed && (3..=4).contains(&told.told), "{told:?}");
        assert!(told.value.unwrap().starts_with(b"n"));
        b.act(Action::Follow(value.handle, false)).unwrap();
        b.wait(200);
        let before = b.characteristic(VALUE).told;
        b.wait(2000);
        assert_eq!(b.characteristic(VALUE).told, before);

        b.act(Action::Disconnect).unwrap();
        b.printed(0, "out\r\n", 500);
        assert!(b.phone.view().connected.is_none());
        // It advertises again: once more.
        b.meet("lamp");
        assert_eq!(b.warnings(), Vec::<String>::new(), "{chip}");
    }
}

const SECRET: &str = r#"
#include <BLEDevice.h>
#include <BLEServer.h>
#include <BLESecurity.h>
#include <nvs_flash.h>
struct Security : BLESecurityCallbacks {
#if defined(CONFIG_BLUEDROID_ENABLED)
  void onAuthenticationComplete(esp_ble_auth_cmpl_t d) override { Serial.printf("paired %d\n", d.success); }
#else
  void onAuthenticationComplete(ble_gap_conn_desc *d) override { Serial.printf("paired %d\n", d->sec_state.encrypted); }
#endif
};
struct Connections : BLEServerCallbacks {
  void onDisconnect(BLEServer *s) override { s->startAdvertising(); }
};
void setup() {
  Serial.begin(115200);
  nvs_flash_erase();
  nvs_flash_init();
  BLEDevice::init("safe");
  BLESecurity *security = new BLESecurity();
  security->setPassKey(true, 246813);
  security->setCapability(ESP_IO_CAP_OUT);
  security->setAuthenticationMode(true, true, true);
  BLEDevice::setSecurityCallbacks(new Security());
  BLEServer *server = BLEDevice::createServer();
  server->setCallbacks(new Connections());
  BLEService *service = server->createService("4fafc201-1fb5-459e-8fcc-c5c9c331914b");
  BLECharacteristic *value = service->createCharacteristic("beb5483e-36e1-4688-b7f5-ea07361b26a8",
    BLECharacteristic::PROPERTY_READ | BLECharacteristic::PROPERTY_READ_AUTHEN);
  value->setAccessPermissions(ESP_GATT_PERM_READ_ENC_MITM);
  value->setValue("gold");
  service->start();
  BLEDevice::getAdvertising()->setScanResponse(true);
  BLEDevice::startAdvertising();
  Serial.println("ready");
}
void loop() { delay(100); }
"#;

/// A value only a paired phone may read, by the six digits the sketch sets: refused with
/// others, read with these, and later without asking, by the keys both kept.
#[test]
fn a_secret_needs_the_sketchs_number() {
    for (chip, _) in CHIPS {
        let Some(mut b) = Bench::new(chip, &[("ble_secret", SECRET)]) else {
            return;
        };
        b.printed(0, "ready", 3000);
        let typed = |b: &mut Bench, number| {
            b.explored();
            let handle = b.characteristic(VALUE).handle;
            b.act(Action::Read(handle)).unwrap();
            b.until("asked", 2000, |b| b.phone.view().question.is_some());
            assert_eq!(b.phone.view().question, Some(Question::Type));
            b.act(Action::Number(Some(number))).unwrap();
            b.wait(800);
        };
        b.meet("safe");
        typed(&mut b, 111_111);
        // (Bluedroid may drop the connection after a failure, NimBLE does not.)
        assert_ne!(
            b.phone.view().connected.as_ref().map(|c| c.encrypted),
            Some(true)
        );
        let said = b.phone.take_notices().join("\n");
        assert!(said.contains("pairing failed"), "{chip}: {said}");
        b.act(Action::Disconnect).unwrap();
        b.wait(500);

        b.meet("safe");
        typed(&mut b, 246_813);
        assert!(
            b.phone.view().connected.as_ref().unwrap().encrypted,
            "{chip}"
        );
        assert_eq!(b.characteristic(VALUE).value.unwrap(), b"gold");
        b.printed(0, "paired 1", 1000);
        b.act(Action::Disconnect).unwrap();
        b.wait(500);

        b.meet("safe");
        b.explored();
        assert_eq!(b.read(VALUE), b"gold", "{chip}");
        assert_eq!(b.phone.view().question, None);
        assert!(
            b.phone.view().connected.as_ref().unwrap().encrypted,
            "{chip}"
        );
    }
}

/// A sketch that looks around finds the devices beside the phone, connects to the
/// heart-rate sensor and follows its rate (Heart Rate Service 1.0, 3.1: flags, then the
/// rate).
#[test]
fn a_sketch_finds_the_beacon_and_follows_the_sensor() {
    let sketch = r#"
#include <BLEDevice.h>
void setup() {
  Serial.begin(115200);
  BLEDevice::init("");
  BLEScan *scan = BLEDevice::getScan();
  scan->setActiveScan(true);
  BLEScanResults *found = scan->start(2);
  BLEAdvertisedDevice *sensor = nullptr;
  for (int i = 0; i < found->getCount(); i++) {
    BLEAdvertisedDevice d = found->getDevice(i);
    Serial.println("found " + d.getName() + (d.isConnectable() ? " open" : " closed"));
    if (d.haveServiceUUID() && d.isAdvertisingService(BLEUUID((uint16_t)0x180D))) sensor = new BLEAdvertisedDevice(d);
  }
  if (!sensor) return;
  BLEClient *c = BLEDevice::createClient();
  Serial.printf("connected %d\n", c->connect(sensor));
  BLERemoteService *s = c->getService(BLEUUID((uint16_t)0x180D));
  Serial.printf("place %d\n", s->getCharacteristic(BLEUUID((uint16_t)0x2A38))->readUInt8());
  s->getCharacteristic(BLEUUID((uint16_t)0x2A37))->registerForNotify(
    [](BLERemoteCharacteristic *, uint8_t *d, size_t n, bool) { Serial.printf("rate %u %u %u\n", n, d[0], d[1]); });
}
void loop() { delay(100); }
"#;
    for (chip, _) in CHIPS {
        let Some(mut b) = Bench::new(chip, &[("ble_client", sketch)]) else {
            return;
        };
        b.printed(0, "rate 2 0 72\n", 8000);
        let printed = b.boards[0].printed.replace('\r', "");
        for line in [
            "found SimF beacon closed",
            "found SimF heart rate open",
            "connected 1",
            "place 1",
        ] {
            assert!(
                printed.contains(&format!("{line}\n")),
                "{chip}: {line}: {printed}"
            );
        }
        assert!(b.phone.view().sensor_connected);
        b.act(Action::HeartRate(95)).unwrap();
        b.printed(0, "rate 2 0 95\n", 1500);
    }
}

/// Two boards: one reads, writes and follows the other's value.
#[test]
fn a_board_uses_another_boards_service() {
    let client = r#"
#include <BLEDevice.h>
void setup() {
  Serial.begin(115200);
  BLEDevice::init("remote");
  BLEScan *scan = BLEDevice::getScan();
  scan->setActiveScan(true);
  BLEScanResults *found = scan->start(2);
  BLEAdvertisedDevice *lamp = nullptr;
  for (int i = 0; i < found->getCount(); i++)
    if (found->getDevice(i).getName() == "lamp") lamp = new BLEAdvertisedDevice(found->getDevice(i));
  if (!lamp) { Serial.println("no lamp"); return; }
  BLEClient *c = BLEDevice::createClient();
  Serial.printf("connected %d to %s\n", c->connect(lamp), lamp->getAddress().toString().c_str());
  BLERemoteCharacteristic *v = c->getService("4fafc201-1fb5-459e-8fcc-c5c9c331914b")->getCharacteristic("beb5483e-36e1-4688-b7f5-ea07361b26a8");
  v->writeValue("by remote", true);
  v->registerForNotify([](BLERemoteCharacteristic *, uint8_t *d, size_t n, bool) { Serial.printf("told %.*s\n", (int)n, (char *)d); });
}
void loop() { delay(100); }
"#;
    for (chip, _) in CHIPS {
        let boards = [("ble_server", SERVER), ("ble_remote", client)];
        let Some(mut b) = Bench::new(chip, &boards) else {
            return;
        };
        b.printed(1, "told n", 9000);
        let printed = &b.boards[1].printed;
        assert!(
            printed.contains("connected 1 to 02:00:00:00:10:02\n"),
            "{chip}: {printed}"
        );
        b.printed(0, "wrote 9 by remote\n", 100);
    }
}

/// A Rust program on the ESP32-C3, whose Bluetooth host is `trouble-host`: the
/// battery monitor of the examples, which tells the level of a lithium cell, twice its pin's
/// voltage, by the Battery Service 1.0 (0 to 100 in a byte).
#[test]
fn a_rust_program_tells_its_battery_level() {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics/battery_monitor");
    let program = cargo::find(None, |v| std::env::var_os(v)).expect("cargo");
    let built = match Builder::new(program).build(&root) {
        Err(BuildError::MissingTarget { target }) => {
            eprintln!("skipped: the Rust target {target} is not installed");
            return;
        }
        built => built.unwrap_or_else(|e| panic!("{e}")),
    };
    let firmware = simf_esp32c3::Firmware::read(&built[0].elf).unwrap();
    let options = simf_esp32c3::Options {
        mac: [2, 0, 0, 0, 0x10, 0],
        ..Default::default()
    };
    let boot = simf_esp32c3::Boot::Bootloader;
    let mut chip = simf_esp32c3::Esp32c3::with_options(&firmware, boot, options).unwrap();
    let millivolts = Arc::new(AtomicU32::new(0));
    let pin = millivolts.clone();
    chip.set_analog_source(move |_| {
        let volts = f64::from(pin.load(Ordering::Relaxed)) / 1000.0;
        [0.0, 0.0, 0.0, volts, 0.0, 0.0]
    });
    let mut b = Bench::of(vec![Board {
        chip: Chip::Esp32c3(Box::new(chip)),
        printed: String::new(),
    }]);

    let address = b.meet("SimF battery");
    assert_eq!(address.kind, BluetoothKind::Public);
    let services = &b.phone.view().found[0].services;
    assert_eq!(services, &[Uuid::short(0x180F)]);
    let connected = b.explored();
    // Its name (Generic Access), then the level, which can be read and followed.
    let mut all = connected.services.iter().flat_map(|s| &s.characteristics);
    let level = all.find(|c| c.uuid == Uuid::short(0x2A19)).unwrap().clone();
    assert_eq!((level.uuid, level.properties), (Uuid::short(0x2A19), 0x12));
    b.wait(400);
    assert_eq!(b.read("2A19"), [0]);
    b.act(Action::Follow(level.handle, true)).unwrap();
    b.wait(300);
    // The program's curve: 100 % from 4.2 V, 50 % at 3.82 V and 40 % at 3.79 V.
    millivolts.store(2120, Ordering::Relaxed);
    b.wait(600);
    assert_eq!(b.characteristic("2A19").value.unwrap(), [100]);
    millivolts.store(1910, Ordering::Relaxed);
    b.wait(600);
    let level = b.characteristic("2A19");
    // (An average that holds the change itself may be told between them.)
    assert!(level.told >= 2, "{}", level.told);
    let percent = level.value.unwrap()[0];
    assert!((48..=52).contains(&percent), "{percent} %");
}

const SERIAL: &str = r#"
#include <BluetoothSerial.h>
BluetoothSerial bt;
void setup() {
  Serial.begin(115200);
  bt.begin("terminal");
  Serial.println("ready");
}
void loop() {
  if (bt.available()) { String l = bt.readStringUntil('\n'); Serial.println("got " + l); bt.println("you said " + l); }
  delay(5);
}
"#;

/// The ESP32's older Bluetooth, through the core's BluetoothSerial: found by its name,
/// paired by the same number on both, then lines both ways.
#[test]
fn the_phone_opens_a_bluetooth_serial_line() {
    let numbers = r#"
  bt.enableSSP(true, true);
  bt.onConfirmRequest([](uint32_t n) { Serial.printf("same %06lu\n", (unsigned long)n); bt.confirmReply(true); });
  bt.begin("#;
    let sketch = SERIAL.replace("bt.begin(", numbers.trim());
    let Some(mut b) = Bench::new("esp32", &[("bt_serial", &sketch)]) else {
        return;
    };
    b.printed(0, "ready", 3000);
    let address = b.meet("terminal");
    assert_eq!(address.kind, BluetoothKind::Classic);
    b.until("a number", 6000, |b| b.phone.view().question.is_some());
    let Some(Question::Same(number)) = b.phone.view().question else {
        panic!("{:?}", b.phone.view().question);
    };
    b.printed(0, &format!("same {number:06}\n"), 1000);
    b.act(Action::Yes(true)).unwrap();
    let open = |b: &mut Bench| b.phone.view().connected.as_ref().is_some_and(|c| c.line);
    b.until("open", 3000, open);
    assert!(b.phone.view().connected.as_ref().unwrap().encrypted);

    b.act(Action::Send(b"hola\n".to_vec())).unwrap();
    b.printed(0, "got hola\r\n", 1000);
    b.wait(100);
    assert_eq!(b.phone.take_line(), b"you said hola\r\n");
    // Many frames, more than the first credits of RFCOMM allow (the core's own queue holds 512
    // bytes).
    for _ in 0..12 {
        let line = [vec![b'z'; 480], b"\n".to_vec()].concat();
        b.act(Action::Send(line)).unwrap();
        b.wait(400);
        let said = b.phone.take_line();
        assert_eq!(
            said.len(),
            480 + 9 + 2,
            "{}",
            String::from_utf8_lossy(&said)
        );
    }

    // Again: the keys are kept, so nothing is asked.
    b.act(Action::Disconnect).unwrap();
    b.wait(1000);
    b.act(Action::Connect(address)).unwrap();
    b.until("open", 5000, open);
    assert_eq!(b.phone.view().question, None);
    assert_eq!(b.warnings(), Vec::<String>::new());
}

/// Two ESP32: one finds the other's serial line by its name and talks to it.
#[test]
fn two_boards_share_a_bluetooth_serial_line() {
    let master = r#"
#include <BluetoothSerial.h>
BluetoothSerial bt;
void setup() {
  Serial.begin(115200);
  bt.begin("remote", true);
  Serial.printf("connected %d\n", bt.connect("terminal"));
  bt.println("hello");
}
void loop() { if (bt.available()) Serial.write(bt.read()); }
"#;
    let boards = [("bt_slave", SERIAL), ("bt_master", master)];
    let Some(mut b) = Bench::new("esp32", &boards) else {
        return;
    };
    b.printed(1, "connected 1\n", 15_000);
    b.printed(1, "you said hello", 3000);
}
