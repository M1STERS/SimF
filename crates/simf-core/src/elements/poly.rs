use super::{VoltageBranch, finite};
use crate::{
    AcContext, AcSolution, Complex64, DcEdge, Device, LoadContext, NodeId, SetupContext, SimError,
    Slot, Stamper,
};

/// What a [`PolySource`] produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolyOutput {
    /// A voltage `V(p) - V(n)` (SPICE's `E` and `H` with `POLY`).
    Voltage,
    /// A current from `p`, through the source, to `n` (`G` and `F` with `POLY`).
    Current,
}

/// The variables of a [`PolySource`].
#[derive(Debug, Clone, PartialEq)]
pub enum PolyInputs {
    /// Voltages between pairs of nodes, `V(cp) - V(cn)`.
    Voltages(Vec<(NodeId, NodeId)>),
    /// Currents through the named voltage sources.
    Currents(Vec<String>),
}

impl PolyInputs {
    fn len(&self) -> usize {
        match self {
            Self::Voltages(pairs) => pairs.len(),
            Self::Currents(names) => names.len(),
        }
    }
}

/// One term of the polynomial: a coefficient times a product of inputs.
#[derive(Debug, Clone, PartialEq)]
struct Term {
    coefficient: f64,
    /// The inputs multiplied together, by index, in non-decreasing order. Empty for the
    /// constant term; an input appears once per power.
    inputs: Vec<usize>,
}

/// The inputs of the `k`-th term of a polynomial in `dimension` variables, in the order
/// SPICE2 defines for `POLY`: by degree, and within a degree the products in dictionary
/// order. For two inputs `a` and `b`: 1, a, b, a², ab, b², a³, a²b, ab², b³...
fn monomials(dimension: usize) -> impl Iterator<Item = Vec<usize>> {
    let mut next = Some(Vec::new());
    std::iter::from_fn(move || {
        let current = next.take()?;
        // The next product of the same degree: raise the last index that can still be
        // raised, and reset the ones after it to the same value.
        let mut following = current.clone();
        match following.iter().rposition(|&i| i + 1 < dimension) {
            Some(at) => {
                let index = following[at] + 1;
                following[at..].fill(index);
            }
            // None left: the first product of the next degree.
            None => following = vec![0; current.len() + 1],
        }
        next = Some(following);
        Some(current)
    })
}

/// A source whose value is a polynomial of several voltages or currents: SPICE2's
/// `POLY(n)` form of the controlled sources `E`, `G`, `F` and `H`.
///
/// It is linear (and costs nothing extra) when no term is above first order, which is
/// how op-amp macromodels use it to sum several signals.
#[derive(Debug, Clone)]
pub struct PolySource {
    name: String,
    p: NodeId,
    n: NodeId,
    output: PolyOutput,
    inputs: PolyInputs,
    terms: Vec<Term>,
    nonlinear: bool,
    branch: VoltageBranch,
    /// Rows of the controlling branch currents, for [`PolyInputs::Currents`].
    control_rows: Vec<usize>,
    /// Matrix entries: the slot, the input whose slope goes there, and its sign.
    entries: Vec<(Slot, usize, f64)>,
    /// The input values the polynomial is linearized around.
    at: Vec<f64>,
}

impl PolySource {
    /// Creates a polynomial source between `p` and `n`. `coefficients` are in SPICE2's
    /// order: the constant, the first-order terms, then the products of each higher
    /// degree in dictionary order.
    pub fn new(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        output: PolyOutput,
        inputs: PolyInputs,
        coefficients: &[f64],
    ) -> Result<Self, SimError> {
        let name = name.into();
        let dimension = inputs.len();
        if dimension == 0 {
            return Err(SimError::InvalidParameter {
                device: name,
                reason: "a polynomial source needs at least one input".into(),
            });
        }
        let mut terms = Vec::new();
        for (&coefficient, inputs) in coefficients.iter().zip(monomials(dimension)) {
            finite(&name, "polynomial coefficient", coefficient)?;
            if coefficient != 0.0 {
                terms.push(Term {
                    coefficient,
                    inputs,
                });
            }
        }
        Ok(Self {
            nonlinear: terms.iter().any(|t| t.inputs.len() > 1),
            name,
            p,
            n,
            output,
            terms,
            branch: VoltageBranch::UNSET,
            control_rows: Vec::new(),
            entries: Vec::new(),
            at: vec![0.0; dimension],
            inputs,
        })
    }

