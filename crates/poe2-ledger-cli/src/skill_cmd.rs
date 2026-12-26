//! Built-in portable `pcb --skill [topic]` / `pcb skill [topic]` LLM grounding manual.
//!
//! Runs with zero disk or network I/O so any external LLM or shell workflow can load
//! verified Path of Exile 2 (`1.0.1 Conquerors of Wraeclast`) crafting laws, trap tables,
//! V3 advisor/pricing/recipe/simulator CLI commands, loot-filter/regex workflows, and MCP
//! integration guides straight from the `pcb` binary.

use crate::crafting_truth::{
    CRAFTING_GROUND_TRUTH_LEAGUE, CRAFTING_GROUND_TRUTH_PATCH, crafting_rule_count,
    render_crafting_laws_markdown, render_traps_markdown,
};
use anyhow::{Result, bail};

/// Canonical topic list accepted by `pcb --skill [TOPIC]` and `pcb skill [TOPIC]`.
pub const SKILL_TOPICS: &[&str] = &[
    "overview",
    "crafting-laws",
    "traps",
    "advise",
    "filter",
    "mcp",
];

/// Render a built-in grounding topic (zero disk/network I/O).
pub fn render_skill_topic(topic: &str) -> Result<String> {
    match topic.trim().to_ascii_lowercase().as_str() {
        "" | "overview" | "index" => Ok(render_overview()),
        "crafting-laws" | "laws" | "mechanics" => Ok(render_crafting_laws_markdown()),
        "traps" | "poe1-traps" | "hallucinations" => Ok(render_traps_markdown()),
        "advise" | "craft" | "crafting" | "solver" | "sim" => Ok(render_advise()),
        "filter" | "regex" | "loot-filter" => Ok(render_filter()),
        "mcp" | "llm" | "agent" => Ok(render_mcp()),
        other => bail!(
            "Unknown skill topic `{other}`. Available topics: {}",
            SKILL_TOPICS.join(", ")
        ),
    }
}

