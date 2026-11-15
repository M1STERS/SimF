//! Builds the digital parts of a netlist: which nets are digital, the engine's parts,
//! and the bridges where digital pins meet analog nodes.
//!
//! A net is **digital** when only digital pins connect it, all of them on parts with
//! the same common terminal and the same supply (or none), nothing else names it (an
//! analog element, a formula, `.ic` or `.nodeset`), and the outputs that drive it have
//! no `Cout` or `Tau`: its level is then known exactly from the engine, and it needs no
//! unknown in the circuit's equations. Every other net that a digital pin is on is
//! **analog**: an input there reads a watch, and an output drives it through a
//! [`DigitalDriver`](simf_core::elements::DigitalDriver).
//!
//! A digital part of a component file follows a **supply** ([`DigitalSupply`]): its
//! levels are 0 and 1, fractions of the supply; its watches read fractions of it; its
//! drivers switch their outputs between the supply and the common; and its timing is
//! sampled from the supply's voltage.

use std::collections::HashMap;

use simf_core::elements::DigitalDriver;
use simf_core::{Circuit, NodeId, SimError};
use simf_digital::{
    Conductances, DigitalSystem, FLOATING, Function, Gate, NetId, Part, SupplyTiming, Timing,
};

use crate::ast::{DigitalModel, DigitalSpec, DigitalSupply, ElementKind, InitialTarget, Netlist};
use crate::build::BuildError;

/// The share of the swing that a `SCHMITT` without `Vh` is from `Vt`, either way.
const DEFAULT_HYSTERESIS: f64 = 0.025;

/// The share of an output's swing that a datasheet's transition time spans: from 10 %
/// to 90 %. A ramp of the whole swing takes `tt / 0.8`.
const TRANSITION_SPAN: f64 = 0.8;

/// The smallest output resistance that a supply's formula gives; a smaller one, or a
/// negative one, is taken as this.
const MIN_RESISTANCE: f64 = 1e-3;

/// The timing of a part that follows `supply`, at a supply voltage `vs`.
///
/// - The ramp spans the whole swing: `tt / 0.8`.
/// - The engine's delay is when the ramp starts: half a ramp before the output crosses
///   the middle of its swing, which is `tpd` after the input's crossing. A ramp longer
///   than twice `tpd` starts at once, and crosses the middle later than `tpd`.
/// - A tri-state output turns on `ten` after its enable crosses its threshold: it ramps
///   from the middle of its swing, which it crosses then. It lets go `tdis` after.
/// - The thresholds are `threshold ± hysteresis/2`. A threshold that is not a number is
///   0.5; a hysteresis that is not a number, or is negative, is 0.
/// - Delays below zero are taken as zero; resistances are kept between 1 mΩ and 1 TΩ
///   (an open output), and one that is not a number is open.
pub(crate) fn supply_timing(supply: &DigitalSupply, vs: f64) -> SupplyTiming {
    let delay = |formula| {
        let v = supply.at(formula, vs);
        if v.is_finite() && v > 0.0 { v } else { 0.0 }
    };
    let resistance = |formula| {
        let v = supply.at(formula, vs);
        let v = if v.is_nan() { f64::INFINITY } else { v };
        v.clamp(MIN_RESISTANCE, 1.0 / FLOATING)
    };
    let ramp = delay(&supply.tt) / TRANSITION_SPAN;
    let (rhigh, rlow) = (resistance(&supply.rhigh), resistance(&supply.rlow));
    let threshold = supply.at(&supply.threshold, vs);
    let threshold = if threshold.is_finite() {
        threshold
    } else {
        0.5
    };
    let width = delay(&supply.hysteresis);
    SupplyTiming {
        timing: Timing {
            td: (delay(&supply.tpd) - ramp / 2.0).max(0.0),
            ten: delay(&supply.ten),
            tdis: delay(&supply.tdis),
            trise: ramp,
            tfall: ramp,
        },
        conductances: Conductances {
            low: 1.0 / rlow,
            high: 1.0 / rhigh,
            unknown: 2.0 / (rhigh + rlow),
        },
        thresholds: (threshold + width / 2.0, threshold - width / 2.0),
    }
}

