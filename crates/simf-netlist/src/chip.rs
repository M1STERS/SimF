//! The chips of `simf-parts` in netlists: the models a component file's `[[chip]]` may name,
//! the element an instance becomes, and how it is built into the circuit.

use simf_components::{ComponentDef, MAX_PIXELS, Part, PartKind, Text};
use simf_core::{Circuit, NodeId, SimError, Subsystem};
use simf_parts::{
    Air, BoschKind, ChipSystem, DhtKind, DhtNodes, Ds18b20Nodes, Hd44780Nodes, Hx711Nodes,
    I2cNodes, Max7219Nodes, ModuleSystem, Motion, NecNodes, Pcf8574Nodes, Ssd1306Nodes,
    Tm1637Nodes, Ws2812Nodes,
};

use crate::ast::{ChipModel, ChipSpec, ElementKind, Netlist};
use crate::build::BuildError;
use crate::parser::ParseError;

/// A whole-number parameter of a model: its name, and what it may be, for a message and as a
/// test.
type Parameter = (&'static str, &'static str, fn(f64) -> bool);

/// A model that a `[[chip]]` may name.
struct Model {
    name: &'static str,
    pins: &'static [&'static str],
    parameters: &'static [Parameter],
    /// The model with the values of its parameters.
    make: fn(&[u64]) -> ChipModel,
}

const MODELS: [Model; 17] = [
    Model {
        name: "pcf8574",
        pins: &[
            "vdd", "gnd", "scl", "sda", "a0", "a1", "a2", "p0", "p1", "p2", "p3", "p4", "p5", "p6",
            "p7",
        ],
        parameters: &[("base", "32 (0x20) or 56 (0x38)", |v| v == 32.0 || v == 56.0)],
        make: |v| ChipModel::Pcf8574 { base: v[0] as u8 },
    },
    Model {
        name: "hd44780",
        pins: &[
            "vdd", "gnd", "vo", "e", "rs", "rw", "db0", "db1", "db2", "db3", "db4", "db5", "db6",
            "db7",
        ],
        parameters: &[
            ("columns", "from 1 to 40", |v| (1.0..=40.0).contains(&v)),
            ("rows", "1, 2 or 4", |v| [1.0, 2.0, 4.0].contains(&v)),
        ],
        make: |v| ChipModel::Hd44780 {
            columns: v[0] as usize,
            rows: v[1] as usize,
        },
    },
    Model {
        name: "ssd1306",
        pins: &["vcc", "gnd", "scl", "sda"],
        parameters: &[("address", "60 (0x3C) or 61 (0x3D)", |v| {
            v == 60.0 || v == 61.0
        })],
        make: |v| ChipModel::Ssd1306 {
            address: v[0] as u8,
        },
    },
    Model {
        name: "ws2812",
        pins: &["vdd", "gnd", "din", "dout"],
        parameters: &[("count", "from 1 to 256", |v| {
            (1.0..=MAX_PIXELS as f64).contains(&v)
        })],
        make: |v| ChipModel::Ws2812 {
            count: v[0] as usize,
        },
    },
    Model {
        name: "dht11",
        pins: &["vdd", "gnd", "data", "humidity", "temperature"],
        parameters: &[],
        make: |_| ChipModel::Dht(DhtKind::Dht11),
    },
    Model {
        name: "dht22",
        pins: &["vdd", "gnd", "data", "humidity", "temperature"],
        parameters: &[],
        make: |_| ChipModel::Dht(DhtKind::Dht22),
    },
    Model {
        name: "ds18b20",
        pins: &["vdd", "gnd", "dq", "temperature"],
        parameters: &[("serial", "from 0 to 281474976710655 (48 bits)", |v| {
            (0.0..281_474_976_710_656.0).contains(&v)
        })],
        make: |v| ChipModel::Ds18b20 { serial: v[0] },
    },
    Model {
        name: "ds1307",
        pins: &["vdd", "gnd", "scl", "sda", "sqw", "date", "time"],
        parameters: &[],
        make: |_| ChipModel::Ds1307,
    },
    Model {
        name: "ds3231",
        pins: &[
            "vdd",
            "gnd",
            "scl",
            "sda",
            "sqw",
            "date",
            "time",
            "temperature",
        ],
        parameters: &[],
        make: |_| ChipModel::Ds3231,
    },
    Model {
        name: "bmp280",
        pins: &["vdd", "gnd", "scl", "sda", "sdo", "temperature", "pressure"],
        parameters: &[],
        make: |_| ChipModel::Bosch(BoschKind::Bmp280),
    },
    Model {
        name: "bme280",
        pins: &[
            "vdd",
            "gnd",
            "scl",
            "sda",
            "sdo",
            "temperature",
            "pressure",
            "humidity",
        ],
        parameters: &[],
        make: |_| ChipModel::Bosch(BoschKind::Bme280),
    },
    Model {
        name: "mpu6050",
        pins: &[
            "vdd",
            "gnd",
            "scl",
            "sda",
            "ad0",
            "int",
            "ax",
            "ay",
            "az",
            "temperature",
            "gx",
            "gy",
            "gz",
        ],
        parameters: &[],
        make: |_| ChipModel::Mpu6050,
    },
    Model {
        name: "hx711",
        pins: &[
            "vdd", "gnd", "sck", "dout", "avdd", "run", "ap", "an", "bp", "bn",
        ],
        parameters: &[("rate", "10 or 80", |v| v == 10.0 || v == 80.0)],
        make: |v| ChipModel::Hx711 { rate: v[0] as u32 },
    },
    Model {
        name: "ina219",
        pins: &["vdd", "gnd", "scl", "sda", "inp", "inn"],
        parameters: &[("address", "from 64 (0x40) to 79 (0x4F)", |v| {
            (64.0..=79.0).contains(&v)
        })],
        make: |v| ChipModel::Ina219 {
            address: v[0] as u8,
        },
    },
    Model {
        name: "max7219",
        pins: &["vdd", "gnd", "din", "clk", "load", "dout"],
        parameters: &[],
        make: |_| ChipModel::Max7219,
    },
    Model {
        name: "tm1637",
        pins: &["vdd", "gnd", "clk", "dio"],
        parameters: &[("digits", "from 1 to 6", |v| (1.0..=6.0).contains(&v))],
        make: |v| ChipModel::Tm1637 {
            digits: v[0] as usize,
        },
    },
    Model {
        name: "nec_remote",
        pins: &["vdd", "gnd", "out", "key"],
        parameters: &[("address", "from 0 to 255", |v| (0.0..=255.0).contains(&v))],
        make: |v| ChipModel::NecRemote {
            address: v[0] as u8,
        },
    },
];

