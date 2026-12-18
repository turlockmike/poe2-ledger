//! Exact Absorbing Markov Chain `(I - Q)` solver and stop-point counterfactual analyzer.
//!
//! Uses pure-Rust dense linear algebra (Gaussian / Gauss-Jordan elimination with partial
//! pivoting) to solve arbitrary crafting state-transition graphs with zero sampling noise:
//!
//! - Fundamental matrix: `N = (I - Q)^(-1)`
//! - Absorption probabilities: `B = N * R`
//! - Expected steps to absorption: `E[steps] = N * 1`
//! - Expected currency cost: `E[cost] = N * c`
//! - Expected terminal payout: `E[payout] = B * v`
//! - Expected net EV: `EV = E[payout] - (base_cost + E[cost])`
//! - Stop-point counterfactuals: exact re-solve converting intermediate state `S` into an
//!   absorbing `STOP@S` state to measure both local and global EV impact of selling early.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

const SINGULAR_TOL: f64 = 1e-12;
const PROB_SUM_TOL: f64 = 1e-5;

/// Errors returned when validating or solving an absorbing [`MarkovChain`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MarkovError {
    EmptyStates,
    DuplicateState(String),
    UnknownStartState(String),
    UnknownTargetState { from: String, target: String },
    InvalidProbability { state: String, value: f64 },
    ProbabilitySumMismatch { state: String, sum: f64 },
    SingularMatrix { column: usize },
    DimensionMismatch { expected: usize, actual: usize },
}

impl fmt::Display for MarkovError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyStates => write!(f, "Markov chain must define at least one state"),
            Self::DuplicateState(s) => write!(f, "duplicate Markov state name '{s}'"),
            Self::UnknownStartState(s) => write!(f, "start state '{s}' not found in Markov chain"),
            Self::UnknownTargetState { from, target } => {
                write!(f, "transition from '{from}' references unknown state '{target}'")
            }
            Self::InvalidProbability { state, value } => {
                write!(f, "state '{state}' has invalid transition probability {value}")
            }
            Self::ProbabilitySumMismatch { state, sum } => {
                write!(
                    f,
                    "state '{state}' transition probabilities sum to {sum:.6}, expected 1.0"
                )
            }
            Self::SingularMatrix { column } => {
                write!(
                    f,
                    "(I - Q) is singular or near-singular at column {column} (non-absorbing cycle)"
                )
            }
            Self::DimensionMismatch { expected, actual } => {
                write!(f, "linear system dimension mismatch: expected {expected}, got {actual}")
            }
        }
    }
}

impl std::error::Error for MarkovError {}

/// One weighted outgoing transition from a transient crafting state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkovTransition {
    pub target: String,
    #[serde(alias = "p")]
    pub probability: f64,
}

impl MarkovTransition {
    pub fn new(target: impl Into<String>, probability: f64) -> Self {
        Self {
            target: target.into(),
            probability,
        }
    }
}

/// A transient state in a crafting Markov chain (an intermediate item state where an action is taken).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkovStateSpec {
    pub name: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub cost: f64,
    #[serde(default, alias = "outcomes")]
    pub transitions: Vec<MarkovTransition>,
    /// Optional resale value if the crafter stops and sells the item at this intermediate state.
    #[serde(default)]
    pub stop_value: Option<f64>,
}

/// A terminal (absorbing) state in a crafting Markov chain (e.g. `HIT`, `BRICK`, `SALVAGE`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AbsorbingStateSpec {
    pub name: String,
    #[serde(default, alias = "value")]
    pub payout: f64,
}

/// Complete absorbing Markov chain crafting recipe definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkovChain {
    #[serde(default)]
    pub name: String,
    pub start_state: String,
    #[serde(default)]
    pub base_cost: f64,
    #[serde(default)]
    pub transient_states: Vec<MarkovStateSpec>,
    #[serde(default)]
    pub absorbing_states: Vec<AbsorbingStateSpec>,
}

impl MarkovChain {
    /// Start building a new absorbing Markov chain.
    pub fn new(name: impl Into<String>, start_state: impl Into<String>, base_cost: f64) -> Self {
        Self {
            name: name.into(),
            start_state: start_state.into(),
            base_cost,
            transient_states: Vec::new(),
            absorbing_states: Vec::new(),
        }
    }

