# Core Outcomes & Hard Invariants (North Star)

This document defines the canonical success criteria and unbreakable boundaries for the Path of Exile 2 crafting simulator, item valuator, and craft advisor. Every Red Critic audit, autonomous improvement beat, model tuning run, and architecture review must evaluate all work against these outcomes and invariants.

---

## Core Outcomes (Strict Priority Order)

### 1. Exact Game-Reality Simulation Fidelity (Prerequisite #1)
Given any item, the simulation accurately reflects how the game actually works: which currencies and combinations can legally be applied, how they interact, and the exact probabilities of every resulting outcome. Without an accurate simulation of game reality, profit calculations are meaningless.

### 2. Market-Calibrated Valuation & Arbitrary-Depth Multi-Step / Cyclic Craft Search
Given any item state, the system produces a strong, market-calibrated value estimate and combines it purely with the game rules to search across arbitrary crafting depths and loops (including multi-step sequences, retry/reset cycles, and paths where an intermediate step is locally unprofitable because downstream steps make the full sequence net-positive) to compute the true optimal expected value. *(Personal risk or ROI floors, such as a `50%` ROI preference, are user-configurable filters layered on top rather than the core optimization objective.)*

### 3. Snappy Real-Time Latency
Interactive solves complete fast enough for live gameplay: target `< 100 ms` per item, with `<= 200 ms` as the acceptable ceiling.

### 4. Continuously Fresh & Historically Archived Data
All market, currency, and game data backing the simulation and valuation models is regularly updated so it is never more than a few hours out of date, while preserving durable historical archives of both market data (listings, surfaces, currency rates over time) and personal history (crafts, sales, stash snapshots, and outcomes).

---

## Hard Invariants

1. **Game-Rule & Authoritative-Data Grounding:** All mechanics, legality constraints, pools, and probabilities derive directly from the actual rules and authoritative data of the game, and all valuations derive from real market distributions.
2. **Explicit Uncertainty, Confidence Gating & Auto-Resolution:** Every estimate carries a calibrated confidence score and surfaces any estimated parameter plainly. Estimates falling below the configurable default confidence threshold fail explicitly rather than presenting a blind guess, and trigger automated resolution to acquire the missing ground truth.
3. **Empirical Out-of-Sample Validation:** All modeling and valuation decisions rest on empirical validation over uncontaminated, out-of-sample real market data.
4. **Complete, Honest Search Accounting:** Every reachable crafting path and loop is evaluated on full probability-weighted market values with all outcomes and downside branches accounted for faithfully.
5. **Strict Terms-of-Service Compliance & Systemic Safety:** Operation strictly complies with the game's Terms of Service, remaining non-intrusive, rate-limit compliant, and safe.
6. **Determinism & Repository Hygiene:** Identical inputs yield reproducible results backed by regression tests, and all public repositories remain completely free of personal, private, or environment-specific data.
