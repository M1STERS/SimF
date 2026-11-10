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

/// Rejects circuits with nodes that have no DC path to ground, and loops made only of
/// voltage-defining elements.
pub(crate) fn check(circuit: &Circuit) -> Result<(), SimError> {
    let count = circuit.node_count();
    let mut connected = DisjointSets::new(count);
    let mut voltage_defined = DisjointSets::new(count);
    let mut edges = Vec::new();

    for device in circuit.devices() {
        edges.clear();
        device.dc_edges(&mut edges);
        for &edge in &edges {
            match edge {
                DcEdge::Conductive(a, b) => {
                    connected.union(a.index(), b.index());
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
                }
            }
        }
    }

    let ground = connected.find(NodeId::GROUND.index());
    let floating: Vec<String> = (1..count)
        .filter(|&i| connected.find(i) != ground)
        .map(|i| circuit.node_name(NodeId::from_index(i)).to_string())
        .collect();
    if floating.is_empty() {
        Ok(())
    } else {
        Err(SimError::FloatingNodes { nodes: floating })
    }
}