    /// Append a transient crafting state.
    pub fn add_transient(
        mut self,
        name: impl Into<String>,
        action: impl Into<String>,
        cost: f64,
        transitions: Vec<MarkovTransition>,
        stop_value: Option<f64>,
    ) -> Self {
        self.transient_states.push(MarkovStateSpec {
            name: name.into(),
            action: action.into(),
            cost,
            transitions,
            stop_value,
        });
        self
    }

    /// Append an absorbing terminal state with resale payout.
    pub fn add_absorbing(mut self, name: impl Into<String>, payout: f64) -> Self {
        self.absorbing_states.push(AbsorbingStateSpec {
            name: name.into(),
            payout,
        });
        self
    }

    /// Solve the chain exactly, including all configured `stop_value` counterfactuals.
    pub fn solve(&self) -> Result<MarkovSolution, MarkovError> {
        let solved = self.solve_core()?;
        let mut counterfactuals = Vec::new();
        for st in &self.transient_states {
            if let Some(sv) = st.stop_value {
                let cf = self.build_stop_counterfactual(&solved, &st.name, sv)?;
                counterfactuals.push(cf);
            }
        }
        Ok(MarkovSolution {
            name: self.name.clone(),
            start_state: self.start_state.clone(),
            base_cost: self.base_cost,
            expected_steps: solved.expected_steps,
            expected_currency_cost: solved.expected_currency_cost,
            expected_total_cost: solved.expected_total_cost,
            expected_payout: solved.expected_payout,
            expected_net_ev: solved.expected_net_ev,
            roi_pct: solved.roi_pct,
            absorption_probabilities: solved.absorption_probabilities,
            expected_visits: solved.expected_visits,
            state_continue_ev: solved.state_continue_ev,
            state_expected_steps: solved.state_expected_steps,
            stop_counterfactuals: counterfactuals,
        })
    }

    /// Compute an ad-hoc stop-and-sell counterfactual for intermediate state `state` at `sell_value`
    /// without mutating the chain.
    pub fn stop_counterfactual(
        &self,
        state: &str,
        sell_value: f64,
    ) -> Result<StopCounterfactual, MarkovError> {
        let solved = self.solve_core()?;
        self.build_stop_counterfactual(&solved, state, sell_value)
    }

    fn build_stop_counterfactual(
        &self,
        baseline: &CoreSolution,
        state: &str,
        stop_sell_value: f64,
    ) -> Result<StopCounterfactual, MarkovError> {
        let Some(&idx) = baseline.t_idx.get(state) else {
            return Err(MarkovError::UnknownStartState(state.to_string()));
        };
        let expected_visits = baseline.visits_from_start[idx];
        let continue_ev = baseline.cont_ev[idx];
        let local_delta = stop_sell_value - continue_ev;

        let global_ev_if_stop = if state == self.start_state {
            stop_sell_value - self.base_cost
        } else {
            let stop_name = format!("STOP@{state}");
            let mut alt = MarkovChain {
                name: self.name.clone(),
                start_state: self.start_state.clone(),
                base_cost: self.base_cost,
                transient_states: Vec::with_capacity(self.transient_states.len().saturating_sub(1)),
                absorbing_states: self.absorbing_states.clone(),
            };
            alt.absorbing_states.push(AbsorbingStateSpec {
                name: stop_name.clone(),
                payout: stop_sell_value,
            });
            for st in &self.transient_states {
                if st.name == state {
                    continue;
                }
                let remapped = st
                    .transitions
                    .iter()
                    .map(|tr| MarkovTransition {
                        target: if tr.target == state {
                            stop_name.clone()
                        } else {
                            tr.target.clone()
                        },
                        probability: tr.probability,
                    })
                    .collect();
                alt.transient_states.push(MarkovStateSpec {
                    name: st.name.clone(),
                    action: st.action.clone(),
                    cost: st.cost,
                    transitions: remapped,
                    stop_value: None,
                });
            }
            alt.solve_core()?.expected_net_ev
        };

        let global_delta = global_ev_if_stop - baseline.expected_net_ev;
        let recommend_stop = local_delta > 1e-6;
        let recommendation = if recommend_stop {
            "STOP & SELL".to_string()
        } else {
            "CONTINUE".to_string()
        };

        Ok(StopCounterfactual {
            state: state.to_string(),
            expected_visits,
            continue_ev,
            stop_sell_value,
            local_delta,
            global_ev_if_stop,
            global_delta,
            recommend_stop,
            recommendation,
        })
    }