fn render_overview() -> String {
    format!(
        r#"# PoE2 Crafting Bench (`pcb`) — Zero-Hallucination LLM Grounding Skill

> **Patch Stamp:** Path of Exile 2 `{patch}` (*{league}*)
> **Anti-Hallucination Contract:** NEVER fall back on Path of Exile 1 crafting rules. Before recommending ANY craft, read `pcb --skill crafting-laws` (or MCP resource `pcb://crafting-laws`), verify item moves via `pcb legal-moves` / `pcb advise`, and audit free-text plans via MCP tool `pcb_check_crafting_claim` ({rule_count} verified 1.0.1 rules).

## Top PoE1 -> PoE2 1.0.1 Hallucinations (Instant Reject)
1. **No Crafting Bench, No Alteration, No Scouring, No Fusing/Chromatic, No Recombinator, No Metamods, No Prismatic Catalyst, No Utility Flasks / Baubles, No Omen of Homogenising.**
2. **ALL Essences (incl. Greater) & Alloys stamp `{{ Crafted }}`** (`1/1` cap; `2/2` only if `Astrid's Creativity` permanently consumes `1` Rune socket). **Greater Essences are Magic -> Rare ONLY** (never on Rare items or with Crystallisation).
3. **Multi-Forgemark Stacking:** You CAN choose exact revealed mods (incl. revealed Desecrated mods) and **stack multiple Forgemarks + 1 Bloodmark** BEFORE clicking Reveal once. Base Forgemarks (`Scarlet Hide`/`Vermilion Gold`/`Crimson Iron`) & `Gnawed` bones cap at **`ilvl <= 64`**.
4. **Abyssal Lord Omens (`Sovereign`/`Liege`/`Blackblooded`):** Strictly `Preserved`/`Ancient` **Jawbone (Weapons/Quivers) & Collarbone (Jewellery/Belts) ONLY** — NEVER `Rib` (Armour/Focus/Shields/Buckler) or `Cranium`.
5. **`Bloodvial of Eldra` (`1.0.1`):** Armour + Focus + Shields/Buckler (NOT Belt/Jewellery/Weapons). **`Bloodvial of Komaki`:** Weapons incl. Sceptres (NOT Quivers/Axes/Claws/Flails).
6. **`Fracturing Orb`:** Requires `>= 4` non-desecrated explicit mods (Desecrated mods cannot be fractured and do NOT count).
7. **Catalysts & Augments:** `Refined ... Catalysts` are **JEWELS ONLY**; `Adaptive Catalyst` is **Attributes** (not Resists); `+3 Projectile/Trap` Amulets cannot Catalyst-scale to `+4`; socketed Runes/Idols/Gazes **CANNOT be extracted**.
8. **Slot Caps:** Boots `35%` MS requires **`ilvl >= 82`**; Body Armour has `0%` explicit IIR (`Rabbit Idol` = `+12%`); `Lament Amulet` is `2P / 3S`.

## CLI & MCP Quickstart
```bash
# Grounding manuals (zero I/O, instant)
pcb --skill                  # This overview
pcb --skill crafting-laws    # Full verified PoE2 1.0.1 crafting law sheet
pcb --skill traps            # Full PoE1/1.0.1 crafting trap & replacement table
pcb --skill advise           # V3 Craft Advisor, Pricer, Recipes, Unveil & Simulator commands
pcb --skill filter           # 1.0.1 Loot Filter audit/heal/sync & 0-FP regex compiler
pcb --skill mcp              # Native MCP stdio server, resources, prompts & claim verifier

# V3 crafting inspection, unified pricing & recipe catalog
pcb legal-moves --file item.txt --json
pcb advise --file item.txt --no-live --no-log --json
pcb price-item --file item.txt --json
pcb recipes --validate

# Native MCP stdio server (Claude Code, Codex, Cursor, Gemini CLI, Antigravity)
pcb mcp --print-config
pcb mcp
```

## Available Topics
- `overview` — Grounding contract, top PoE1 traps, and quickstart
- `crafting-laws` — Full authoritative PoE2 1.0.1 crafting mechanics sheet
- `traps` — Complete {rule_count}-rule PoE1-to-PoE2 crafting violation table
- `advise` — `legal-moves`, `advise`, `price-item`, `recipes`, `unveil`, `odds`, `sweetspot`, `markov`, `funnel`
- `filter` — `filter audit|heal|sync` and `regex` 0-FP Waystone/Tablet compilation
- `mcp` — `pcb mcp` tools, resources (`pcb://crafting-laws`), prompts, and verification loop
"#,
        patch = CRAFTING_GROUND_TRUTH_PATCH,
        league = CRAFTING_GROUND_TRUTH_LEAGUE,
        rule_count = crafting_rule_count(),
    )
}

