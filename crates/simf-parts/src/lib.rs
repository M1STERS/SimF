//! # simf-parts
//!
//! Chips that a component file uses with `[[chip]]`: their logic is written here, from their
//! datasheets, and works at the edges of their pins. [`ChipSystem`] and [`ModuleSystem`] put
//! one in a circuit, as one of its [subsystems](simf_core::subsystem).
//!
//! - [`hd44780`]: the controller of character displays.
//! - [`pcf8574`]: eight pins on an I2C bus.
//! - [`ssd1306`](ssd1306()): the controller of a small OLED display.
//! - [`ws2812`](ws2812()): lights of any colour, in a chain.
//! - [`dht`](dht()): the DHT11 and the DHT22, for the humidity and the temperature.
//! - [`ds18b20`](ds18b20()): a thermometer on a 1-Wire bus.
//! - [`ds1307`] and [`ds3231`]: clocks with a calendar.
//! - [`bosch`](bosch()): the BMP280 and the BME280, for the air's pressure, temperature and
//!   humidity.
//! - [`mpu6050`](mpu6050()): an accelerometer and a gyroscope.
//! - [`hx711`](hx711()): a converter for a load cell.
//! - [`ina219`](ina219()): a meter of current and power.
//! - [`max7219`](max7219()): 64 lights of one colour.
//! - [`tm1637`](tm1637()): the digits of a clock.
//! - [`nec_remote`]: an infrared receiver, and the remote that is pointed at it.
//!
//! What a sensor measures reaches it as a voltage of a node, which the component file makes
//! from its knobs.

mod bosch;
mod clocks;
mod device;
mod dht;
mod ds18b20;
mod font;
pub mod hd44780;
mod hx711;
mod i2c;
mod ina219;
mod lamps;
mod max7219;
mod module;
mod mpu6050;
mod nec;
pub mod pcf8574;
mod ssd1306;
mod system;
mod tm1637;
mod ws2812;

pub use bosch::{Air, BoschKind, bosch};
pub use clocks::{ds1307, ds3231};
pub use device::I2cNodes;
pub use dht::{DhtKind, DhtNodes, dht};
pub use ds18b20::{Ds18b20Nodes, ds18b20};
pub use hx711::{Hx711Nodes, hx711};
pub use ina219::ina219;
pub use max7219::{Max7219Nodes, max7219};
pub use module::ModuleSystem;
pub use mpu6050::{Motion, mpu6050};
pub use nec::{NecNodes, nec_remote};
pub use ssd1306::{Ssd1306Nodes, ssd1306};
pub use system::{ChipSystem, Hd44780Nodes, Pcf8574Nodes};
pub use tm1637::{Tm1637Nodes, tm1637};
pub use ws2812::{Ws2812Nodes, ws2812};