    fn solve_core(&self) -> Result<CoreSolution, MarkovError> {
        if self.transient_states.is_empty() && self.absorbing_states.is_empty() {
            return Err(MarkovError::EmptyStates);
        }

        let mut seen = HashSet::new();
        let mut t_idx: HashMap<String, usize> = HashMap::with_capacity(self.transient_states.len());
        let mut a_idx: HashMap<String, usize> = HashMap::with_capacity(self.absorbing_states.len());

        for (i, st) in self.transient_states.iter().enumerate() {
            if !seen.insert(st.name.clone()) {
                return Err(MarkovError::DuplicateState(st.name.clone()));
            }
            t_idx.insert(st.name.clone(), i);
        }
        for (i, st) in self.absorbing_states.iter().enumerate() {
            if !seen.insert(st.name.clone()) {
                return Err(MarkovError::DuplicateState(st.name.clone()));
            }
            a_idx.insert(st.name.clone(), i);
        }

        // Edge case: start_state is already an absorbing state (0 steps).
        if let Some(&abs_start) = a_idx.get(&self.start_state) {
            let payout = self.absorbing_states[abs_start].payout;
            let net_ev = payout - self.base_cost;
            let roi_pct = if self.base_cost > 1e-12 {
                (net_ev / self.base_cost) * 100.0
            } else {
                0.0
            };
            let mut abs_probs = BTreeMap::new();
            for (k, st) in self.absorbing_states.iter().enumerate() {
                abs_probs.insert(st.name.clone(), if k == abs_start { 1.0 } else { 0.0 });
            }
            let visits_map: BTreeMap<String, f64> = self
                .transient_states
                .iter()
                .map(|st| (st.name.clone(), 0.0))
                .collect();
            return Ok(CoreSolution {
                t_idx,
                visits_from_start: vec![0.0; self.transient_states.len()],
                cont_ev: vec![0.0; self.transient_states.len()],
                expected_steps: 0.0,
                expected_currency_cost: 0.0,
                expected_total_cost: self.base_cost,
                expected_payout: payout,
                expected_net_ev: net_ev,
                roi_pct,
                absorption_probabilities: abs_probs,
                expected_visits: visits_map.clone(),
                state_continue_ev: visits_map.clone(),
                state_expected_steps: visits_map,
            });
        }

        let Some(&s0) = t_idx.get(&self.start_state) else {
            return Err(MarkovError::UnknownStartState(self.start_state.clone()));
        };

        let t = self.transient_states.len();
        let a = self.absorbing_states.len();
        let mut q = vec![vec![0.0_f64; t]; t];
        let mut r = vec![vec![0.0_f64; a]; t];
        let mut costs = vec![0.0_f64; t];

        for (i, st) in self.transient_states.iter().enumerate() {
            costs[i] = st.cost;
            let mut p_sum = 0.0_f64;
            for tr in &st.transitions {
                if !tr.probability.is_finite() || tr.probability < 0.0 {
                    return Err(MarkovError::InvalidProbability {
                        state: st.name.clone(),
                        value: tr.probability,
                    });
                }
                p_sum += tr.probability;
                if let Some(&j) = t_idx.get(&tr.target) {
                    q[i][j] += tr.probability;
                } else if let Some(&k) = a_idx.get(&tr.target) {
                    r[i][k] += tr.probability;
                } else {
                    return Err(MarkovError::UnknownTargetState {
                        from: st.name.clone(),
                        target: tr.target.clone(),
                    });
                }
            }
            if (p_sum - 1.0).abs() > PROB_SUM_TOL {
                return Err(MarkovError::ProbabilitySumMismatch {
                    state: st.name.clone(),
                    sum: p_sum,
                });
            }
        }

        // Compute I - Q and fundamental matrix N = (I - Q)^(-1)
        let mut i_minus_q = vec![vec![0.0_f64; t]; t];
        for i in 0..t {
            for j in 0..t {
                i_minus_q[i][j] = if i == j { 1.0 - q[i][j] } else { -q[i][j] };
            }
        }
        let n_mat = invert_matrix(&i_minus_q)?;

        // Absorption probabilities B = N * R (t x a)
        let b_mat = mat_mul(&n_mat, &r);
        let payouts: Vec<f64> = self.absorbing_states.iter().map(|s| s.payout).collect();

        let exp_costs = mat_vec_mul(&n_mat, &costs);
        let exp_payouts = mat_vec_mul(&b_mat, &payouts);
        let exp_steps: Vec<f64> = n_mat.iter().map(|row| row.iter().sum()).collect();
        let cont_ev: Vec<f64> = (0..t).map(|i| exp_payouts[i] - exp_costs[i]).collect();

        let expected_steps = exp_steps[s0];
        let expected_currency_cost = exp_costs[s0];
        let expected_total_cost = self.base_cost + expected_currency_cost;
        let expected_payout = exp_payouts[s0];
        let expected_net_ev = expected_payout - expected_total_cost;
        let roi_pct = if expected_total_cost > 1e-12 {
            (expected_net_ev / expected_total_cost) * 100.0
        } else {
            0.0
        };

        let mut absorption_probabilities = BTreeMap::new();
        for (k, st) in self.absorbing_states.iter().enumerate() {
            absorption_probabilities.insert(st.name.clone(), b_mat[s0][k]);
        }

        let mut expected_visits = BTreeMap::new();
        let mut state_continue_ev = BTreeMap::new();
        let mut state_expected_steps = BTreeMap::new();
        for (j, st) in self.transient_states.iter().enumerate() {
            expected_visits.insert(st.name.clone(), n_mat[s0][j]);
            state_continue_ev.insert(st.name.clone(), cont_ev[j]);
            state_expected_steps.insert(st.name.clone(), exp_steps[j]);
        }

        Ok(CoreSolution {
            t_idx,
            visits_from_start: n_mat[s0].clone(),
            cont_ev,
            expected_steps,
            expected_currency_cost,
            expected_total_cost,
            expected_payout,
            expected_net_ev,
            roi_pct,
            absorption_probabilities,
            expected_visits,
            state_continue_ev,
            state_expected_steps,
        })
    }
}

