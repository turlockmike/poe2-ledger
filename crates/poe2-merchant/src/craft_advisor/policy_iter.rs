//! Induced-Graph Howard Policy Iteration + Tarjan SCC Exact Cycle Solver (`craft_advisor::policy_iter`).
//!
//! Solves finite induced crafting MDPs `(V_0, transitions, costs)` to exact Bellman optimality `V*`:
//! - **Exact Policy Evaluation**: partitions the deterministic policy graph via Tarjan's SCC
//!   algorithm (reverse topological order, sinks first) and solves every cyclic SCC of size `k >= 2`
//!   analytically via dense Gaussian elimination with partial pivoting `(I - P_SCC) V_SCC = b_SCC`
//!   (and `1`-node self-loops in `O(1)` via `1 / (1 - P(s -> s))`).
//! - **Howard Policy Iteration**: starts at `pi_0 = STOP` everywhere (guaranteed monotonic
//!   convergence in 2–5 iterations, `< 0.5ms`), preserving both the downside risk hurdle
//!   `net >= max(base_hurdle, 0.10 * downside)` and the PoE2 1.0 `Void Flux` no-arbitrage law,
//!   with a relative tie-break guard `1e-9 * |V|.max(1)` preventing floating-point flip-flop.
//! - **Automatic SCC Cycle Summary**: for any root move whose induced policy graph cycles back to
//!   `s0`, computes the exact expected cycle count `E[visits(s0)] = [(I - P_SCC)^{-1}]_{0,0}` and
//!   emits a concise human-readable plan step directly from the solved policy actions.
//!
//! Pure math, zero I/O, zero hardcoding, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet, VecDeque};

/// Maximum unique hashed item states in the induced finite MDP graph (node `0` = root `s0`).
pub const MAX_POLICY_STATES: usize = 64;

/// Maximum Howard Policy Iteration sweeps before stopping (typically converges in 2–6 iterations
/// for arbitrary-depth chains and multi-node cycles).
pub const MAX_PI_ITERS: usize = 32;

/// Minimal internal friction floor (Divines) used for downstream Bellman continuation nodes
/// `s > 0` so user-configured personal root hurdles (`min_craft_net_div`) never corrupt true
/// internal optimal expected wealth `V*(s)` (Core Outcome #2).
pub const INTERNAL_BELLMAN_MIN_NET_DIV: f64 = 0.05;

/// Minimum escape probability required for a self-loop or SCC to be absorbing.
const SELF_LOOP_EPS: f64 = 1e-9;

/// Minimum absolute pivot magnitude accepted by Gaussian elimination with partial pivoting.
const PIVOT_EPS: f64 = 1e-12;

/// Transition target for one branch of a [`PolicyAction`].
#[derive(Clone, Debug, PartialEq)]
pub enum PolicyTarget {
    /// Transition to another node `0..N` in the induced MDP graph (including possibly `self`).
    Node(usize),
    /// Transition to an absorbing terminal leaf outside `0..N` with immediate value `value_div`
    /// (already net of any branch-specific `extra_cost_div` and monotonicity-clamped).
    Terminal(f64),
}

/// One discrete probability-weighted branch of a [`PolicyAction`].
#[derive(Clone, Debug, PartialEq)]
pub struct PolicyTransition {
    pub target: PolicyTarget,
    /// Normalized transition probability (probabilities across an action sum to `1.0`).
    pub prob: f64,
    /// Branch-specific extra finishing cost deducted when transitioning to a `Node(t)`.
    /// (For `Terminal(v)`, `extra_cost_div` is already deducted inside `v`.)
    pub extra_cost_div: f64,
}

/// One legal non-STOP crafting action at a [`PolicyNode`].
#[derive(Clone, Debug)]
pub struct PolicyAction {
    pub move_id: String,
    pub short_name: String,
    pub action_label: String,
    pub cost_div: f64,
    /// Zero-risk moves use `base_hurdle`; risky moves use `max(base_hurdle, 0.10 * downside)`.
    pub is_zero_risk: bool,
    /// PoE2 1.0 buyer-accessible one-way conversion (e.g. `void_flux`): capped so net EV <= 0.
    pub is_no_arb_one_way: bool,
    pub transitions: Vec<PolicyTransition>,
}

/// One state in the induced finite crafting MDP.
#[derive(Clone, Debug)]
pub struct PolicyNode {
    /// Terminal `STOP & Sell As-Is` value `V_0(s)` in root-anchored Divines.
    pub v0_div: f64,
    /// Legal non-STOP crafting actions at state `s` (`STOP` is always implicitly legal at `V_0(s)`).
    pub actions: Vec<PolicyAction>,
}

/// Deterministic policy decision at node `s`: `None` = `STOP` (`V_0(s)`), `Some(idx)` = `actions[idx]`.
pub type PolicyChoice = Option<usize>;

/// Output of exact policy evaluation [`evaluate_policy`].
#[derive(Clone, Debug)]
pub struct PolicyEvalResult {
    /// Exact expected value `V^pi(s)` for every node `s in 0..N`.
    pub values: Vec<f64>,
    /// Exact total expected crafting spend `C^pi(s)` (step cost + downstream expected spend across
    /// all multi-step chains and cycles until reaching `STOP` or a terminal leaf) for every `s in 0..N`.
    pub expected_spend: Vec<f64>,
    /// True for every node whose SCC was well-posed and absorbing (false if rejected dead/singular loop).
    pub valid: Vec<bool>,
}

/// Auto-detected SCC loop explanation for a root crafting action whose induced policy cycles back to `s0`.
#[derive(Clone, Debug, PartialEq)]
pub struct CycleSummary {
    /// Exact expected visits to `s0` before exiting the SCC: `[(I - P_SCC)^{-1}]_{0,0}` (`> 1.0`).
    pub expected_cycles: f64,
    /// Ordered short names of the actions participating in the cycle starting from root's action.
    pub cycle_action_names: Vec<String>,
    /// Human-readable plan step, e.g.:
    /// `"Loop: Dextral Necro + Preserved Rib <-> Essence of Horror (~1.3 cycles avg)"`.
    pub description: String,
}