/// The chips that are lights, for `[pixels]`.
const LIGHTS: &[&str] = &["ws2812", "max7219", "tm1637"];

/// What a `[[chip]]` says: its model, its pins with their nodes, and its parameters.
type Chip<'a> = (&'a str, &'a [(String, String)], &'a [(String, Text)]);

/// Checks that the `[screen]` of `def` names a chip that has a display, and its `[pixels]`
/// one that is lights. (Only the reading of `def` itself is done before: not which models are,
/// nor what is inside a subcomponent.)
pub(crate) fn check_shown(def: &ComponentDef) -> Result<(), ParseError> {
    if let Some(screen) = &def.screen {
        check_chip(def, "[screen]", &screen.chip, &["hd44780", "ssd1306"])?;
    }
    if let Some(pixels) = &def.pixels {
        check_chip(def, "[pixels]", &pixels.chip, LIGHTS)?;
    }
    Ok(())
}

/// Checks that `chip`, which `table` of `def` names, is one of `models`.
fn check_chip(
    def: &ComponentDef,
    table: &str,
    chip: &str,
    models: &[&str],
) -> Result<(), ParseError> {
    let named = |def: &ComponentDef, name: &str| {
        let part = def.parts.iter().find(|p| p.name.eq_ignore_ascii_case(name));
        part.map(|p| p.kind.clone())
    };
    let mut path = chip.split(':');
    let mut found = path.next().and_then(|first| named(def, first));
    for name in path {
        found = match found {
            Some(PartKind::Subcomponent {
                definition: Some(inner),
                ..
            }) => named(&inner, name),
            _ => None,
        };
    }
    let wrong = match found {
        Some(PartKind::Chip { model, .. }) => {
            if models.iter().any(|m| m.eq_ignore_ascii_case(&model)) {
                return Ok(());
            }
            let none = if table == "[screen]" {
                "display"
            } else {
                "lights"
            };
            format!("is a {model}, which has no {none}")
        }
        _ => "is not a [[chip]]".to_string(),
    };
    Err(ParseError {
        line: 0,
        file: Some(def.file.clone()),
        message: format!("{table}: `{chip}` {wrong}; it takes: {}", models.join(", ")),
    })
}