struct CoreSolution {
    t_idx: HashMap<String, usize>,
    visits_from_start: Vec<f64>,
    cont_ev: Vec<f64>,
    expected_steps: f64,
    expected_currency_cost: f64,
    expected_total_cost: f64,
    expected_payout: f64,
    expected_net_ev: f64,
    roi_pct: f64,
    absorption_probabilities: BTreeMap<String, f64>,
    expected_visits: BTreeMap<String, f64>,
    state_continue_ev: BTreeMap<String, f64>,
    state_expected_steps: BTreeMap<String, f64>,
}

/// Exact stop-and-sell counterfactual for an intermediate transient state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StopCounterfactual {
    pub state: String,
    pub expected_visits: f64,
    pub continue_ev: f64,
    pub stop_sell_value: f64,
    pub local_delta: f64,
    pub global_ev_if_stop: f64,
    pub global_delta: f64,
    pub recommend_stop: bool,
    pub recommendation: String,
}

/// Complete exact absorbing Markov chain solution (JSON-serializable for CLI & GPUI).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkovSolution {
    pub name: String,
    pub start_state: String,
    pub base_cost: f64,
    pub expected_steps: f64,
    pub expected_currency_cost: f64,
    pub expected_total_cost: f64,
    pub expected_payout: f64,
    pub expected_net_ev: f64,
    pub roi_pct: f64,
    pub absorption_probabilities: BTreeMap<String, f64>,
    pub expected_visits: BTreeMap<String, f64>,
    pub state_continue_ev: BTreeMap<String, f64>,
    pub state_expected_steps: BTreeMap<String, f64>,
    pub stop_counterfactuals: Vec<StopCounterfactual>,
}