/// The watches of inputs on parts that follow a supply, by node, common, supply and
/// threshold formulas: only inputs whose thresholds follow the supply alike share one.
type SuppliedWatches = HashMap<(NodeId, NodeId, NodeId, String), NetId>;

/// How the digital pins use one net.
#[derive(Debug)]
struct NetUse {
    /// The name as first written.
    spelling: String,
    /// The elements whose outputs drive it.
    drivers: Vec<usize>,
    /// The elements whose inputs read it.
    loads: Vec<usize>,
    /// The common terminals of those elements, lowercased.
    coms: Vec<String>,
    /// Their supplies, lowercased; `None` for a part that follows none.
    supplies: Vec<Option<String>>,
    /// A driver has `Cout` or `Tau`.
    slow: bool,
}

/// A digital element of the netlist.
struct Element<'a> {
    name: &'a str,
    line: usize,
    spec: &'a DigitalSpec,
}

/// Where a pin's net is in the built circuit.
#[derive(Debug, Clone, Copy)]
enum Place {
    Digital(NetId),
    Analog(NodeId),
}

/// Adds the netlist's digital parts to `circuit`, whose other elements, rules and
/// formulas are already built.
pub(crate) fn build(netlist: &Netlist, circuit: &mut Circuit) -> Result<(), BuildError> {
    let elements: Vec<Element<'_>> = netlist
        .elements
        .iter()
        .filter_map(|e| match &e.kind {
            ElementKind::Digital(spec) => Some(Element {
                name: &e.name,
                line: e.line,
                spec,
            }),
            _ => None,
        })
        .collect();
    if elements.is_empty() {
        return Ok(());
    }
    // A common terminal and a supply are analog nodes.
    for e in &elements {
        circuit.node(&e.spec.com);
        if let Some(supply) = &e.spec.supply {
            circuit.node(&supply.node);
        }
    }
    let named: Vec<String> = netlist
        .initial_conditions
        .iter()
        .chain(&netlist.nodesets)
        .filter_map(|ic| match &ic.target {
            InitialTarget::Voltage(node) => Some(node.to_ascii_lowercase()),
            InitialTarget::Current(_) => None,
        })
        .collect();

    let uses = net_uses(&elements);
    let mut places: HashMap<String, Place> = HashMap::new();
    let mut system = DigitalSystem::new();
    for net in &uses {
        let key = net.spelling.to_ascii_lowercase();
        let digital = circuit.find_node(&net.spelling).is_none()
            && !named.contains(&key)
            && !net.slow
            && net.coms.iter().all(|c| *c == net.coms[0])
            && net.supplies.iter().all(|s| *s == net.supplies[0]);
        let place = if digital {
            if net.drivers.is_empty() {
                let reader = &elements[net.loads[0]];
                return Err(error(
                    reader,
                    format!(
                        "`{}` connects only inputs of digital parts: nothing drives it; connect an output or a source to it",
                        net.spelling
                    ),
                ));
            }
            let id = system.engine_mut().net(&net.spelling);
            let driver = elements[net.drivers[0]].spec;
            let com = circuit.node(&driver.com);
            let supply = driver.supply.as_ref().map(|s| circuit.node(&s.node));
            system.report(id, com, supply);
            Place::Digital(id)
        } else {
            Place::Analog(circuit.node(&net.spelling))
        };
        places.insert(key, place);
    }

    let mut supplied = SuppliedWatches::new();
    for e in &elements {
        let part = part(e, circuit, &places, &mut system, &mut supplied)?;
        let id = system
            .engine_mut()
            .add(part)
            .map_err(|err| error(e, err.to_string()))?;
        if let Some(supply) = &e.spec.supply {
            let nodes = (circuit.node(&supply.node), circuit.node(&e.spec.com));
            let supply = supply.clone();
            system.timed(id, nodes, move |vs| supply_timing(&supply, vs));
        }
    }
    circuit.add_subsystem(Box::new(system));
    Ok(())
}