fn render_advise() -> String {
    r#"# `pcb` V3 Crafting Advisor, Pricer, Recipes & Simulator Workflows (PoE2 1.0.1)

## 1. Mandatory Verification Order for Any Item
1. **Enumerate exact legal moves & blocked reasons (0% hallucination):**
   ```bash
   pcb legal-moves --file item.txt --json
   # Also supports --stdin or --clipboard
   ```
   Shows exact parsed affixes (`P/S`, `Crafted`, `Desecrated`, `Fractured`, `ilvl`), every legal PoE2 1.0.1 move with `poe2db` pool counts and live currency cost, plus every blocked move with its exact reason.

2. **Evaluate concrete-outcome crafting moves (`pcb advise` V3):**
   ```bash
   pcb advise --file item.txt --no-log --json
   # Pass --no-live for fast offline ML-only pricing, --min-net 1.5 for minimum Divine profit
   ```
   Combines Unified Live Trade2 + normalized `poe2price -m` pricing with concrete synthesized post-craft outcomes, `transparent_summary`, hit/miss breakdown, and `#2..#6` alternatives.

3. **Unified live item pricing (`pcb price-item` V3):**
   ```bash
   pcb price-item --file item.txt --json
   # Pass --no-live for offline ML prior only
   ```

4. **Live 10-slot crafting recipes & Trade2 buy/sell scanner (`pcb recipes`):**
   ```bash
   pcb recipes --validate
   pcb recipes --slot boots
   pcb recipes --live --json
   ```

5. **Well of Souls 3-Way Unveil Ranker (`pcb unveil` V3):**
   ```bash
   pcb unveil --item item.txt --choice "mod1" --choice "mod2" --choice "mod3" --json
   ```

## 2. Headless Probability & Profit Simulation (`poe2-craft-sim`)
- **Single-step exact odds, CI tries, mod blocking, & costs:**
  ```bash
  pcb odds --slot "Boots (INT)" --target MovementVelocity --ilvl 82 --grade perfect --mechanic exalt --side prefix --json
  ```
- **Item-level sweetspot sweep (detect mod dilution traps & breakpoints):**
  ```bash
  pcb sweetspot --slot "Boots (INT)" --target MovementVelocity --side prefix --min-ilvl 75 --max-ilvl 84 --json
  ```
- **Absorbing Markov chain `(I - Q)` solver & stop-point counterfactuals:**
  ```bash
  pcb markov --file chain.json --stop-state MID --json
  ```
- **Deterministic Monte Carlo batch crafting funnel & sensitivity sweep:**
  ```bash
  pcb funnel --file recipe.json --trials 10000 --batch 20 --sensitivity --json
  ```

## 3. Stash, Merchant & Market Context
- `pcb session --json` — Ultra-compact (~15 ms, zero network) Bankroll, Ange Sales, Craft Lab latency, & V3 cache health
- `pcb merchant --cached --playbook --json` — Merchant Tab reprice sheet (`CUT`/`HOLD`/`CRAFT`/`RAISE`) + morning craft playbook
- `pcb sales --json` — Ange Merchant completed sales history
- `pcb prices --search "Omen"` — Cached/live `poe.ninja` + GGG CX outlier-guarded prices
"#
    .to_string()
}

