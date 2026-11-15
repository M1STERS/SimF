use std::collections::HashMap;

use crate::{Device, Rule, SimError, Subsystem};

/// Identifies a node of a [`Circuit`]. Node `0` is always ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    /// The reference node (`0` in SPICE netlists).
    pub const GROUND: NodeId = NodeId(0);

    pub(crate) fn from_index(index: usize) -> Self {
        NodeId(u32::try_from(index).expect("node index exceeds u32"))
    }

    /// Returns `true` for the ground node.
    pub fn is_ground(self) -> bool {
        self.0 == 0
    }

    /// Position of the node in the circuit's node table (ground is 0).
    pub fn index(self) -> usize {
        self.0 as usize
    }

    /// Row (and column) of this node's voltage in the MNA system, or `None` for ground,
    /// which has no equation because its voltage is fixed at 0 V.
    pub fn row(self) -> Option<usize> {
        (self.0 as usize).checked_sub(1)
    }
}

/// A netlist turned into data: named nodes plus the devices connecting them.
///
/// Node and device names are case-insensitive, as in SPICE. The original spelling is
/// kept for display.
#[derive(Debug)]
pub struct Circuit {
    node_names: Vec<String>,
    node_lookup: HashMap<String, NodeId>,
    devices: Vec<Box<dyn Device>>,
    device_lookup: HashMap<String, usize>,
    states: Vec<(String, f64)>,
    state_lookup: HashMap<String, usize>,
    rules: Vec<Rule>,
    subsystems: Vec<Box<dyn Subsystem>>,
}

impl Default for Circuit {
    fn default() -> Self {
        Self::new()
    }
}

impl Circuit {
    /// Creates an empty circuit that contains only the ground node `0`.
    pub fn new() -> Self {
        let mut node_lookup = HashMap::new();
        node_lookup.insert("0".to_string(), NodeId::GROUND);
        Self {
            node_names: vec!["0".to_string()],
            node_lookup,
            devices: Vec::new(),
            device_lookup: HashMap::new(),
            states: Vec::new(),
            state_lookup: HashMap::new(),
            rules: Vec::new(),
            subsystems: Vec::new(),
        }
    }

    /// Returns the node called `name`, creating it if needed. `"0"` is ground.
    pub fn node(&mut self, name: &str) -> NodeId {
        let key = name.to_ascii_lowercase();
        if let Some(&id) = self.node_lookup.get(&key) {
            return id;
        }
        let id = NodeId::from_index(self.node_names.len());
        self.node_names.push(name.to_string());
        self.node_lookup.insert(key, id);
        id
    }

    /// Looks up an existing node without creating it.
    pub fn find_node(&self, name: &str) -> Option<NodeId> {
        self.node_lookup.get(&name.to_ascii_lowercase()).copied()
    }

    /// The name of a node as first written.
    pub fn node_name(&self, id: NodeId) -> &str {
        &self.node_names[id.index()]
    }

    /// Number of nodes, including ground.
    pub fn node_count(&self) -> usize {
        self.node_names.len()
    }

    /// Adds a device. Fails if another device already uses the same name.
    pub fn add_device<D: Device + 'static>(&mut self, device: D) -> Result<(), SimError> {
        self.add_boxed(Box::new(device))
    }

    /// Adds an already boxed device. Fails if another device already uses the same name.
    pub fn add_boxed(&mut self, device: Box<dyn Device>) -> Result<(), SimError> {
        let key = device.name().to_ascii_lowercase();
        if self.device_lookup.contains_key(&key) {
            return Err(SimError::DuplicateDevice(device.name().to_string()));
        }
        self.device_lookup.insert(key, self.devices.len());
        self.devices.push(device);
        Ok(())
    }

    /// All devices, in insertion order.
    pub fn devices(&self) -> &[Box<dyn Device>] {
        &self.devices
    }

    /// Looks up a device by name (case-insensitive).
    pub fn device(&self, name: &str) -> Option<&dyn Device> {
        self.device_index(name).map(|i| self.devices[i].as_ref())
    }

    pub(crate) fn device_index(&self, name: &str) -> Option<usize> {
        self.device_lookup.get(&name.to_ascii_lowercase()).copied()
    }

    pub(crate) fn devices_mut(&mut self) -> &mut [Box<dyn Device>] {
        &mut self.devices
    }

    /// Adds a state variable with its initial value (see [`crate::events`]). Names are
    /// case-insensitive; a name used twice is an error.
    pub fn add_state(&mut self, name: &str, initial: f64) -> Result<(), SimError> {
        let key = name.to_ascii_lowercase();
        let invalid = |reason: String| SimError::InvalidRule {
            name: name.to_string(),
            reason,
        };
        if !initial.is_finite() {
            return Err(invalid(format!("its initial value is {initial}")));
        }
        if self.state_lookup.contains_key(&key) {
            return Err(invalid("the state variable is defined twice".into()));
        }
        self.state_lookup.insert(key, self.states.len());
        self.states.push((name.to_string(), initial));
        Ok(())
    }

    /// The state variables: their names as written and initial values, in the order
    /// they were added.
    pub fn states(&self) -> &[(String, f64)] {
        &self.states
    }

    /// The index of a state variable (case-insensitive).
    pub fn state_index(&self, name: &str) -> Option<usize> {
        self.state_lookup.get(&name.to_ascii_lowercase()).copied()
    }

    /// Adds a rule. Rules that fire at the same instant apply in the order they were
    /// added, so a later one wins. A rule name used twice is an error.
    pub fn add_rule(&mut self, rule: Rule) -> Result<(), SimError> {
        if self
            .rules
            .iter()
            .any(|r| r.name().eq_ignore_ascii_case(rule.name()))
        {
            return Err(SimError::InvalidRule {
                name: rule.name().to_string(),
                reason: "the rule is defined twice".into(),
            });
        }
        self.rules.push(rule);
        Ok(())
    }

    /// The rules, in the order they were added.
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub(crate) fn rules_mut(&mut self) -> &mut [Rule] {
        &mut self.rules
    }

    /// Adds a part simulated by events (see [`crate::subsystem`]). Its watches must
    /// read nodes of this circuit, and its drivers must be
    /// [`DigitalDriver`](crate::elements::DigitalDriver) devices of it, added before
    /// the simulation starts.
    pub fn add_subsystem(&mut self, subsystem: Box<dyn Subsystem>) {
        self.subsystems.push(subsystem);
    }

    /// The parts simulated by events, in the order they were added.
    pub fn subsystems(&self) -> &[Box<dyn Subsystem>] {
        &self.subsystems
    }

    pub(crate) fn subsystems_mut(&mut self) -> &mut [Box<dyn Subsystem>] {
        &mut self.subsystems
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ground_is_node_zero_and_names_are_case_insensitive() {
        let mut c = Circuit::new();
        assert_eq!(c.node("0"), NodeId::GROUND);
        let out = c.node("Out");
        assert_eq!(c.node("OUT"), out);
        assert_eq!(c.node_name(out), "Out");
        assert_eq!(out.row(), Some(0));
        assert_eq!(NodeId::GROUND.row(), None);
        assert_eq!(c.node_count(), 2);
    }
}