/// The element that the `[[chip]]` `part` of an instance becomes. `node` gives a node of the
/// component in the flat circuit; `number` evaluates a formula of the instance's parameters.
pub(crate) fn expand(
    def: &ComponentDef,
    part: &Part,
    (model, connect, parameters): Chip,
    node: impl Fn(&str) -> String,
    number: impl Fn(&Text) -> Result<f64, ParseError>,
) -> Result<ElementKind, ParseError> {
    let label = format!("[[chip]] `{}`", part.name);
    let fail = |line: usize, message: String| ParseError {
        line,
        file: Some(def.file.clone()),
        message,
    };
    let Some(known) = MODELS.iter().find(|m| m.name.eq_ignore_ascii_case(model)) else {
        let names: Vec<&str> = MODELS.iter().map(|m| m.name).collect();
        return Err(fail(
            part.line,
            format!(
                "{label}: there is no chip `{model}`; SimF has {}",
                names.join(", ")
            ),
        ));
    };
    let pins = known.pins;
    if let Some((pin, _)) = connect
        .iter()
        .find(|(pin, _)| !pins.iter().any(|p| p.eq_ignore_ascii_case(pin)))
    {
        return Err(fail(
            part.line,
            format!(
                "the `connect` of {label}: the chip has no pin `{pin}`; its pins are {}",
                pins.join(", ")
            ),
        ));
    }
    let nodes = pins
        .iter()
        .map(|pin| {
            let given = connect.iter().find(|(p, _)| p.eq_ignore_ascii_case(pin));
            match given {
                Some((_, n)) => Ok(node(n)),
                None if def.node(pin).is_some() => Ok(node(pin)),
                None => Err(fail(
                    part.line,
                    format!("{label}: the pin `{pin}` is not connected: name it in `connect`, or give the component a pin or node `{pin}`"),
                )),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some((name, text)) = parameters.iter().find(|(name, _)| {
        let known = known.parameters.iter();
        !known.map(|(k, ..)| k).any(|k| k.eq_ignore_ascii_case(name))
    }) {
        let names: Vec<&str> = known.parameters.iter().map(|(k, ..)| *k).collect();
        let has = if names.is_empty() {
            "none".to_string()
        } else {
            names.join(", ")
        };
        return Err(fail(
            text.line,
            format!("{label}: the chip has no parameter `{name}`; it has {has}"),
        ));
    }
    let mut values = Vec::new();
    for (name, what, valid) in known.parameters {
        let Some((_, text)) = parameters
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        else {
            return Err(fail(
                part.line,
                format!("{label}: give its parameter `{name}`, {what}"),
            ));
        };
        let value = number(text)?;
        if value.fract() != 0.0 || !valid(value) {
            return Err(fail(
                text.line,
                format!("{label}: `{name}` is {what}, not {value}"),
            ));
        }
        values.push(value as u64);
    }
    let model = (known.make)(&values);
    if let ChipModel::Hd44780 { columns, rows: 4 } = model
        && columns > 20
    {
        return Err(fail(
            part.line,
            format!("{label}: with 4 rows it has at most 20 columns, not {columns}"),
        ));
    }
    let count = match model {
        ChipModel::Ws2812 { count } => Some(count),
        ChipModel::Max7219 => Some(64),
        ChipModel::Tm1637 { digits } => Some(8 * digits),
        _ => None,
    };
    if let (Some(count), Some(pixels)) = (count, &def.pixels)
        && pixels.chip.eq_ignore_ascii_case(&part.name)
    {
        // Every light has its place, or `lights` says which has one.
        let places = pixels.places.len();
        let wrong = match &pixels.lights {
            None => (places != count).then(|| format!("[pixels] has {places} places for them")),
            Some(lights) => (lights.iter().find(|&&k| k >= count))
                .map(|k| format!("[pixels] shows its light {k}; they count from 0")),
        };
        if let Some(wrong) = wrong {
            return Err(fail(
                part.line,
                format!("{label} is {count} lights, and {wrong}"),
            ));
        }
    }
    Ok(ElementKind::Chip(Box::new(ChipSpec { model, nodes })))
}

/// Adds the netlist's chips to `circuit`, each with the driver of its pins.
pub(crate) fn build(netlist: &Netlist, circuit: &mut Circuit) -> Result<(), BuildError> {
    for element in &netlist.elements {
        let ElementKind::Chip(spec) = &element.kind else {
            continue;
        };
        let n: Vec<NodeId> = spec.nodes.iter().map(|n| circuit.node(n)).collect();
        let eight = |first: usize| std::array::from_fn(|k| n[first + k]);
        let failed = |error: SimError| BuildError {
            line: element.line,
            error,
        };
        let name = &element.name;
        let (device, system): (_, Box<dyn Subsystem>) = match spec.model {
            ChipModel::Pcf8574 { base } => {
                let nodes = Pcf8574Nodes {
                    vdd: n[0],
                    gnd: n[1],
                    scl: n[2],
                    sda: n[3],
                    address: [n[4], n[5], n[6]],
                    port: eight(7),
                };
                let chip = ChipSystem::pcf8574(name, &nodes, base);
                (chip.device(), Box::new(chip))
            }
            ChipModel::Hd44780 { columns, rows } => {
                let nodes = Hd44780Nodes {
                    vdd: n[0],
                    gnd: n[1],
                    vo: n[2],
                    e: n[3],
                    rs: n[4],
                    rw: n[5],
                    db: eight(6),
                };
                let chip = ChipSystem::hd44780(name, &nodes, columns, rows);
                (chip.device(), Box::new(chip))
            }
            ChipModel::Ssd1306 { address } => {
                let nodes = Ssd1306Nodes {
                    vcc: n[0],
                    gnd: n[1],
                    scl: n[2],
                    sda: n[3],
                };
                let chip = simf_parts::ssd1306(name, &nodes, address);
                (chip.device(), Box::new(chip))
            }
            ChipModel::Ws2812 { count } => {
                let nodes = Ws2812Nodes {
                    vdd: n[0],
                    gnd: n[1],
                    din: n[2],
                    dout: n[3],
                };
                let chip = simf_parts::ws2812(name, &nodes, count);
                (chip.device(), Box::new(chip))
            }
            model => {
                let chip = sensor(name, model, &n);
                (chip.device(), Box::new(chip))
            }
        };
        circuit
            .add_device(device.map_err(failed)?)
            .map_err(failed)?;
        circuit.add_subsystem(system);
    }
    Ok(())
}

/// A sensor, a clock, a meter or a display's driver at the nodes `n`, in the order of its model's pins.
fn sensor(name: &str, model: ChipModel, n: &[NodeId]) -> ModuleSystem {
    let (vdd, gnd) = (n[0], n[1]);
    // (Of those on an I2C bus.)
    let bus = I2cNodes {
        vdd,
        gnd,
        scl: n[2],
        sda: n[3],
    };
    match model {
        ChipModel::Dht(kind) => {
            let nodes = DhtNodes {
                vdd,
                gnd,
                data: n[2],
                humidity: n[3],
                temperature: n[4],
            };
            simf_parts::dht(name, &nodes, kind)
        }
        ChipModel::Ds18b20 { serial } => {
            let nodes = Ds18b20Nodes {
                vdd,
                gnd,
                dq: n[2],
                temperature: n[3],
            };
            simf_parts::ds18b20(name, &nodes, serial)
        }
        ChipModel::Ds1307 => simf_parts::ds1307(name, &bus, n[4], (n[5], n[6])),
        ChipModel::Ds3231 => simf_parts::ds3231(name, &bus, (n[4], n[7]), (n[5], n[6])),
        ChipModel::Bosch(kind) => {
            let air = Air {
                temperature: n[5],
                pressure: n[6],
                humidity: n.get(7).copied().unwrap_or(gnd),
            };
            simf_parts::bosch(name, &bus, n[4], &air, kind)
        }
        ChipModel::Mpu6050 => {
            let motion = Motion {
                acceleration: [n[6], n[7], n[8]],
                temperature: n[9],
                rotation: [n[10], n[11], n[12]],
            };
            simf_parts::mpu6050(name, &bus, (n[4], n[5]), &motion)
        }
        ChipModel::Hx711 { rate } => {
            let nodes = Hx711Nodes {
                vdd,
                gnd,
                sck: n[2],
                dout: n[3],
                avdd: n[4],
                run: n[5],
                a: (n[6], n[7]),
                b: (n[8], n[9]),
            };
            simf_parts::hx711(name, &nodes, rate)
        }
        ChipModel::Ina219 { address } => simf_parts::ina219(name, &bus, (n[4], n[5]), address),
        ChipModel::Max7219 => {
            let nodes = Max7219Nodes {
                vdd,
                gnd,
                din: n[2],
                clk: n[3],
                load: n[4],
                dout: n[5],
            };
            simf_parts::max7219(name, &nodes)
        }
        ChipModel::Tm1637 { digits } => {
            let nodes = Tm1637Nodes {
                vdd,
                gnd,
                clk: n[2],
                dio: n[3],
            };
            simf_parts::tm1637(name, &nodes, digits)
        }
        ChipModel::NecRemote { address } => {
            let nodes = NecNodes {
                vdd,
                gnd,
                out: n[2],
                key: n[3],
            };
            simf_parts::nec_remote(name, &nodes, address)
        }
        ChipModel::Pcf8574 { .. }
        | ChipModel::Hd44780 { .. }
        | ChipModel::Ssd1306 { .. }
        | ChipModel::Ws2812 { .. } => unreachable!("built with the displays and the lights"),
    }
}