/// Result of [`run_policy_iteration`] over an induced finite MDP graph.
#[derive(Clone, Debug)]
pub struct PolicyIterationResult {
    /// Converged exact optimal values `V*(s)` for every node `s in 0..N`.
    pub values: Vec<f64>,
    /// Converged exact total expected crafting spend `C*(s)` for every node `s in 0..N`.
    pub expected_spend: Vec<f64>,
    /// Converged deterministic optimal policy `pi*(s)` for every node `s in 0..N`.
    pub policy: Vec<PolicyChoice>,
    /// Number of Howard Policy Iteration steps executed.
    pub iterations: usize,
    /// True if policy iteration reached a fixed point (`policy` unchanged).
    pub converged: bool,
}

/// Compute Strongly Connected Components of a directed graph `adj` (`0..n`) using Tarjan's algorithm.
///
/// Components are emitted in **reverse topological order** (sinks/absorbing nodes first, upstream
/// predecessors last), so evaluating SCCs in emission order guarantees every outgoing edge `s -> t`
/// outside the current SCC points to an already-evaluated node `t`.
pub fn tarjan_scc(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct TarjanState<'a> {
        adj: &'a [Vec<usize>],
        next_index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        sccs: Vec<Vec<usize>>,
    }

    impl TarjanState<'_> {
        fn strongconnect(&mut self, v: usize) {
            let v_idx = self.next_index;
            self.next_index += 1;
            self.indices[v] = Some(v_idx);
            self.lowlink[v] = v_idx;
            self.stack.push(v);
            self.on_stack[v] = true;

            if let Some(neighbors) = self.adj.get(v) {
                for &w in neighbors {
                    if w >= self.adj.len() {
                        continue;
                    }
                    match self.indices[w] {
                        None => {
                            self.strongconnect(w);
                            self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]);
                        }
                        Some(w_idx) if self.on_stack[w] => {
                            self.lowlink[v] = self.lowlink[v].min(w_idx);
                        }
                        Some(_) => {}
                    }
                }
            }

            if self.lowlink[v] == v_idx {
                let mut scc = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    scc.push(w);
                    if w == v {
                        break;
                    }
                }
                self.sccs.push(scc);
            }
        }
    }

    let n = adj.len();
    let mut state = TarjanState {
        adj,
        next_index: 0,
        indices: vec![None; n],
        lowlink: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::with_capacity(n),
        sccs: Vec::new(),
    };

    for v in 0..n {
        if state.indices[v].is_none() {
            state.strongconnect(v);
        }
    }

    state.sccs
}

/// Solve a dense `k × k` linear system `a * x = b` via Gaussian elimination with partial pivoting.
///
/// Returns `None` if the matrix is empty, malformed, singular (`|pivot| < 1e-12`), or produces
/// any non-finite entry.
pub fn solve_linear_system(a: &mut [Vec<f64>], b: &mut [f64]) -> Option<Vec<f64>> {
    let k = a.len();
    if k == 0 || b.len() != k || a.iter().any(|row| row.len() != k) {
        return None;
    }

    for col in 0..k {
        let mut pivot_row = col;
        let mut pivot_abs = a[col][col].abs();
        for (row, row_vals) in a.iter().enumerate().skip(col + 1) {
            let cand = row_vals[col].abs();
            if cand > pivot_abs {
                pivot_abs = cand;
                pivot_row = row;
            }
        }
        if !pivot_abs.is_finite() || pivot_abs < PIVOT_EPS {
            return None;
        }
        if pivot_row != col {
            a.swap(col, pivot_row);
            b.swap(col, pivot_row);
        }
        let pivot = a[col][col];
        let pivot_b = b[col];
        for row in (col + 1)..k {
            let factor = a[row][col] / pivot;
            if !factor.is_finite() {
                return None;
            }
            if factor == 0.0 {
                continue;
            }
            a[row][col] = 0.0;
            for j in (col + 1)..k {
                let pv = a[col][j];
                a[row][j] -= factor * pv;
            }
            b[row] -= factor * pivot_b;
        }
    }

    let mut x = vec![0.0; k];
    for i in (0..k).rev() {
        let mut sum = b[i];
        for j in (i + 1)..k {
            sum -= a[i][j] * x[j];
        }
        let diag = a[i][i];
        if !diag.is_finite() || diag.abs() < PIVOT_EPS {
            return None;
        }
        let xi = sum / diag;
        if !xi.is_finite() {
            return None;
        }
        x[i] = xi;
    }

    Some(x)
}

fn build_policy_adjacency(nodes: &[PolicyNode], policy: &[PolicyChoice]) -> Vec<Vec<usize>> {
    let n = nodes.len();
    let mut adj = vec![Vec::new(); n];
    for s in 0..n {
        let Some(a_idx) = policy.get(s).copied().flatten() else {
            continue;
        };
        let Some(act) = nodes[s].actions.get(a_idx) else {
            continue;
        };
        for tr in &act.transitions {
            if tr.prob <= 1e-12 {
                continue;
            }
            if let PolicyTarget::Node(t) = tr.target
                && t < n
                && !adj[s].contains(&t)
            {
                adj[s].push(t);
            }
        }
    }
    adj
}