/// Pure-Rust dense linear solver for `A * x = b` via Gaussian elimination with partial pivoting.
pub fn solve_linear_system(a: &[Vec<f64>], b: &[f64]) -> Result<Vec<f64>, MarkovError> {
    let n = a.len();
    if b.len() != n {
        return Err(MarkovError::DimensionMismatch {
            expected: n,
            actual: b.len(),
        });
    }
    if n == 0 {
        return Ok(Vec::new());
    }
    for row in a {
        if row.len() != n {
            return Err(MarkovError::DimensionMismatch {
                expected: n,
                actual: row.len(),
            });
        }
    }

    let mut aug: Vec<Vec<f64>> = Vec::with_capacity(n);
    for i in 0..n {
        let mut row = Vec::with_capacity(n + 1);
        row.extend_from_slice(&a[i]);
        row.push(b[i]);
        aug.push(row);
    }

    for col in 0..n {
        let mut pivot_row = col;
        let mut pivot_abs = aug[col][col].abs();
        for (r, row) in aug.iter().enumerate().skip(col + 1) {
            let v = row[col].abs();
            if v > pivot_abs {
                pivot_abs = v;
                pivot_row = r;
            }
        }
        if !pivot_abs.is_finite() || pivot_abs < SINGULAR_TOL {
            return Err(MarkovError::SingularMatrix { column: col });
        }
        if pivot_row != col {
            aug.swap(col, pivot_row);
        }
        let piv = aug[col][col];
        for r in (col + 1)..n {
            let factor = aug[r][col] / piv;
            if factor == 0.0 {
                continue;
            }
            aug[r][col] = 0.0;
            let (head, tail) = aug.split_at_mut(r);
            let piv_row = &head[col];
            let target_row = &mut tail[0];
            for (dst, &src) in target_row[(col + 1)..=n]
                .iter_mut()
                .zip(&piv_row[(col + 1)..=n])
            {
                *dst -= factor * src;
            }
        }
    }

    let mut x = vec![0.0_f64; n];
    for i in (0..n).rev() {
        let mut sum = aug[i][n];
        for j in (i + 1)..n {
            sum -= aug[i][j] * x[j];
        }
        x[i] = sum / aug[i][i];
    }
    Ok(x)
}

/// Pure-Rust square matrix inversion via Gauss-Jordan elimination with partial pivoting.
pub fn invert_matrix(m: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, MarkovError> {
    let n = m.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    for row in m {
        if row.len() != n {
            return Err(MarkovError::DimensionMismatch {
                expected: n,
                actual: row.len(),
            });
        }
    }

    let mut aug = vec![vec![0.0_f64; 2 * n]; n];
    for i in 0..n {
        aug[i][..n].copy_from_slice(&m[i]);
        aug[i][n + i] = 1.0;
    }

    for col in 0..n {
        let mut pivot_row = col;
        let mut pivot_abs = aug[col][col].abs();
        for (r, row) in aug.iter().enumerate().skip(col + 1) {
            let v = row[col].abs();
            if v > pivot_abs {
                pivot_abs = v;
                pivot_row = r;
            }
        }
        if !pivot_abs.is_finite() || pivot_abs < SINGULAR_TOL {
            return Err(MarkovError::SingularMatrix { column: col });
        }
        if pivot_row != col {
            aug.swap(col, pivot_row);
        }

        let piv = aug[col][col];
        for val in &mut aug[col] {
            *val /= piv;
        }

        for r in 0..n {
            if r == col {
                continue;
            }
            let factor = aug[r][col];
            if factor == 0.0 {
                continue;
            }
            let (piv_row, target_row) = if col < r {
                let (head, tail) = aug.split_at_mut(r);
                (&head[col], &mut tail[0])
            } else {
                let (head, tail) = aug.split_at_mut(col);
                (&tail[0], &mut head[r])
            };
            for (dst, &src) in target_row[..(2 * n)].iter_mut().zip(&piv_row[..(2 * n)]) {
                *dst -= factor * src;
            }
        }
    }

    Ok(aug.into_iter().map(|row| row[n..].to_vec()).collect())
}

fn mat_mul(a: &[Vec<f64>], b: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let rows = a.len();
    let inner = b.len();
    let cols = if inner > 0 { b[0].len() } else { 0 };
    let mut out = vec![vec![0.0_f64; cols]; rows];
    for i in 0..rows {
        for p in 0..inner {
            let aip = a[i][p];
            if aip == 0.0 {
                continue;
            }
            for j in 0..cols {
                out[i][j] += aip * b[p][j];
            }
        }
    }
    out
}

fn mat_vec_mul(a: &[Vec<f64>], v: &[f64]) -> Vec<f64> {
    a.iter()
        .map(|row| row.iter().zip(v.iter()).map(|(x, y)| x * y).sum())
        .collect()
}