    /// The input values at the iterate `ctx.x`.
    fn read_inputs(&self, ctx: &LoadContext<'_>, out: &mut [f64]) {
        match &self.inputs {
            PolyInputs::Voltages(pairs) => {
                for (value, &(cp, cn)) in out.iter_mut().zip(pairs) {
                    *value = ctx.x.voltage(cp) - ctx.x.voltage(cn);
                }
            }
            PolyInputs::Currents(_) => {
                for (value, &row) in out.iter_mut().zip(&self.control_rows) {
                    *value = ctx.x.unknown(row);
                }
            }
        }
    }

    /// The polynomial's value at `x`, adding its slopes to `slopes`.
    fn evaluate(&self, x: &[f64], slopes: &mut [f64]) -> f64 {
        let mut value = 0.0;
        for term in &self.terms {
            value += term.coefficient * term.inputs.iter().map(|&i| x[i]).product::<f64>();
            // The derivative of a product: leave out one factor at a time.
            for (skip, &input) in term.inputs.iter().enumerate() {
                let others: f64 = term
                    .inputs
                    .iter()
                    .enumerate()
                    .filter(|&(k, _)| k != skip)
                    .map(|(_, &i)| x[i])
                    .product();
                slopes[input] += term.coefficient * others;
            }
        }
        value
    }

    fn value(&self, ctx: &LoadContext<'_>) -> f64 {
        let mut x = vec![0.0; self.at.len()];
        self.read_inputs(ctx, &mut x);
        self.evaluate(&x, &mut vec![0.0; x.len()])
    }
}