/// How the digital pins use each net, in the order the nets first appear.
fn net_uses(elements: &[Element<'_>]) -> Vec<NetUse> {
    let mut uses: Vec<NetUse> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (k, e) in elements.iter().enumerate() {
        let com = e.spec.com.to_ascii_lowercase();
        let supply = e.spec.supply.as_ref().map(|s| s.node.to_ascii_lowercase());
        let slow = e.spec.params.cout > 0.0 || e.spec.params.tau > 0.0;
        let outputs = [&e.spec.q, &e.spec.q_bar];
        let pins = e
            .spec
            .inputs
            .iter()
            .flatten()
            .map(|n| (n, false))
            .chain(outputs.into_iter().flatten().map(|n| (n, true)));
        for (node, output) in pins {
            let i = *index.entry(node.to_ascii_lowercase()).or_insert_with(|| {
                uses.push(NetUse {
                    spelling: node.clone(),
                    drivers: Vec::new(),
                    loads: Vec::new(),
                    coms: Vec::new(),
                    supplies: Vec::new(),
                    slow: false,
                });
                uses.len() - 1
            });
            let net = &mut uses[i];
            if output {
                net.drivers.push(k);
                net.slow |= slow;
            } else {
                net.loads.push(k);
            }
            net.coms.push(com.clone());
            net.supplies.push(supply.clone());
        }
    }
    uses
}

fn error(e: &Element<'_>, reason: String) -> BuildError {
    BuildError {
        line: e.line,
        error: SimError::InvalidParameter {
            device: e.name.to_string(),
            reason,
        },
    }
}

/// A resistance parameter, which must be positive.
fn resistance(e: &Element<'_>, what: &str, ohms: f64) -> Result<f64, BuildError> {
    if ohms.is_finite() && ohms > 0.0 {
        Ok(ohms)
    } else {
        Err(error(e, format!("{what} must be positive, got {ohms}")))
    }
}

/// The engine's part for `e`, with watches for its inputs on analog nodes and drivers
/// for its outputs on them.
fn part(
    e: &Element<'_>,
    circuit: &mut Circuit,
    places: &HashMap<String, Place>,
    system: &mut DigitalSystem,
    supplied: &mut SuppliedWatches,
) -> Result<Part, BuildError> {
    let p = &e.spec.params;
    let function = match e.spec.model {
        DigitalModel::Buf => Function::Gate(Gate::Buf),
        DigitalModel::And => Function::Gate(Gate::And),
        DigitalModel::Or => Function::Gate(Gate::Or),
        DigitalModel::Xor => Function::Gate(Gate::Xor),
        DigitalModel::Schmitt => Function::Schmitt,
        DigitalModel::DFlop => Function::DFlop,
        DigitalModel::SrFlop => Function::SrFlop,
        DigitalModel::Tristate => Function::Tristate,
        DigitalModel::Table(table) => Function::Table(table),
    };
    let middle = 0.5 * (p.vhigh + p.vlow);
    // A part on a supply starts with its timing at 0 V, as the system gives it until
    // the first solution.
    let at_zero = e.spec.supply.as_ref().map(|s| supply_timing(s, 0.0));
    let (rising, falling) = match (&at_zero, e.spec.model) {
        (Some(at_zero), _) => at_zero.thresholds,
        (None, DigitalModel::Schmitt) => {
            let vt = p.vt.unwrap_or(middle);
            let vh = p.vh.unwrap_or(DEFAULT_HYSTERESIS * (p.vhigh - p.vlow));
            (vt + vh, vt - vh)
        }
        (None, _) => {
            let threshold = p.reference.unwrap_or(middle);
            (threshold, threshold)
        }
    };
    let (conductances, timing) = match &at_zero {
        Some(at_zero) => (at_zero.conductances, at_zero.timing),
        None => {
            let rout = resistance(e, "Rout", p.rout)?;
            let conductances = Conductances {
                low: 1.0 / resistance(e, "Rlow", p.rlow.unwrap_or(rout))?,
                high: 1.0 / resistance(e, "Rhigh", p.rhigh.unwrap_or(rout))?,
                unknown: 1.0 / rout,
            };
            let timing = Timing {
                td: p.td,
                ten: p.td,
                tdis: p.td,
                trise: p.trise,
                tfall: p.tfall.unwrap_or(p.trise),
            };
            (conductances, timing)
        }
    };
    let com = circuit.node(&e.spec.com);
    let supply = e.spec.supply.as_ref().map(|s| circuit.node(&s.node));
    let place = |node: &String| places[&node.to_ascii_lowercase()];

    // The thresholds of a part on a supply follow it: its watches are shared only with
    // inputs whose thresholds are the same formulas.
    let formulas = e
        .spec
        .supply
        .as_ref()
        .map(|s| format!("{:?} {:?}", s.threshold, s.hysteresis));
    let mut inputs = Vec::with_capacity(e.spec.inputs.len());
    for input in &e.spec.inputs {
        inputs.push(input.as_ref().map(|node| {
            match (place(node), supply, &formulas) {
                (Place::Digital(net), ..) => net,
                (Place::Analog(node), Some(s), Some(formulas)) => *supplied
                    .entry((node, com, s, formulas.clone()))
                    .or_insert_with(|| system.unshared_watch(node, com, supply, rising, falling)),
                (Place::Analog(node), ..) => system.watch(node, com, supply, rising, falling),
            }
        }));
    }
    // The outputs on analog nodes are one driver device, named after the part. An `A`
    // device's reports the current into each of their pins and into the common, under
    // LTspice's pin numbers: `I7(A1)` for Q, `I6(A1)` for /Q and `I8(A1)` for the
    // common. An output on a digital net carries no current (inputs take none), and has
    // no pin current. A part on a supply reports none: its current shows in its
    // component's supply and ground pins.
    let built = |error: SimError| BuildError {
        line: e.line,
        error,
    };
    let mut driver = DigitalDriver::new(e.name, com);
    if let Some(supply) = supply {
        driver = driver.supplied_by(supply);
    }
    let mut currents = Vec::new();
    let mut nets = [None, None];
    for (net, (node, pin)) in nets.iter_mut().zip([(&e.spec.q, 7), (&e.spec.q_bar, 6)]) {
        let Some(node) = node else {
            continue;
        };
        *net = Some(match place(node) {
            Place::Digital(net) => net,
            Place::Analog(node) => {
                let output = driver
                    .add_output(node, if p.cout > 0.0 { p.cout } else { 0.0 })
                    .map_err(built)?;
                currents.push(format!("I{pin}({})", e.name));
                system.driver(e.name, output, e.name, conductances)
            }
        });
    }
    if driver.outputs() > 0 {
        if supply.is_none() {
            driver.report_currents(currents, format!("I8({})", e.name));
        }
        circuit.add_device(driver).map_err(built)?;
    }
    let [q, q_bar] = nets;

    let mut part = Part::new(e.name, function)
        .pins(inputs)
        .levels(p.vlow, p.vhigh)
        .delay(timing.td)
        .enable_delay(timing.ten)
        .disable_delay(timing.tdis)
        .ramps(timing.trise, timing.tfall)
        .tau(p.tau)
        .thresholds(rising, falling)
        .start_high(p.start_high);
    part.q = q;
    part.q_bar = q_bar;
    Ok(part)
}