fn render_filter() -> String {
    r#"# `pcb filter` & `pcb regex` — PoE2 1.0.1 Loot Filter & Stash Search Workflows

## 1. PoE2 1.0.1 Ground Loot `.filter` Suite (Non-Destructive)
- **Audit a `.filter` file** for 1.0.1 renamed/removed BaseTypes (e.g. `Crimson Copper` -> `Sanguar Resin`, `Crimson Leather` -> `Sanguar Thread`), PoE1 syntax traps (`LinkedSockets`, `SocketGroup`, `ShaperItem`, `ElderItem`), and accidentally hidden high-value drops:
  ```bash
  pcb filter audit path/to/current.filter --json
  ```
- **Auto-heal deprecated BaseTypes & PoE1 syntax traps** (source is NEVER modified in place; `--out` must differ from source):
  ```bash
  pcb filter heal path/to/current.filter --out path/to/healed.filter --json
  ```
- **Live-price sync** (prepends S/A/B tier currency & chase override blocks from `PriceBook`, optionally cross-checked against GGG's public hourly Currency Exchange digest with `--cx-guard` to block price-fixer spikes & thin-liquidity traps):
  ```bash
  pcb filter sync path/to/base.filter --out path/to/synced.filter --cx-guard --json
  ```
  Reload manually in PoE2 (`Options -> Game -> Item Filter`).

## 2. 0-False-Positive Waystone & Tablet Stash-Search Regex Compiler (`pcb regex`)
PoE2's in-game stash search box enforces a strict **50-character** limit (or **250** chars in extended search). Hand-written regexes frequently cause silent false positives across similarly worded Waystone/Tablet mods. `pcb regex` compiles guaranteed **0-false-positive** regexes against the verified mod catalogs:
```bash
# Waystone regex (avoid deadly mods, require rarity & T15+, fit 50-char stash box)
pcb regex --avoid "penetrate,temporal,less recovery" --min-tier 15 --min-rarity 80 --round10 --max-len 50 --json

# Tablet regex
pcb regex --catalog tablet --want "quantity,rarity" --max-len 50 --json

# List all canonical Waystone or Tablet mod keys
pcb regex --list
pcb regex --catalog tablet --list
```
"#
    .to_string()
}

fn render_mcp() -> String {
    r#"# `pcb mcp` — Native Zero-Dependency MCP Stdio Server

`pcb mcp` speaks strict newline-delimited JSON-RPC 2.0 on stdin/stdout (`2025-06-18` & `2024-11-05`), sends all diagnostics to `stderr`, declares `ToolAnnotations` on every tool, and enforces a 60 KB JSON-preserving response budgeter.

## 1. Ready-to-Paste Client Config (Claude Code, Codex, Cursor, Gemini CLI, Antigravity)
```bash
pcb mcp --print-config
```

## 2. MCP Resources (Read BEFORE Proposing Any Craft)
- `pcb://crafting-laws` (`text/markdown`) — Full verified PoE2 1.0.1 crafting laws sheet
- `pcb://poe1-crafting-traps` (`application/json`) — Structured catalog of all PoE1/1.0.1 crafting traps & verified replacements

## 3. MCP Prompts (Guided Zero-Hallucination Workflows)
- `poe2_craft_plan` (`item_text` optional) — Grounded crafting plan loop: `pcb://crafting-laws` -> `pcb_legal_moves` -> `pcb_advise` -> `pcb_check_crafting_claim`
- `poe2_verify_craft` (`plan` required) — Audit any proposed crafting recipe or advice against `pcb_check_crafting_claim` & `pcb://crafting-laws`

## 4. MCP Tools (12 Read-Only, Idempotent Tools)
| Tool | Purpose |
|---|---|
| `pcb_check_crafting_claim` | Deterministically audit free-text PoE2 crafting advice against 1.0.1 rules (catches PoE1 traps & illegal moves) |
| `pcb_legal_moves` | Enumerate every legal PoE2 1.0.1 crafting move + blocked move reasons for an item |
| `pcb_advise` | V3 Concrete-Outcome Craft Advisor (Unified Live Trade2 + `poe2price -m` + curated legal moves) |
| `pcb_price_item` | V3 Unified Live Pricer (normalized `poe2price -m` + gated 2-step auto-relaxing Trade2 comps) |
| `pcb_recipes` | 10-slot PoE2 1.0 crafting recipe catalog validator, orb-cost calculator, & live Trade2 scanner |
| `pcb_odds` | Exact single-step odds, CI tries, mod blocking, & currency costs |
| `pcb_sweetspot` | Sweep base item levels to find optimal ilvl breakpoints & avoid dilution traps |
| `pcb_prices` | Read cached/live `poe.ninja` + GGG CX outlier-guarded prices |
| `pcb_merchant` | Inspect Merchant Tab reprice sheet & optional morning craft playbook |
| `pcb_sales` | Inspect Ange Merchant completed sales history |
| `pcb_regex` | Compile 0-false-positive Waystone/Tablet stash-search regexes |
| `pcb_filter_audit` | Audit a PoE2 1.0.1 `.filter` file or inline text for broken BaseTypes & PoE1 traps |

## 5. Recommended Agent Verification Loop
1. Read `pcb://crafting-laws` once per session.
2. On any item: call `pcb_legal_moves` -> `pcb_advise` (and `pcb_odds` / `pcb_sweetspot` for base/step math).
3. Before replying to the user with a crafting recommendation, pass your draft plan to `pcb_check_crafting_claim` and confirm `"clean": true`.
"#
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_all_canonical_topics_and_rejects_unknown() {
        for topic in SKILL_TOPICS {
            let out = render_skill_topic(topic).expect("valid topic");
            assert!(!out.trim().is_empty(), "topic {topic} was empty");
        }
        assert!(render_skill_topic("overview").unwrap().contains("1.0.1"));
        assert!(render_skill_topic("crafting-laws").unwrap().contains("Family Retention"));
        assert!(render_skill_topic("traps").unwrap().contains("poe1_recombinator"));
        assert!(render_skill_topic("advise").unwrap().contains("pcb legal-moves"));
        assert!(render_skill_topic("advise").unwrap().contains("pcb recipes"));
        assert!(render_skill_topic("filter").unwrap().contains("pcb filter audit"));
        assert!(render_skill_topic("mcp").unwrap().contains("pcb://crafting-laws"));
        assert!(render_skill_topic("mcp").unwrap().contains("pcb_check_crafting_claim"));
        assert!(render_skill_topic("mcp").unwrap().contains("pcb_recipes"));
        assert!(render_skill_topic("nonexistent-topic").is_err());
    }
}