impl Device for PolySource {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        if self.output == PolyOutput::Voltage {
            out.push(DcEdge::VoltageDefined(self.p, self.n));
        }
    }

    fn branch_count(&self) -> usize {
        usize::from(self.output == PolyOutput::Voltage)
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        // The columns each input is read from, with their signs.
        let columns: Vec<Vec<(Option<usize>, f64)>> = match &self.inputs {
            PolyInputs::Voltages(pairs) => pairs
                .iter()
                .map(|&(cp, cn)| vec![(cp.row(), 1.0), (cn.row(), -1.0)])
                .collect(),
            PolyInputs::Currents(names) => {
                self.control_rows = names
                    .iter()
                    .map(|control| {
                        ctx.branch_of(control)
                            .ok_or_else(|| SimError::InvalidControl {
                                device: self.name.clone(),
                                control: control.clone(),
                            })
                    })
                    .collect::<Result<_, _>>()?;
                self.control_rows
                    .iter()
                    .map(|&row| vec![(Some(row), 1.0)])
                    .collect()
            }
        };
        // The rows the value goes into: the branch equation `V(p) - V(n) - f = 0`, or
        // the current `f` leaving `p` and entering `n`.
        let rows: Vec<(Option<usize>, f64)> = match self.output {
            PolyOutput::Voltage => {
                self.branch = VoltageBranch::setup(ctx, self.p, self.n);
                vec![(Some(self.branch.k), -1.0)]
            }
            PolyOutput::Current => {
                // Its inputs may all be ground: then it reserves no entry there.
                ctx.uses(self.p.row());
                ctx.uses(self.n.row());
                vec![(self.p.row(), 1.0), (self.n.row(), -1.0)]
            }
        };
        self.entries.clear();
        for (input, columns) in columns.iter().enumerate() {
            for &(column, column_sign) in columns {
                for &(row, row_sign) in &rows {
                    self.entries
                        .push((ctx.slot(row, column), input, row_sign * column_sign));
                }
            }
        }
        Ok(())
    }

    fn is_nonlinear(&self) -> bool {
        self.nonlinear
    }

    fn linearize(&mut self, ctx: &LoadContext<'_>) -> bool {
        if self.nonlinear {
            let mut at = std::mem::take(&mut self.at);
            self.read_inputs(ctx, &mut at);
            self.at = at;
        }
        false
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, _ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        // f(x) ≈ f(x*) + Σ slope_j · (x_j - x_j*). A linear polynomial is exact for any
        // x*, so it stays at zero.
        let mut slopes = vec![0.0; self.at.len()];
        let value = self.evaluate(&self.at, &mut slopes);
        let constant = value - slopes.iter().zip(&self.at).map(|(g, x)| g * x).sum::<f64>();
        for &(slot, input, sign) in &self.entries {
            s.add(slot, sign * slopes[input]);
        }
        match self.output {
            PolyOutput::Voltage => {
                self.branch.stamp(s);
                s.add_rhs(Some(self.branch.k), constant);
            }
            PolyOutput::Current => {
                s.add_rhs(self.p.row(), -constant);
                s.add_rhs(self.n.row(), constant);
            }
        }
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(match self.output {
            PolyOutput::Voltage => ctx.x.unknown(self.branch.k),
            PolyOutput::Current => self.value(ctx),
        });
    }

    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        out.push(match self.output {
            PolyOutput::Voltage => x.unknown(self.branch.k),
            PolyOutput::Current => {
                // The small-signal current: the slopes at the operating point times the
                // phasors of the inputs.
                let mut slopes = vec![0.0; self.at.len()];
                self.evaluate(&self.at, &mut slopes);
                let input = |k: usize| match &self.inputs {
                    PolyInputs::Voltages(pairs) => x.voltage(pairs[k].0) - x.voltage(pairs[k].1),
                    PolyInputs::Currents(_) => x.unknown(self.control_rows[k]),
                };
                slopes
                    .iter()
                    .enumerate()
                    .map(|(k, &slope)| input(k) * slope)
                    .sum()
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monomials_follow_the_spice2_order() {
        let first = |dimension, count| monomials(dimension).take(count).collect::<Vec<_>>();
        assert_eq!(
            first(1, 4),
            vec![vec![], vec![0], vec![0, 0], vec![0, 0, 0]]
        );
        // 1, a, b, a², ab, b², a³, a²b, ab², b³
        assert_eq!(
            first(2, 10),
            vec![
                vec![],
                vec![0],
                vec![1],
                vec![0, 0],
                vec![0, 1],
                vec![1, 1],
                vec![0, 0, 0],
                vec![0, 0, 1],
                vec![0, 1, 1],
                vec![1, 1, 1],
            ]
        );
        // 1, a, b, c, a², ab, ac, b², bc, c², a³, a²b, a²c, ab², abc...
        assert_eq!(
            first(3, 15)[4..],
            [
                vec![0, 0],
                vec![0, 1],
                vec![0, 2],
                vec![1, 1],
                vec![1, 2],
                vec![2, 2],
                vec![0, 0, 0],
                vec![0, 0, 1],
                vec![0, 0, 2],
                vec![0, 1, 1],
                vec![0, 1, 2],
            ]
        );
    }

    #[test]
    fn value_and_slopes() {
        let ground = NodeId::GROUND;
        // 1 + 2a + 3b + 4a² + 5ab + 6b² + 7a³
        let source = PolySource::new(
            "E1",
            (ground, ground),
            PolyOutput::Voltage,
            PolyInputs::Voltages(vec![(ground, ground); 2]),
            &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
        )
        .unwrap();
        assert!(source.is_nonlinear());
        let (a, b) = (0.5, -2.0);
        let mut slopes = [0.0; 2];
        let value = source.evaluate(&[a, b], &mut slopes);
        let expected =
            1.0 + 2.0 * a + 3.0 * b + 4.0 * a * a + 5.0 * a * b + 6.0 * b * b + 7.0 * a * a * a;
        assert!((value - expected).abs() < 1e-12);
        assert!((slopes[0] - (2.0 + 8.0 * a + 5.0 * b + 21.0 * a * a)).abs() < 1e-12);
        assert!((slopes[1] - (3.0 + 5.0 * a + 12.0 * b)).abs() < 1e-12);
    }

    #[test]
    fn first_order_polynomials_are_linear() {
        let ground = NodeId::GROUND;
        let source = |coefficients: &[f64]| {
            PolySource::new(
                "G1",
                (ground, ground),
                PolyOutput::Current,
                PolyInputs::Voltages(vec![(ground, ground); 2]),
                coefficients,
            )
            .unwrap()
        };
        assert!(!source(&[1.0, 0.5, 0.5]).is_nonlinear());
        // A higher-order term that is zero does not make it nonlinear.
        assert!(!source(&[1.0, 0.5, 0.5, 0.0, 0.0]).is_nonlinear());
        assert!(source(&[1.0, 0.5, 0.5, 0.0, 1.0]).is_nonlinear());
    }
}
