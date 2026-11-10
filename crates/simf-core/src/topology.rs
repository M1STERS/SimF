//! Topology checks that run before any matrix is built, so common netlist mistakes get
//! a clear message instead of a "singular matrix" error.

use crate::{Circuit, DcEdge, NodeId, SimError};

/// Union-find over node indices.
struct DisjointSets {
    parent: Vec<usize>,
}

impl DisjointSets {
    fn new(size: usize) -> Self {
        Self {
            parent: (0..size).collect(),
        }
    }

    fn find(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    /// Joins the sets of `a` and `b`. Returns `false` if they were already joined.
    fn union(&mut self, a: usize, b: usize) -> bool {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return false;
        }
        self.parent[rb] = ra;
        true
    }
}

/// Rejects circuits with nodes that have no path to ground at all, and loops made only
/// of voltage-defining elements (which includes ideal inductors).
///
/// Returns the nodes that reach ground only through capacitors. They have no DC
/// solution, so analyses that need one reject the circuit, while a transient with
/// `uic` runs. With `rshunt`, a resistor ties every node to ground, so no node floats.
pub(crate) fn check(circuit: &Circuit, rshunt: bool) -> Result<Vec<NodeId>, SimError> {
    let count = circuit.node_count();
    // Connected through anything, including capacitors.
    let mut connected = DisjointSets::new(count);
    // Connected at DC, with capacitors open.
    let mut dc_connected = DisjointSets::new(count);
    let mut voltage_defined = DisjointSets::new(count);
    let mut edges = Vec::new();
    if rshunt {
        for i in 1..count {
            connected.union(NodeId::GROUND.index(), i);
            dc_connected.union(NodeId::GROUND.index(), i);
        }
    }

    for device in circuit.devices() {
        edges.clear();
        device.dc_edges(&mut edges);
        for &edge in &edges {
            match edge {
                DcEdge::Conductive(a, b) => {
                    connected.union(a.index(), b.index());
                    dc_connected.union(a.index(), b.index());
                }
                DcEdge::VoltageDefined(a, b) => {
                    if !voltage_defined.union(a.index(), b.index()) {
                        return Err(SimError::VoltageLoop {
                            device: device.name().to_string(),
                            a: circuit.node_name(a).to_string(),
                            b: circuit.node_name(b).to_string(),
                        });
                    }
                    connected.union(a.index(), b.index());
                    dc_connected.union(a.index(), b.index());
                }
                DcEdge::Capacitive(a, b) => {
                    connected.union(a.index(), b.index());
                }
            }
        }
    }

    let ground = connected.find(NodeId::GROUND.index());
    let floating: Vec<String> = (1..count)
        .filter(|&i| connected.find(i) != ground)
        .map(|i| circuit.node_name(NodeId::from_index(i)).to_string())
        .collect();
    if !floating.is_empty() {
        return Err(SimError::FloatingNodes { nodes: floating });
    }
    let dc_ground = dc_connected.find(NodeId::GROUND.index());
    Ok((1..count)
        .filter(|&i| dc_connected.find(i) != dc_ground)
        .map(NodeId::from_index)
        .collect())
}
