# Core Outcomes & Hard Invariants (North Star)

This document defines the canonical success criteria for the Path of Exile 2 crafting simulator, item valuator, and craft advisor (`poe2-ledger`, `poe2-craftsim`, and companion tools). Every Red Critic audit, autonomous improvement beat, model tuning run, and architecture review must evaluate changes against these outcomes in strict priority order.

---

## Core Outcomes (Strict Priority Order)

### Outcome 1 — Exact Game-Reality Simulation Fidelity (Prerequisite #1)
Given any item, the simulation engine must accurately model how Path of Exile 2 actually works in reality:
- **Exact legality:** Which orbs, currencies, omens, essences, alloys, forgemarks, bloodvials, bones, and catalysts can legally be applied in the current item state, and how they can be combined or ordered (e.g. stacking multiple unrevealed Forgemarks + at most one Bloodmark before a single Reveal; pre-Breach unrevealed marks; full-side omen-free Essences and Necromancy; exact `Fracturing Orb` mod-count gates).
- **Exact transition mechanics & probabilities:** Exact modifier pools, family mutual exclusion, `ilvl` / `min_ilvl` Family Retention rules, without-replacement Well of Souls / Lord Omen draws, and exact integer-floor scaling (`floor(val * (1 + Q/100))`), derived directly from authoritative game data (`poe2db_1_0.json`, `base_items_1_0.json`, client `.datc64`) and verified in-game mechanics.
- **Why this is #1:** Without an accurate simulation of how the game actually works, profit and expected-value numbers are meaningless.

### Outcome 2 — Market-Calibrated Valuation & Arbitrary-Depth Multi-Step / Cyclic Craft Search
1. **Strong Market-Calibrated Item Valuation:** Given any item state, produce an accurate, market-calibrated estimated value grounded in real market data (live listings, completed sales, and zero-leakage out-of-sample CV), free of hardcoded slot/mod lists or confounded metadata leaks.
2. **Optimal Multi-Step & Loop-Aware Craft Valuation:** Combining only the exact game rules (Outcome 1) and market-calibrated valuations (Outcome 2.1), search over whatever crafting depth and crafting loops exist (multi-step 10+ step craft sequences, retry/reset cycles, Annul/Chaos/Desecrate/Essence loops) to compute the true expected value of crafting from the current item state and identify the optimal action:
   - The choice of search algorithm (absorbing Markov chains, exact DP, Bellman/MDP, bounded lookahead, etc.) is an implementation detail — what matters is that it can handle multi-step chains and loops without being blind to downstream continuations.
   - **Locally unprofitable intermediate steps:** If a single intermediate step has negative 1-step EV on its own, but unlocks subsequent steps that make the full multi-step sequence net-positive, the solver must evaluate the full continuation value and recognize the whole sequence as profitable.
   - **Personal risk/ROI thresholds are user preferences, not the core objective:** Filters such as a `50%` ROI floor or minimum net profit are configurable user preferences layered on top of the solver; the core system's job is always to produce the most accurate predicted expected value per step and across the full craft tree.

### Outcome 3 — Snappy Real-Time Latency
The live advisor must stay fast enough for interactive in-game use:
- **Target:** `< 100 ms` per item solve.
- **Acceptable ceiling:** `<= 200 ms` per item solve.

---

## Hard Invariants

1. **Zero Hardcoding (Pure Game Rules & Data-Driven Computation):** Never hardcode per-slot mod lists, preferred mod substrings, stat-threshold keeper lists, slot-specific shortcuts, or guessed hit-rate heuristics. Every pool, constraint, and probability must emerge from game rules and authoritative data, and every value curve must emerge from market data.
2. **Zero Silent Rule Violations or Unverified Mechanics:** Every legality gate and probability transition must match verified PoE2 1.0+ in-game rules (see `docs/POE2_1_0_CRAFTING_MECHANICS.md`), with explicit regression tests for every edge case.
3. **Zero Data Leakage & Empirical Discipline:** Every valuation or model change must be evaluated on reproducible zero-leakage out-of-sample CV (`pcb model eval`) before and after, one change at a time.
4. **Passive Operation & Public-Repo Hygiene:** Never inject gameplay automation (outside the single documented `F5` `/hideout` policy guard), never read game memory, and keep personal paths, account names, cookies, and LAN details strictly out of public repositories.
5. **Fix-on-Sight with Regression Tests:** Any discovered simulation, valuation, search, or latency bug is fixed at the root cause with a regression test, zero-warning `clippy`, and passing test suites.