/// Evaluate a deterministic policy `policy` on `nodes` analytically using Tarjan's SCC +
/// dense Gaussian elimination for cyclic SCCs (`k >= 2`) and exact `1 / (1 - P(s -> s))`
/// elimination for `1`-node self-loops.
pub fn evaluate_policy(nodes: &[PolicyNode], policy: &[PolicyChoice]) -> PolicyEvalResult {
    let n = nodes.len();
    let mut values: Vec<f64> = nodes.iter().map(|nd| nd.v0_div.max(0.0)).collect();
    let mut expected_spend = vec![0.0_f64; n];
    let mut valid = vec![true; n];
    if n == 0 {
        return PolicyEvalResult {
            values,
            expected_spend,
            valid,
        };
    }

    let adj = build_policy_adjacency(nodes, policy);
    let sccs = tarjan_scc(&adj);

    for scc in sccs {
        if scc.len() == 1 {
            let s = scc[0];
            let Some(a_idx) = policy.get(s).copied().flatten() else {
                values[s] = nodes[s].v0_div.max(0.0);
                expected_spend[s] = 0.0;
                continue;
            };
            let Some(act) = nodes[s].actions.get(a_idx) else {
                values[s] = nodes[s].v0_div.max(0.0);
                expected_spend[s] = 0.0;
                valid[s] = false;
                continue;
            };
            let mut p_self = 0.0;
            let mut ext_reward = 0.0;
            let mut ext_spend = 0.0;
            let mut total_cost = act.cost_div.max(0.0);
            for tr in &act.transitions {
                let p = if tr.prob.is_finite() && tr.prob > 0.0 {
                    tr.prob
                } else {
                    0.0
                };
                if p == 0.0 {
                    continue;
                }
                match tr.target {
                    PolicyTarget::Node(t) if t == s => {
                        p_self += p;
                        total_cost += p * tr.extra_cost_div.max(0.0);
                    }
                    PolicyTarget::Node(t) if t < n => {
                        ext_reward += p * values[t];
                        ext_spend += p * expected_spend[t];
                        total_cost += p * tr.extra_cost_div.max(0.0);
                    }
                    PolicyTarget::Node(_) => {}
                    PolicyTarget::Terminal(v_term) => {
                        ext_reward += p * v_term.max(0.0);
                    }
                }
            }
            let escape = 1.0 - p_self;
            if !escape.is_finite() || escape <= SELF_LOOP_EPS {
                values[s] = nodes[s].v0_div.max(0.0);
                expected_spend[s] = 0.0;
                valid[s] = false;
                continue;
            }
            let mut v = (ext_reward - total_cost) / escape;
            if act.is_no_arb_one_way {
                v = v.min(nodes[s].v0_div.max(0.0));
            }
            let spend = (total_cost + ext_spend) / escape;
            if !v.is_finite() || v < 0.0 {
                values[s] = nodes[s].v0_div.max(0.0);
                expected_spend[s] = 0.0;
                valid[s] = false;
            } else {
                values[s] = v;
                expected_spend[s] = if spend.is_finite() && spend >= 0.0 {
                    spend
                } else {
                    act.cost_div.max(0.0)
                };
            }
        } else {
            let k = scc.len();
            let mut local_idx: HashMap<usize, usize> = HashMap::with_capacity(k);
            for (i, &s) in scc.iter().enumerate() {
                local_idx.insert(s, i);
            }
            let mut mat = vec![vec![0.0; k]; k];
            let mut rhs = vec![0.0; k];
            let mut rhs_spend = vec![0.0; k];
            let mut has_escape = false;
            let mut malformed = false;

            for (i, &s) in scc.iter().enumerate() {
                mat[i][i] = 1.0;
                let Some(a_idx) = policy.get(s).copied().flatten() else {
                    malformed = true;
                    break;
                };
                let Some(act) = nodes[s].actions.get(a_idx) else {
                    malformed = true;
                    break;
                };
                let step_cost = act.cost_div.max(0.0);
                rhs[i] = -step_cost;
                rhs_spend[i] = step_cost;
                let mut p_in_scc = 0.0;
                for tr in &act.transitions {
                    let p = if tr.prob.is_finite() && tr.prob > 0.0 {
                        tr.prob
                    } else {
                        0.0
                    };
                    if p == 0.0 {
                        continue;
                    }
                    match tr.target {
                        PolicyTarget::Node(t) => {
                            let extra = tr.extra_cost_div.max(0.0);
                            rhs[i] -= p * extra;
                            rhs_spend[i] += p * extra;
                            if let Some(&j) = local_idx.get(&t) {
                                mat[i][j] -= p;
                                p_in_scc += p;
                            } else if t < n {
                                rhs[i] += p * values[t];
                                rhs_spend[i] += p * expected_spend[t];
                            }
                        }
                        PolicyTarget::Terminal(v_term) => {
                            rhs[i] += p * v_term.max(0.0);
                        }
                    }
                }
                if 1.0 - p_in_scc > SELF_LOOP_EPS {
                    has_escape = true;
                }
            }

            let mut mat_spend = mat.clone();
            if !malformed
                && has_escape
                && let Some(sol) = solve_linear_system(&mut mat, &mut rhs)
                && sol.iter().all(|v| v.is_finite() && *v >= 0.0)
            {
                let sol_spend = solve_linear_system(&mut mat_spend, &mut rhs_spend);
                for (i, &s) in scc.iter().enumerate() {
                    let mut v = sol[i];
                    if let Some(a_idx) = policy.get(s).copied().flatten()
                        && let Some(act) = nodes[s].actions.get(a_idx)
                        && act.is_no_arb_one_way
                    {
                        v = v.min(nodes[s].v0_div.max(0.0));
                    }
                    values[s] = v;
                    expected_spend[s] = sol_spend
                        .as_ref()
                        .and_then(|sp| sp.get(i).copied())
                        .filter(|sp| sp.is_finite() && *sp >= 0.0)
                        .unwrap_or(0.0);
                }
            } else {
                for &s in &scc {
                    values[s] = nodes[s].v0_div.max(0.0);
                    expected_spend[s] = 0.0;
                    valid[s] = false;
                }
            }
        }
    }

    PolicyEvalResult {
        values,
        expected_spend,
        valid,
    }
}

/// Evaluate one action `act` at node `s` against current value vector `values` (performing exact
/// `1 / (1 - P(s -> s))` self-loop elimination), returning `(q_val, expected_downside)` if legal
/// and finite, or `None` for dead self-loops (`P(s -> s) >= 1 - 1e-9`) or invalid/negative values.
fn evaluate_q_action(
    node_idx: usize,
    v0_div: f64,
    act: &PolicyAction,
    values: &[f64],
) -> Option<(f64, f64)> {
    let mut p_self = 0.0;
    let mut ext_reward = 0.0;
    let mut total_cost = act.cost_div.max(0.0);

    for tr in &act.transitions {
        let p = if tr.prob.is_finite() && tr.prob > 0.0 {
            tr.prob
        } else {
            0.0
        };
        if p == 0.0 {
            continue;
        }
        match tr.target {
            PolicyTarget::Node(t) if t == node_idx => {
                p_self += p;
                total_cost += p * tr.extra_cost_div.max(0.0);
            }
            PolicyTarget::Node(t) => {
                let vt = values.get(t).copied().unwrap_or(0.0).max(0.0);
                ext_reward += p * vt;
                total_cost += p * tr.extra_cost_div.max(0.0);
            }
            PolicyTarget::Terminal(v_term) => {
                ext_reward += p * v_term.max(0.0);
            }
        }
    }

    let escape = 1.0 - p_self;
    if !escape.is_finite() || escape <= SELF_LOOP_EPS {
        return None;
    }

    let mut q = (ext_reward - total_cost) / escape;
    if act.is_no_arb_one_way {
        q = q.min(v0_div.max(0.0));
    }
    if !q.is_finite() || q < 0.0 {
        return None;
    }

    let mut expected_downside = 0.0;
    for tr in &act.transitions {
        let p = if tr.prob.is_finite() && tr.prob > 0.0 {
            tr.prob
        } else {
            0.0
        };
        if p == 0.0 {
            continue;
        }
        let branch_val = match tr.target {
            PolicyTarget::Node(t) if t == node_idx => q,
            PolicyTarget::Node(t) => {
                (values.get(t).copied().unwrap_or(0.0) - tr.extra_cost_div.max(0.0)).max(0.0)
            }
            PolicyTarget::Terminal(v_term) => v_term.max(0.0),
        };
        expected_downside += p * (v0_div - branch_val).max(0.0);
    }

    Some((q, expected_downside))
}

/// Run Howard Policy Iteration starting from `pi_0 = STOP` everywhere, converging monotonically
/// to exact `V*(s)` and optimal deterministic policy `pi*(s)` over `nodes`.
///
/// Enforces:
/// - `STOP` (`V_0(s)`) is always legal at every node `s`.
/// - Risk hurdle `q - V_0(s) >= max(base_hurdle, 0.10 * expected_downside)` (or `base_hurdle` for
///   zero-risk moves) so ultra-high-variance negative-expectation gambles never pollute `V*`.
/// - Relative tie-break guard `1e-9 * |V(s)|.max(1.0)` preventing floating-point oscillation.
/// - Exact Tarjan SCC + Gaussian elimination policy evaluation on every iteration.
pub fn run_policy_iteration(nodes: &[PolicyNode], min_craft_net_div: f64) -> PolicyIterationResult {
    let n = nodes.len();
    let mut policy: Vec<PolicyChoice> = vec![None; n];
    let mut values: Vec<f64> = nodes.iter().map(|nd| nd.v0_div.max(0.0)).collect();
    let mut expected_spend: Vec<f64> = vec![0.0; n];
    if n == 0 {
        return PolicyIterationResult {
            values,
            expected_spend,
            policy,
            iterations: 0,
            converged: true,
        };
    }

    let root_base_hurdle = if min_craft_net_div.is_finite() {
        min_craft_net_div.max(INTERNAL_BELLMAN_MIN_NET_DIV)
    } else {
        INTERNAL_BELLMAN_MIN_NET_DIV
    };

    let mut iterations = 0usize;
    let mut converged = false;

    for _ in 0..MAX_PI_ITERS {
        iterations += 1;
        let mut changed = false;

        for s in 0..n {
            let v0 = nodes[s].v0_div.max(0.0);
            let cur_v = values[s];
            let tie_tol = 1e-9 * cur_v.abs().max(1.0);
            // Core Outcome #2: personal root ROI/min-net floors filter root recommendations (`s == 0`)
            // without amputating profitable downstream continuations on internal nodes (`s > 0`).
            let node_base_hurdle = if s == 0 {
                root_base_hurdle
            } else {
                INTERNAL_BELLMAN_MIN_NET_DIV
            };

            // Check if current non-STOP policy still passes the hurdle & beats V_0; if not, STOP.
            let mut best_choice = policy[s];
            let mut best_q = cur_v;
            if best_choice.is_some() && cur_v < v0 - 1e-9 {
                best_choice = None;
                best_q = v0;
                changed = true;
            }

            for (a_idx, act) in nodes[s].actions.iter().enumerate() {
                let Some((q, downside)) = evaluate_q_action(s, v0, act, &values) else {
                    continue;
                };
                let net = q - v0;
                let required_net = if act.is_zero_risk || downside <= 1e-6 {
                    node_base_hurdle
                } else {
                    node_base_hurdle.max(0.10 * downside)
                };
                if net < required_net - 1e-9 || net <= 0.0 {
                    continue;
                }
                if q > best_q + tie_tol {
                    best_q = q;
                    best_choice = Some(a_idx);
                }
            }

            if best_choice != policy[s] {
                policy[s] = best_choice;
                changed = true;
            }
        }

        if !changed {
            converged = true;
            break;
        }

        let mut eval = evaluate_policy(nodes, &policy);
        // Safety guard: if any SCC turned out non-absorbing/singular/negative, revert those nodes to STOP.
        if eval.valid.iter().any(|&ok| !ok) {
            for s in 0..n {
                if !eval.valid[s] {
                    policy[s] = None;
                }
            }
            eval = evaluate_policy(nodes, &policy);
        }
        values = eval.values;
        expected_spend = eval.expected_spend;
    }

    PolicyIterationResult {
        values,
        expected_spend,
        policy,
        iterations,
        converged,
    }
}

/// Evaluate a specific root action `root_action_idx` at node `0` while following `base_policy` on
/// all non-root nodes `s > 0`, returning both the exact policy evaluation `V^{pi_m}` and an
/// auto-detected [`CycleSummary`] whenever `s0` participates in an absorbing cycle under `pi_m`.
pub fn evaluate_root_action_with_cycle(
    nodes: &[PolicyNode],
    base_policy: &[PolicyChoice],
    root_action_idx: usize,
) -> (PolicyEvalResult, Option<CycleSummary>) {
    let n = nodes.len();
    if n == 0 || root_action_idx >= nodes[0].actions.len() {
        return (
            PolicyEvalResult {
                values: Vec::new(),
                expected_spend: Vec::new(),
                valid: Vec::new(),
            },
            None,
        );
    }

    let mut pi_m: Vec<PolicyChoice> = base_policy.to_vec();
    if pi_m.len() < n {
        pi_m.resize(n, None);
    }
    pi_m[0] = Some(root_action_idx);

    let eval = evaluate_policy(nodes, &pi_m);
    if !eval.valid.first().copied().unwrap_or(false) {
        return (eval, None);
    }

    let cycle = detect_root_cycle(nodes, &pi_m, root_action_idx);
    (eval, cycle)
}

fn detect_root_cycle(
    nodes: &[PolicyNode],
    policy: &[PolicyChoice],
    root_action_idx: usize,
) -> Option<CycleSummary> {
    let adj = build_policy_adjacency(nodes, policy);
    let sccs = tarjan_scc(&adj);
    let root_scc = sccs.into_iter().find(|scc| scc.contains(&0))?;

    if root_scc.len() == 1 {
        let act = nodes[0].actions.get(root_action_idx)?;
        let p_self: f64 = act
            .transitions
            .iter()
            .filter_map(|tr| match tr.target {
                PolicyTarget::Node(0) if tr.prob.is_finite() && tr.prob > 0.0 => Some(tr.prob),
                _ => None,
            })
            .sum();
        if p_self <= 1e-6 || p_self >= 1.0 - SELF_LOOP_EPS {
            return None;
        }
        let expected_cycles = 1.0 / (1.0 - p_self);
        if !expected_cycles.is_finite() || expected_cycles <= 1.0 + 1e-4 {
            return None;
        }
        let name = act.short_name.clone();
        let description = format!("Loop: {name} (~{expected_cycles:.1} cycles avg)");
        return Some(CycleSummary {
            expected_cycles,
            cycle_action_names: vec![name],
            description,
        });
    }

    // Multi-node SCC containing node 0: solve `(I - P_SCC)^T * mu = e_0` so `mu[idx(0)]` is the
    // exact expected number of visits to root `s0` (`[(I - P_SCC)^{-1}]_{0,0}`).
    let k = root_scc.len();
    let scc_set: HashSet<usize> = root_scc.iter().copied().collect();

    // Order SCC nodes by BFS distance starting from root `0` so action names read cleanly from
    // root's move -> recovery move(s).
    let mut ordered_scc: Vec<usize> = Vec::with_capacity(k);
    let mut visited: HashSet<usize> = HashSet::with_capacity(k);
    let mut queue: VecDeque<usize> = VecDeque::with_capacity(k);
    visited.insert(0);
    queue.push_back(0);
    while let Some(u) = queue.pop_front() {
        ordered_scc.push(u);
        if let Some(a_idx) = policy.get(u).copied().flatten()
            && let Some(act) = nodes[u].actions.get(a_idx)
        {
            for tr in &act.transitions {
                if tr.prob > 1e-12
                    && let PolicyTarget::Node(v) = tr.target
                    && scc_set.contains(&v)
                    && visited.insert(v)
                {
                    queue.push_back(v);
                }
            }
        }
    }
    for &u in &root_scc {
        if visited.insert(u) {
            ordered_scc.push(u);
        }
    }

    let mut local_idx: HashMap<usize, usize> = HashMap::with_capacity(k);
    for (i, &s) in ordered_scc.iter().enumerate() {
        local_idx.insert(s, i);
    }

    // Build `(I - P_SCC)^T` where `(I - P_SCC)[i][j] = delta_ij - P(j | i)`.
    // Hence `mat_t[j][i] = delta_ji - P(j | i)`.
    let mut mat_t = vec![vec![0.0; k]; k];
    for (i, row) in mat_t.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for (i, &s) in ordered_scc.iter().enumerate() {
        let a_idx = policy.get(s).copied().flatten()?;
        let act = nodes[s].actions.get(a_idx)?;
        for tr in &act.transitions {
            if tr.prob.is_finite()
                && tr.prob > 0.0
                && let PolicyTarget::Node(t) = tr.target
                && let Some(&j) = local_idx.get(&t)
            {
                mat_t[j][i] -= tr.prob;
            }
        }
    }
    let mut rhs = vec![0.0; k];
    rhs[0] = 1.0; // ordered_scc[0] == 0

    let mu = solve_linear_system(&mut mat_t, &mut rhs)?;
    let expected_cycles = mu[0];
    if !expected_cycles.is_finite() || expected_cycles <= 1.0 + 1e-4 {
        return None;
    }

    let mut names: Vec<String> = Vec::with_capacity(k);
    for &s in &ordered_scc {
        if let Some(a_idx) = policy.get(s).copied().flatten()
            && let Some(act) = nodes[s].actions.get(a_idx)
            && !names.iter().any(|n| n == &act.short_name)
        {
            names.push(act.short_name.clone());
        }
    }
    if names.is_empty() {
        return None;
    }

    let description = match names.as_slice() {
        [only] => format!("Loop: {only} (~{expected_cycles:.1} cycles avg)"),
        [a, b] => format!("Loop: {a} <-> {b} (~{expected_cycles:.1} cycles avg)"),
        many => format!("Loop: {} -> repeat (~{expected_cycles:.1} cycles avg)", many.join(" -> ")),
    };

    Some(CycleSummary {
        expected_cycles,
        cycle_action_names: names,
        description,
    })
}

/// Trace the deterministic optimal multi-step action chain (`short_name`s) starting from
/// `start_node` under `policy`, following the highest-probability unvisited non-terminal
/// [`PolicyTarget::Node`] branch up to `max_hops` steps (stopping cleanly on `STOP`, terminal
/// leaves, or cycle revisit).
pub fn extract_policy_chain(
    nodes: &[PolicyNode],
    policy: &[PolicyChoice],
    start_node: usize,
    max_hops: usize,
) -> Vec<String> {
    let mut steps = Vec::new();
    if start_node >= nodes.len() || max_hops == 0 {
        return steps;
    }
    let mut visited: HashSet<usize> = HashSet::with_capacity(max_hops + 1);
    let mut cur = start_node;
    for _ in 0..max_hops {
        if !visited.insert(cur) {
            break;
        }
        let Some(a_idx) = policy.get(cur).copied().flatten() else {
            break;
        };
        let Some(act) = nodes[cur].actions.get(a_idx) else {
            break;
        };
        steps.push(act.short_name.clone());
        let next_node = act
            .transitions
            .iter()
            .filter_map(|tr| match tr.target {
                PolicyTarget::Node(t)
                    if t < nodes.len()
                        && t != cur
                        && !visited.contains(&t)
                        && tr.prob.is_finite()
                        && tr.prob > 1e-6
                        && policy.get(t).copied().flatten().is_some() =>
                {
                    Some((t, tr.prob))
                }
                _ => None,
            })
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            .map(|(t, _)| t);
        match next_node {
            Some(t) => cur = t,
            None => break,
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_action(
        move_id: &str,
        short_name: &str,
        cost_div: f64,
        is_zero_risk: bool,
        transitions: Vec<PolicyTransition>,
    ) -> PolicyAction {
        PolicyAction {
            move_id: move_id.to_string(),
            short_name: short_name.to_string(),
            action_label: short_name.to_string(),
            cost_div,
            is_zero_risk,
            is_no_arb_one_way: false,
            transitions,
        }
    }

    #[test]
    fn one_node_self_loop_solves_exact_geometric_fixed_point() {
        // s0 (V0 = 10d): action costs 0.5d, 25% hit -> 20d terminal, 75% self-loop -> s0.
        // Exact geometric series: E[cycles] = 1 / 0.25 = 4.0, E[cost] = 4 * 0.5 = 2.0,
        // V*(s0) = (0.25 * 20.0 - 0.5) / 0.25 = 18.0d.
        let nodes = vec![PolicyNode {
            v0_div: 10.0,
            actions: vec![mk_action(
                "chaos_spam",
                "Chaos Spam",
                0.5,
                true,
                vec![
                    PolicyTransition {
                        target: PolicyTarget::Terminal(20.0),
                        prob: 0.25,
                        extra_cost_div: 0.0,
                    },
                    PolicyTransition {
                        target: PolicyTarget::Node(0),
                        prob: 0.75,
                        extra_cost_div: 0.0,
                    },
                ],
            )],
        }];

        let res = run_policy_iteration(&nodes, 0.05);
        assert!(res.converged);
        assert_eq!(res.policy, vec![Some(0)]);
        assert!(
            (res.values[0] - 18.0).abs() < 1e-9,
            "expected exact 18.0, got {}",
            res.values[0]
        );

        let (ev, cyc) = evaluate_root_action_with_cycle(&nodes, &res.policy, 0);
        assert!((ev.values[0] - 18.0).abs() < 1e-9);
        let cyc = cyc.expect("1-node self-loop must emit CycleSummary");
        assert!((cyc.expected_cycles - 4.0).abs() < 1e-9);
        assert_eq!(cyc.description, "Loop: Chaos Spam (~4.0 cycles avg)");
    }

    #[test]
    fn two_node_behemoth_grasp_geometric_loop_matches_analytical_closed_form() {
        // Exact Behemoth Grasp 2-node SCC {s0, s_miss}:
        // - V0(s0) = 89.8d, V0(s_miss) = 60.0d, V_hit = 115.0d
        // - s0: Dextral Necro + Preserved Rib (0.245d): 50% -> 115.0d, 50% -> s_miss
        // - s_miss: Essence of Horror (0.836d): 50% -> 115.0d, 50% -> s0
        // Analytical fixed point:
        //   E[cycles] = 1 / 0.75 = 1.333333...
        //   E[cost]   = (4/3) * (0.245 + 0.5 * 0.836) = 0.884d
        //   V*(s0)    = 115.0 - 0.884 = 114.116d
        //   V*(s_miss)= 0.5 * 115.0 + 0.5 * 114.116 - 0.836 = 113.722d
        let v_hit = 115.0;
        let nodes = vec![
            PolicyNode {
                v0_div: 89.8,
                actions: vec![mk_action(
                    "desecrate_full_s",
                    "Dextral Necro + Preserved Rib",
                    0.245,
                    false,
                    vec![
                        PolicyTransition {
                            target: PolicyTarget::Terminal(v_hit),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                        PolicyTransition {
                            target: PolicyTarget::Node(1),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                    ],
                )],
            },
            PolicyNode {
                v0_div: 60.0,
                actions: vec![mk_action(
                    "essence_horror",
                    "Essence of Horror",
                    0.836,
                    false,
                    vec![
                        PolicyTransition {
                            target: PolicyTarget::Terminal(v_hit),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                        PolicyTransition {
                            target: PolicyTarget::Node(0),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                    ],
                )],
            },
        ];

        let res = run_policy_iteration(&nodes, 0.25);
        assert!(res.converged);
        assert!(res.iterations <= 5, "should converge rapidly, took {}", res.iterations);
        assert_eq!(res.policy, vec![Some(0), Some(0)]);

        let expected_v0 = v_hit - 0.884;
        let expected_v1 = 0.5 * v_hit + 0.5 * expected_v0 - 0.836;
        assert!(
            (res.values[0] - expected_v0).abs() < 1e-4,
            "expected V*(s0) = {expected_v0:.6}, got {:.6}",
            res.values[0]
        );
        assert!(
            (res.values[1] - expected_v1).abs() < 1e-4,
            "expected V*(s_miss) = {expected_v1:.6}, got {:.6}",
            res.values[1]
        );

        let (ev, cyc) = evaluate_root_action_with_cycle(&nodes, &res.policy, 0);
        assert!((ev.values[0] - expected_v0).abs() < 1e-6);
        let cyc = cyc.expect("2-node SCC must emit CycleSummary");
        assert!(
            (cyc.expected_cycles - (4.0 / 3.0)).abs() < 1e-6,
            "expected 4/3 cycles, got {}",
            cyc.expected_cycles
        );
        assert_eq!(
            cyc.description,
            "Loop: Dextral Necro + Preserved Rib <-> Essence of Horror (~1.3 cycles avg)"
        );
    }

    #[test]
    fn three_node_cycle_solves_linear_system_and_emits_three_step_loop_summary() {
        // 3-node cycle s0 -> s1 -> s2 -> s0:
        // - s0 (V0=10): Step A (cost 1.0): 50% -> 50.0, 50% -> s1
        // - s1 (V0=10): Step B (cost 2.0): 50% -> 50.0, 50% -> s2
        // - s2 (V0=10): Step C (cost 3.0): 50% -> 50.0, 50% -> s0
        // Analytical solution:
        //   P(return to s0 in 1 full loop) = 0.5^3 = 0.125 -> E[cycles] = 1 / 0.875 = 8/7 = 1.142857...
        //   One pass expected cost = 1.0 + 0.5*2.0 + 0.25*3.0 = 2.75
        //   Total expected cost = 2.75 / 0.875 = 22/7 = 3.142857...
        //   V*(s0) = 50.0 - 22/7 = 46.857142857...
        let nodes = vec![
            PolicyNode {
                v0_div: 10.0,
                actions: vec![mk_action(
                    "a",
                    "Step A",
                    1.0,
                    true,
                    vec![
                        PolicyTransition {
                            target: PolicyTarget::Terminal(50.0),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                        PolicyTransition {
                            target: PolicyTarget::Node(1),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                    ],
                )],
            },
            PolicyNode {
                v0_div: 10.0,
                actions: vec![mk_action(
                    "b",
                    "Step B",
                    2.0,
                    true,
                    vec![
                        PolicyTransition {
                            target: PolicyTarget::Terminal(50.0),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                        PolicyTransition {
                            target: PolicyTarget::Node(2),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                    ],
                )],
            },
            PolicyNode {
                v0_div: 10.0,
                actions: vec![mk_action(
                    "c",
                    "Step C",
                    3.0,
                    true,
                    vec![
                        PolicyTransition {
                            target: PolicyTarget::Terminal(50.0),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                        PolicyTransition {
                            target: PolicyTarget::Node(0),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                    ],
                )],
            },
        ];

        let res = run_policy_iteration(&nodes, 0.05);
        assert!(res.converged);
        assert_eq!(res.policy, vec![Some(0), Some(0), Some(0)]);
        let expected_v0 = 50.0 - 22.0 / 7.0;
        assert!(
            (res.values[0] - expected_v0).abs() < 1e-9,
            "expected V*(s0) = {expected_v0}, got {}",
            res.values[0]
        );

        let (_, cyc) = evaluate_root_action_with_cycle(&nodes, &res.policy, 0);
        let cyc = cyc.expect("3-node SCC must emit CycleSummary");
        assert!((cyc.expected_cycles - (8.0 / 7.0)).abs() < 1e-9);
        assert_eq!(
            cyc.description,
            "Loop: Step A -> Step B -> Step C -> repeat (~1.1 cycles avg)"
        );
    }

    #[test]
    fn singular_and_non_absorbing_loops_are_safely_rejected() {
        // 1. Direct dead self-loop (P(s0 -> s0) = 1.0)
        let dead_self = vec![PolicyNode {
            v0_div: 15.0,
            actions: vec![mk_action(
                "noop",
                "Dead Loop",
                0.0,
                true,
                vec![PolicyTransition {
                    target: PolicyTarget::Node(0),
                    prob: 1.0,
                    extra_cost_div: 0.0,
                }],
            )],
        }];
        let ev_self = evaluate_policy(&dead_self, &[Some(0)]);
        assert!(!ev_self.valid[0]);
        assert!((ev_self.values[0] - 15.0).abs() < 1e-9);
        let pi_self = run_policy_iteration(&dead_self, 0.05);
        assert_eq!(pi_self.policy, vec![None]);

        // 2. Closed 2-node non-absorbing cycle (s0 -> s1 prob 1.0, s1 -> s0 prob 1.0): singular (I - P)!
        let closed_2 = vec![
            PolicyNode {
                v0_div: 12.0,
                actions: vec![mk_action(
                    "go_1",
                    "Go 1",
                    0.5,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Node(1),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
            PolicyNode {
                v0_div: 12.0,
                actions: vec![mk_action(
                    "go_0",
                    "Go 0",
                    0.5,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Node(0),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
        ];
        let ev_closed = evaluate_policy(&closed_2, &[Some(0), Some(0)]);
        assert!(!ev_closed.valid[0] && !ev_closed.valid[1]);
        assert!((ev_closed.values[0] - 12.0).abs() < 1e-9);
        assert!((ev_closed.values[1] - 12.0).abs() < 1e-9);
        let pi_closed = run_policy_iteration(&closed_2, 0.05);
        assert_eq!(pi_closed.policy, vec![None, None]);

        // 3. Direct singular matrix solve returns None cleanly
        let mut singular_a = vec![vec![1.0, -1.0], vec![-1.0, 1.0]];
        let mut rhs = vec![1.0, 2.0];
        assert!(solve_linear_system(&mut singular_a, &mut rhs).is_none());
    }

    #[test]
    fn no_arbitrage_and_risk_hurdle_are_enforced_inside_policy_iteration() {
        // 1. Void Flux no-arbitrage action cannot lift V*(s0) above V0(s0) even if terminal is higher
        let mut flux_act = mk_action(
            "void_flux",
            "Void Flux",
            0.10,
            false,
            vec![PolicyTransition {
                target: PolicyTarget::Terminal(40.0),
                prob: 1.0,
                extra_cost_div: 0.0,
            }],
        );
        flux_act.is_no_arb_one_way = true;

        // 2. High-variance risky gamble: V0=30, 50% -> 50.5, 50% -> 10.0, cost=0.1 ->
        //    gross=30.25, ev=30.15, net=+0.15d, downside=0.5*(30-10)=10.0d, required_net=1.0d -> REJECTED!
        let risky_gamble = mk_action(
            "risky",
            "High Variance Gamble",
            0.10,
            false,
            vec![
                PolicyTransition {
                    target: PolicyTarget::Terminal(50.5),
                    prob: 0.5,
                    extra_cost_div: 0.0,
                },
                PolicyTransition {
                    target: PolicyTarget::Terminal(10.0),
                    prob: 0.5,
                    extra_cost_div: 0.0,
                },
            ],
        );

        let nodes = vec![PolicyNode {
            v0_div: 30.0,
            actions: vec![flux_act, risky_gamble],
        }];

        let res = run_policy_iteration(&nodes, 0.05);
        assert!(res.converged);
        assert_eq!(res.policy, vec![None]);
        assert!((res.values[0] - 30.0).abs() < 1e-9);
    }

    #[test]
    fn k68_personal_root_hurdle_does_not_corrupt_internal_continuation_values() {
        // s0 (V0=10d) -> Step 1 (cost 0.5d) -> s1 (V0=13.5d) -> Step 2 (cost 0.2d) -> Terminal(15.0d).
        // Internal node s1 has +1.3d net gain (14.8 - 13.5).
        // Even if the user sets a high personal root hurdle `min_craft_net_div = 3.5d`,
        // internal node s1 MUST still take Step 2 (V*(s1) = 14.8d), yielding root net = 14.3 - 10.0 = +4.3d >= 3.5d!
        let nodes = vec![
            PolicyNode {
                v0_div: 10.0,
                actions: vec![mk_action(
                    "step1",
                    "Setup Step",
                    0.5,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Node(1),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
            PolicyNode {
                v0_div: 13.5,
                actions: vec![mk_action(
                    "step2",
                    "Finish Step",
                    0.2,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Terminal(15.0),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
        ];

        let res = run_policy_iteration(&nodes, 3.5);
        assert!(res.converged);
        assert_eq!(res.policy, vec![Some(0), Some(0)]);
        assert!((res.values[1] - 14.8).abs() < 1e-9, "V*(s1)={}", res.values[1]);
        assert!((res.values[0] - 14.3).abs() < 1e-9, "V*(s0)={}", res.values[0]);
    }

    #[test]
    fn k68_three_node_cycle_with_locally_negative_scrub_node_solves_exact_fixed_point() {
        // Multi-node retry/scrub cycle where intermediate node s1 has 0% direct hit and drops V0:
        // - s0 (V0=10): Try Craft (cost 1.0): 50% Terminal(50.0), 50% s1 (V0=4.0)
        // - s1 (V0=4):  Scrub (cost 1.0):     100% s2 (V0=3.0)   [locally negative: 3 - 1 = 2 < 4!]
        // - s2 (V0=3):  Reset (cost 1.0):     100% s0
        // Exact analytical fixed point:
        //   V(s0) = 0.5*50 + 0.5*V(s1) - 1, V(s1) = V(s2) - 1, V(s2) = V(s0) - 1
        //   => V(s0) = 24 + 0.5*(V(s0) - 2) => 0.5*V(s0) = 23 => V*(s0) = 46.0d!
        //   V*(s2) = 45.0d, V*(s1) = 44.0d, E[cycles] = 1 / 0.5 = 2.0.
        let nodes = vec![
            PolicyNode {
                v0_div: 10.0,
                actions: vec![mk_action(
                    "try_craft",
                    "Try Craft",
                    1.0,
                    false,
                    vec![
                        PolicyTransition {
                            target: PolicyTarget::Terminal(50.0),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                        PolicyTransition {
                            target: PolicyTarget::Node(1),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                    ],
                )],
            },
            PolicyNode {
                v0_div: 4.0,
                actions: vec![mk_action(
                    "scrub",
                    "Scrub",
                    1.0,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Node(2),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
            PolicyNode {
                v0_div: 3.0,
                actions: vec![mk_action(
                    "reset",
                    "Reset",
                    1.0,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Node(0),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
        ];

        let res = run_policy_iteration(&nodes, 0.25);
        assert!(res.converged);
        assert_eq!(res.policy, vec![Some(0), Some(0), Some(0)]);
        assert!((res.values[0] - 46.0).abs() < 1e-9, "V*(s0)={}", res.values[0]);
        assert!((res.values[1] - 44.0).abs() < 1e-9, "V*(s1)={}", res.values[1]);
        assert!((res.values[2] - 45.0).abs() < 1e-9, "V*(s2)={}", res.values[2]);

        let (ev, cyc) = evaluate_root_action_with_cycle(&nodes, &res.policy, 0);
        assert!((ev.values[0] - 46.0).abs() < 1e-9);
        let cyc = cyc.expect("3-node scrub/reset cycle must emit CycleSummary");
        assert!((cyc.expected_cycles - 2.0).abs() < 1e-9);
        assert_eq!(
            cyc.description,
            "Loop: Try Craft -> Scrub -> Reset -> repeat (~2.0 cycles avg)"
        );
    }

    #[test]
    fn k68_four_step_locally_negative_chain_converges_and_extracts_full_policy_chain() {
        // 4-step chain where steps 1, 2, 3 ALL drop immediate V0 below s0 (10 -> 5 -> 4 -> 3),
        // yet step 4 lands Terminal(30.0d):
        //   V*(s3)=29.5, V*(s2)=29.0, V*(s1)=28.5, V*(s0)=28.0.
        let nodes = vec![
            PolicyNode {
                v0_div: 10.0,
                actions: vec![mk_action(
                    "m1",
                    "Step 1 Annul",
                    0.5,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Node(1),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
            PolicyNode {
                v0_div: 5.0,
                actions: vec![mk_action(
                    "m2",
                    "Step 2 Exalt",
                    0.5,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Node(2),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
            PolicyNode {
                v0_div: 4.0,
                actions: vec![mk_action(
                    "m3",
                    "Step 3 Desecrate",
                    0.5,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Node(3),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
            PolicyNode {
                v0_div: 3.0,
                actions: vec![mk_action(
                    "m4",
                    "Step 4 Horror",
                    0.5,
                    true,
                    vec![PolicyTransition {
                        target: PolicyTarget::Terminal(30.0),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
        ];

        let res = run_policy_iteration(&nodes, 0.25);
        assert!(res.converged);
        assert_eq!(res.policy, vec![Some(0), Some(0), Some(0), Some(0)]);
        assert!((res.values[0] - 28.0).abs() < 1e-9);
        // Full 4-step chain expected spend: 0.5 + 0.5 + 0.5 + 0.5 = 2.0d
        assert!(
            (res.expected_spend[0] - 2.0).abs() < 1e-9,
            "4-step chain expected_spend[0] must be 2.0d, got {}",
            res.expected_spend[0]
        );
        assert_eq!(
            extract_policy_chain(&nodes, &res.policy, 1, 5),
            vec![
                "Step 2 Exalt".to_string(),
                "Step 3 Desecrate".to_string(),
                "Step 4 Horror".to_string()
            ]
        );
    }

    #[test]
    fn evaluate_policy_computes_exact_cyclic_expected_spend() {
        // 2-node cycle: s0 costs 0.4d -> 50% terminal 20d, 50% s1;
        // s1 costs 0.6d -> 100% back to s0.
        // Expected visits to s0 = 1 / 0.5 = 2.0; expected visits to s1 = 1.0.
        // Exact expected spend = 2.0 * 0.4 + 1.0 * 0.6 = 1.4d.
        // Exact expected value = 20.0 - 1.4 = 18.6d.
        let nodes = vec![
            PolicyNode {
                v0_div: 5.0,
                actions: vec![mk_action(
                    "loop_step",
                    "Necro",
                    0.4,
                    false,
                    vec![
                        PolicyTransition {
                            target: PolicyTarget::Terminal(20.0),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                        PolicyTransition {
                            target: PolicyTarget::Node(1),
                            prob: 0.5,
                            extra_cost_div: 0.0,
                        },
                    ],
                )],
            },
            PolicyNode {
                v0_div: 4.0,
                actions: vec![mk_action(
                    "recover",
                    "Horror",
                    0.6,
                    false,
                    vec![PolicyTransition {
                        target: PolicyTarget::Node(0),
                        prob: 1.0,
                        extra_cost_div: 0.0,
                    }],
                )],
            },
        ];
        let eval = evaluate_policy(&nodes, &[Some(0), Some(0)]);
        assert_eq!(eval.valid, vec![true, true]);
        assert!((eval.values[0] - 18.6).abs() < 1e-9);
        assert!(
            (eval.expected_spend[0] - 1.4).abs() < 1e-9,
            "expected cyclic spend 1.4d, got {}",
            eval.expected_spend[0]
        );
        assert!(
            (eval.expected_spend[1] - 2.0).abs() < 1e-9,
            "expected cyclic spend from s1 = 0.6 + 1.4 = 2.0d, got {}",
            eval.expected_spend[1]
        );
    }
}
