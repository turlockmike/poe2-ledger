//! Native zero-dependency Rust MCP (Model Context Protocol) JSON-RPC 2.0 stdio server (`pcb mcp`).
//!
//! Protocol invariants:
//! - Strictly newline-delimited JSON-RPC 2.0 on stdin/stdout.
//! - All diagnostics go to `stderr` ONLY (never corrupt stdout JSON-RPC frames).
//! - Supports `initialize` (`"2025-06-18"` / `"2024-11-05"`), `notifications/initialized`,
//!   `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/read`,
//!   `prompts/list`, and `prompts/get`.
//! - Every tool declares `ToolAnnotations` (`readOnlyHint`, `idempotentHint`, etc.).
//! - Structured `{ "error", "message", "tool", "next_tools" }` error envelopes.
//! - 60 KB (`61440` bytes) JSON-preserving response budgeter so oversized tool outputs never
//!   exceed MCP client limits or emit truncated/invalid JSON.

use crate::advise::{AdviseArgs, run_advise_item_text};
use crate::craft_sim::{
    GradeArg, MechanicArg, OddsArgs, SideArg, SweetspotArgs, run_odds, run_sweetspot,
};
use crate::crafting_truth::{
    check_crafting_claim, render_crafting_laws_markdown, render_traps_catalog_json,
};
use crate::item_cmd::{
    ItemInputSource, LegalMovesArgs, PriceItemArgs, run_legal_moves, run_price_item_text,
};
use crate::merchant::{MerchantArgs, run_merchant};
use crate::recipes_cmd::{RecipesArgs, run_recipes};
use crate::regex_cmd::{RegexArgs, RegexCatalogArg, run_regex};
use crate::sales::{SalesArgs, run_sales};
use anyhow::Result;
use clap::Args;
use poe2_core::loot_filter::audit_filter;
use poe2_core::market::NinjaClient;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// Supported MCP protocol versions (newest preferred).
pub const MCP_PROTOCOL_LATEST: &str = "2025-06-18";
pub const MCP_PROTOCOL_LEGACY: &str = "2024-11-05";

/// Maximum JSON response payload size in bytes (`60 KB`) emitted inside a `tools/call` text block.
pub const MAX_RESPONSE_BYTES: usize = 60 * 1024;

#[derive(Args, Debug, Clone)]
pub struct McpArgs {
    /// Print ready-to-paste Claude Desktop / Codex / Antigravity MCP JSON configuration and exit.
    #[arg(long)]
    pub print_config: bool,
    /// Optional default league override for MCP tool invocations.
    #[arg(long)]
    pub league: Option<String>,
}

/// Shared runtime context for dispatching MCP tool calls.
#[derive(Debug, Clone)]
pub struct McpContext {
    pub default_league: String,
    pub explicit_state_dir: Option<PathBuf>,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolAnnotations {
    pub read_only_hint: bool,
    pub destructive_hint: bool,
    pub idempotent_hint: bool,
    pub open_world_hint: bool,
}

/// Render ready-to-paste MCP client configuration JSON for Claude / Codex / Antigravity.
pub fn render_print_config(
    data_dir: &Path,
    explicit_state_dir: Option<&Path>,
    league: Option<&str>,
) -> Result<String> {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
        .unwrap_or_else(|| "pcb".to_string());
    let mut args = Vec::new();
    if data_dir != Path::new("data") {
        args.push("--data-dir".to_string());
        args.push(data_dir.display().to_string());
    }
    if let Some(sd) = explicit_state_dir {
        args.push("--state-dir".to_string());
        args.push(sd.display().to_string());
    }
    args.push("mcp".to_string());
    if let Some(lg) = league.filter(|s| !s.trim().is_empty()) {
        args.push("--league".to_string());
        args.push(lg.to_string());
    }

    let cfg = json!({
        "mcpServers": {
            "poe2-crafting-bench": {
                "command": exe,
                "args": args
            }
        }
    });
    Ok(serde_json::to_string_pretty(&cfg)?)
}

/// Return the full MCP `tools/list` specification with JSON schemas and `ToolAnnotations`.
pub fn tool_definitions() -> Vec<Value> {
    let ro_local = ToolAnnotations {
        read_only_hint: true,
        destructive_hint: false,
        idempotent_hint: true,
        open_world_hint: false,
    };
    let ro_net = ToolAnnotations {
        read_only_hint: true,
        destructive_hint: false,
        idempotent_hint: true,
        open_world_hint: true,
    };

    vec![
        json!({
            "name": "pcb_advise",
            "description": "V3 Concrete-Outcome PoE2 1.0 crafting advisor (native Local Factor ML model + Live Trade2 comps + curated legal move synthesis).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_text": { "type": "string", "description": "Raw PoE2 Ctrl+C / Ctrl+Alt+C item text." },
                    "file": { "type": "string", "description": "Optional path to a file containing raw PoE2 item text." },
                    "league": { "type": "string", "description": "PoE2 league name (optional)." },
                    "no_live": { "type": "boolean", "default": false, "description": "Offline ML-only mode (skip live Trade2 comp fetches)." },
                    "no_cache": { "type": "boolean", "default": false, "description": "Bypass ephemeral disk caches." },
                    "min_net": { "type": "number", "default": 0.0, "description": "Minimum net Divine profit threshold." }
                }
            },
            "annotations": ro_net
        }),
        json!({
            "name": "pcb_legal_moves",
            "description": "Deterministically list every legal PoE2 1.0 crafting move (Omen, poe2db pool/outcome, live cost) and blocked move reasons.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_text": { "type": "string", "description": "Raw PoE2 Ctrl+C / Ctrl+Alt+C item text." },
                    "file": { "type": "string", "description": "Optional path to an item text file." },
                    "league": { "type": "string" }
                }
            },
            "annotations": ro_local
        }),
        json!({
            "name": "pcb_price_item",
            "description": "Price a PoE2 item via the V3 Unified Live Pricer (native Local Factor ML model + gated 2-step auto-relaxing Trade2 comps).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_text": { "type": "string", "description": "Raw PoE2 Ctrl+C / Ctrl+Alt+C item text." },
                    "file": { "type": "string", "description": "Optional path to an item text file." },
                    "league": { "type": "string" },
                    "no_live": { "type": "boolean", "default": false, "description": "Offline ML-only pricing (skip live Trade2 comps)." },
                    "no_cache": { "type": "boolean", "default": false, "description": "Bypass ephemeral disk caches." }
                }
            },
            "annotations": ro_net
        }),
        json!({
            "name": "pcb_recipes",
            "description": "Inspect, validate, or live-scan the 10-slot PoE2 1.0 crafting recipe catalog (orb mat costs, clickable Trade2 buy/sell URLs, optional live profit/ROI).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slot": { "type": "string", "description": "Optional slot/id/title substring filter (e.g. 'boots', 'ring')." },
                    "league": { "type": "string" },
                    "live": { "type": "boolean", "default": false, "description": "Fetch live Trade2 buy/sell floors and rank by Expected Profit / ROI." },
                    "no_cache": { "type": "boolean", "default": false },
                    "validate": { "type": "boolean", "default": false, "description": "Validate catalog legality rules." }
                }
            },
            "annotations": ro_net
        }),
        json!({
            "name": "pcb_regex",
            "description": "Compile a 0-false-positive PoE2 Waystone or Tablet stash-search regex under a 50 or 250 char budget.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "avoid": { "type": "array", "items": { "type": "string" }, "description": "Mod queries to exclude." },
                    "want": { "type": "array", "items": { "type": "string" }, "description": "Mod queries to require." },
                    "min_tier": { "type": "integer" },
                    "min_rarity": { "type": "integer" },
                    "min_pack_size": { "type": "integer" },
                    "min_revives": { "type": "integer" },
                    "round10": { "type": "boolean", "default": false },
                    "max_len": { "type": "integer", "default": 50 },
                    "catalog": { "type": "string", "enum": ["waystone", "tablet"], "default": "waystone" },
                    "list": { "type": "boolean", "default": false }
                }
            },
            "annotations": ro_local
        }),
        json!({
            "name": "pcb_sales",
            "description": "Inspect Ange Merchant completed sales (Today / 24h / By Slot / Recent Sales) from local cache or live session.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "league": { "type": "string" },
                    "limit": { "type": "integer", "default": 25 },
                    "refresh": { "type": "boolean", "default": false }
                }
            },
            "annotations": ro_net
        }),
        json!({
            "name": "pcb_merchant",
            "description": "Inspect Merchant Tab reprice sheet (CUT/HOLD/CRAFT/RAISE actions) and optional morning craft playbook.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "league": { "type": "string" },
                    "tab": { "type": "string" },
                    "playbook": { "type": "boolean", "default": false },
                    "min_net": { "type": "number", "default": 0.0 },
                    "cached": { "type": "boolean", "default": false },
                    "refresh": { "type": "boolean", "default": false },
                    "account": { "type": "string" }
                }
            },
            "annotations": ro_net
        }),
        json!({
            "name": "pcb_prices",
            "description": "Read cached or refreshed PoE2 league currency & unique prices (including cross-source outlier/thin-liquidity flags).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "league": { "type": "string" },
                    "search": { "type": "string", "description": "Case-insensitive item name substring filter." },
                    "limit": { "type": "integer", "default": 50 },
                    "refresh": { "type": "boolean", "default": false }
                }
            },
            "annotations": ro_net
        }),
        json!({
            "name": "pcb_odds",
            "description": "Compute exact single-step PoE2 1.0 crafting odds, CI tries, mod blocking, and currency costs.",
            "inputSchema": {
                "type": "object",
                "required": ["slot", "target"],
                "properties": {
                    "slot": { "type": "string", "description": "Canonical poe2db slot key (e.g. 'Boots (INT)', 'Ring')." },
                    "target": { "type": "array", "items": { "type": "string" }, "description": "Target mod family names or substrings." },
                    "ilvl": { "type": "integer", "default": 82 },
                    "grade": { "type": "string", "enum": ["normal", "greater", "perfect", "forgemark", "forgemark-upgrade", "ancient"] },
                    "mechanic": { "type": "string", "enum": ["exalt", "desecrate", "forgemark", "essence", "bloodvial"], "default": "exalt" },
                    "side": { "type": "string", "enum": ["prefix", "suffix", "both"], "default": "both" },
                    "block": { "type": "array", "items": { "type": "string" } },
                    "two_draw": { "type": "boolean", "default": false },
                    "max_tier": { "type": "integer" },
                    "echoes": { "type": "integer", "default": 0 },
                    "choices": { "type": "integer", "default": 3 },
                    "cost_div": { "type": "number" },
                    "league": { "type": "string" }
                }
            },
            "annotations": ro_local
        }),
        json!({
            "name": "pcb_sweetspot",
            "description": "Sweep crafting base item levels to locate optimal ilvl breakpoints and avoid mod dilution traps.",
            "inputSchema": {
                "type": "object",
                "required": ["slot", "target"],
                "properties": {
                    "slot": { "type": "string" },
                    "target": { "type": "array", "items": { "type": "string" } },
                    "side": { "type": "string", "enum": ["prefix", "suffix", "both"], "default": "both" },
                    "min_ilvl": { "type": "integer", "default": 1 },
                    "max_ilvl": { "type": "integer", "default": 84 },
                    "grade": { "type": "string", "enum": ["normal", "greater", "perfect", "forgemark", "forgemark-upgrade", "ancient"], "default": "normal" },
                    "max_tier": { "type": "integer" },
                    "block": { "type": "array", "items": { "type": "string" } },
                    "two_draw": { "type": "boolean", "default": false },
                    "cost_div": { "type": "number" },
                    "league": { "type": "string" }
                }
            },
            "annotations": ro_local
        }),
        json!({
            "name": "pcb_filter_audit",
            "description": "Audit a PoE2 1.0.1 `.filter` file or text for renamed/removed BaseTypes, PoE1 syntax traps, and accidentally hidden valuable drops.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Path to a `.filter` file." },
                    "filter_text": { "type": "string", "description": "Inline `.filter` text to audit." }
                }
            },
            "annotations": ro_local
        }),
        json!({
            "name": "pcb_check_crafting_claim",
            "description": "Deterministically verify a free-text PoE2 crafting claim, recipe, or advice against verified PoE2 1.0.1 crafting rules (negation-aware; catches PoE1 crafting traps and 1.0.1 legality errors).",
            "inputSchema": {
                "type": "object",
                "required": ["claim"],
                "properties": {
                    "claim": { "type": "string", "description": "Free-text PoE2 crafting advice, step, or plan to verify." }
                }
            },
            "annotations": ro_local
        }),
    ]
}

/// Return the MCP `resources/list` specification.
pub fn resource_definitions() -> Vec<Value> {
    vec![
        json!({
            "uri": "pcb://crafting-laws",
            "name": "PoE2 1.0.1 Crafting Laws",
            "description": "Authoritative, solver-verified Path of Exile 2 1.0.1 (Conquerors of Wraeclast) crafting mechanics, currency ilvl gates, Forgemark/Bloodvial rules, Abyssal Desecration laws, and removed PoE1 mechanics.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "pcb://poe1-crafting-traps",
            "name": "PoE2 1.0.1 Crafting Traps & Violations Catalog",
            "description": "Structured JSON catalog of all PoE1-to-PoE2 crafting hallucinations, 1.0.1 legality traps, and exact verified replacements.",
            "mimeType": "application/json"
        }),
    ]
}

/// Read an MCP resource by URI.
pub fn read_resource(uri: &str) -> Result<Value, String> {
    match uri {
        "pcb://crafting-laws" => Ok(json!({
            "contents": [{
                "uri": "pcb://crafting-laws",
                "mimeType": "text/markdown",
                "text": render_crafting_laws_markdown()
            }]
        })),
        "pcb://poe1-crafting-traps" => Ok(json!({
            "contents": [{
                "uri": "pcb://poe1-crafting-traps",
                "mimeType": "application/json",
                "text": render_traps_catalog_json()
            }]
        })),
        other => Err(format!(
            "Unknown resource URI `{other}`. Available URIs: pcb://crafting-laws, pcb://poe1-crafting-traps"
        )),
    }
}

/// Return the MCP `prompts/list` specification.
pub fn prompt_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "poe2_craft_plan",
            "description": "Zero-hallucination PoE2 1.0.1 crafting workflow: read pcb://crafting-laws, enumerate moves with pcb_legal_moves, solve EV with pcb_advise, and verify the final plan with pcb_check_crafting_claim.",
            "arguments": [
                {
                    "name": "item_text",
                    "description": "Optional raw PoE2 Ctrl+C / Ctrl+Alt+C item text to evaluate.",
                    "required": false
                }
            ]
        }),
        json!({
            "name": "poe2_verify_craft",
            "description": "Audit a proposed PoE2 crafting plan or advice against pcb_check_crafting_claim and pcb://crafting-laws to eliminate PoE1 hallucinations and 1.0.1 legality traps.",
            "arguments": [
                {
                    "name": "plan",
                    "description": "Proposed crafting plan, step, or claim to audit.",
                    "required": true
                }
            ]
        }),
    ]
}

/// Render an MCP prompt by name and arguments.
pub fn get_prompt(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "poe2_craft_plan" => {
            let item_section = match arg_str(args, "item_text") {
                Some(txt) => format!(
                    "\n\nTarget item (`Ctrl+C` text):\n```\n{txt}\n```"
                ),
                None => "\n\nAsk the user for the raw PoE2 `Ctrl+C` / `Ctrl+Alt+C` item text (or base + ilvl + target mods) if not already provided.".to_string(),
            };
            let prompt_text = format!(
                "Follow this zero-hallucination Path of Exile 2 (1.0.1 Conquerors of Wraeclast) crafting workflow:\n\
                1. Read the `pcb://crafting-laws` resource first. NEVER fall back on Path of Exile 1 mechanics (no Crafting Bench, no Alteration/Scouring/Fusing/Chromatic, no Recombinator, no Metamods, no Prismatic Catalyst, no Omen of Homogenising).\n\
                2. Call `pcb_legal_moves` on the item to confirm exact affixes, tags (`Crafted`, `Desecrated`, `Fractured`), legal moves, and blocked move reasons.\n\
                3. Call `pcb_advise` (and `pcb_odds` / `pcb_sweetspot` for base ilvl or probability math) to rank positive-EV lines and check `warnings`.\n\
                4. Before answering, pass your proposed step-by-step crafting plan to `pcb_check_crafting_claim` and confirm `\"clean\": true`.\n\
                5. Present the verified step-by-step plan with exact currency costs, EV, and legality checks.{item_section}"
            );
            Ok(json!({
                "description": "Zero-hallucination PoE2 1.0.1 crafting plan workflow",
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": prompt_text
                    }
                }]
            }))
        }
        "poe2_verify_craft" => {
            let Some(plan) = arg_str(args, "plan") else {
                return Err(
                    "Invalid params: `poe2_verify_craft` requires non-empty string argument `plan`."
                        .to_string(),
                );
            };
            let prompt_text = format!(
                "Audit the following Path of Exile 2 (1.0.1 Conquerors of Wraeclast) crafting plan for PoE1 hallucinations and 1.0.1 legality errors:\n\
                1. Call `pcb_check_crafting_claim` with the plan text below.\n\
                2. Cross-check every step against the `pcb://crafting-laws` resource (and `pcb_legal_moves` if an item is provided).\n\
                3. Report whether the plan is LEGAL or ILLEGAL, list every detected violation with its exact PoE2 1.0.1 correction, and provide a repaired legal alternative if needed.\n\n\
                Proposed plan:\n```\n{plan}\n```"
            );
            Ok(json!({
                "description": "Audit a PoE2 1.0.1 crafting plan against crafting laws and claim verifier",
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": prompt_text
                    }
                }]
            }))
        }
        other => Err(format!(
            "Unknown prompt `{other}`. Available prompts: poe2_craft_plan, poe2_verify_craft"
        )),
    }
}

/// Budget a JSON value so its compact serialized representation NEVER exceeds `budget_bytes`
/// (`MAX_RESPONSE_BYTES` = 60 KB), while ALWAYS remaining syntactically valid JSON!
pub fn budget_json_response(value: Value, budget_bytes: usize) -> String {
    let raw = serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_string());
    if raw.len() <= budget_bytes {
        return raw;
    }
    let original_bytes = raw.len();
    let mut val = value;

    // Progressively shrink the largest arrays and longest strings inside objects/arrays
    for _round in 0..24 {
        let s = serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string());
        if s.len() <= budget_bytes {
            return s;
        }
        if !shrink_largest_collection(&mut val, original_bytes, budget_bytes) {
            break;
        }
    }

    let s = serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string());
    if s.len() <= budget_bytes {
        return s;
    }

    // Hard guaranteed-valid JSON fallback if the payload was a single massive scalar/deeply nested blob
    let fallback = json!({
        "_truncated": true,
        "_original_bytes": original_bytes,
        "_budget_bytes": budget_bytes,
        "message": "Response exceeded 60 KB MCP budget; narrow filters or lower `limit`."
    });
    serde_json::to_string(&fallback).unwrap_or_else(|_| "{\"_truncated\":true}".to_string())
}

fn shrink_largest_collection(val: &mut Value, original_bytes: usize, budget_bytes: usize) -> bool {
    match val {
        Value::Object(map) => {
            // Find the largest array value in this object
            let largest_arr_key = map
                .iter()
                .filter_map(|(k, v)| match v {
                    Value::Array(a) if a.len() > 1 => Some((k.clone(), a.len())),
                    _ => None,
                })
                .max_by_key(|(_, len)| *len)
                .map(|(k, _)| k);

            if let Some(key) = largest_arr_key {
                if let Some(Value::Array(arr)) = map.get_mut(&key) {
                    let keep = (arr.len() / 2).max(1);
                    arr.truncate(keep);
                }
                map.insert("_truncated".to_string(), Value::Bool(true));
                map.insert("_original_bytes".to_string(), json!(original_bytes));
                map.insert("_budget_bytes".to_string(), json!(budget_bytes));
                return true;
            }

            // Otherwise truncate the longest string field over 256 bytes
            let longest_str_key = map
                .iter()
                .filter_map(|(k, v)| match v {
                    Value::String(s) if s.len() > 256 => Some((k.clone(), s.len())),
                    _ => None,
                })
                .max_by_key(|(_, len)| *len)
                .map(|(k, _)| k);

            if let Some(key) = longest_str_key {
                if let Some(Value::String(s)) = map.get_mut(&key) {
                    let target = (s.len() / 2).max(128);
                    let mut cut = target.min(s.len());
                    while cut > 0 && !s.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    s.truncate(cut);
                    s.push_str("...");
                }
                map.insert("_truncated".to_string(), Value::Bool(true));
                map.insert("_original_bytes".to_string(), json!(original_bytes));
                map.insert("_budget_bytes".to_string(), json!(budget_bytes));
                return true;
            }

            // Recurse into child objects
            let mut keys: Vec<String> = map.keys().cloned().collect();
            keys.sort();
            for k in keys {
                if let Some(child) = map.get_mut(&k)
                    && shrink_largest_collection(child, original_bytes, budget_bytes)
                {
                    return true;
                }
            }
            false
        }
        Value::Array(arr) => {
            if arr.len() > 1 {
                let keep = (arr.len() / 2).max(1);
                arr.truncate(keep);
                return true;
            }
            for item in arr.iter_mut() {
                if shrink_largest_collection(item, original_bytes, budget_bytes) {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

fn structured_tool_error(
    code: &str,
    message: impl Into<String>,
    tool: &str,
    next_tools: &[&str],
) -> Value {
    let payload = json!({
        "error": code,
        "message": message.into(),
        "tool": tool,
        "next_tools": next_tools,
    });
    let text = budget_json_response(payload, MAX_RESPONSE_BYTES);
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": true
    })
}

fn structured_tool_ok(value: Value) -> Value {
    let text = budget_json_response(value, MAX_RESPONSE_BYTES);
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
}

fn arg_str_vec(args: &Value, key: &str) -> Vec<String> {
    match args.get(key) {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(|part| part.trim().to_string())
            .filter(|part| !part.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_side(s: Option<&str>) -> SideArg {
    match s.unwrap_or("both").to_ascii_lowercase().as_str() {
        "prefix" => SideArg::Prefix,
        "suffix" => SideArg::Suffix,
        _ => SideArg::Both,
    }
}

fn parse_grade(s: Option<&str>) -> Option<GradeArg> {
    match s?.to_ascii_lowercase().as_str() {
        "normal" => Some(GradeArg::Normal),
        "greater" => Some(GradeArg::Greater),
        "perfect" => Some(GradeArg::Perfect),
        "forgemark" => Some(GradeArg::Forgemark),
        "forgemark-upgrade" | "forgemark_upgrade" => Some(GradeArg::ForgemarkUpgrade),
        "ancient" => Some(GradeArg::Ancient),
        _ => None,
    }
}

fn parse_mechanic(s: Option<&str>) -> MechanicArg {
    match s.unwrap_or("exalt").to_ascii_lowercase().as_str() {
        "desecrate" => MechanicArg::Desecrate,
        "forgemark" => MechanicArg::Forgemark,
        "essence" => MechanicArg::Essence,
        "bloodvial" => MechanicArg::Bloodvial,
        _ => MechanicArg::Exalt,
    }
}

fn read_text_or_file(args: &Value, text_key: &str, file_key: &str) -> Result<String, String> {
    if let Some(txt) = arg_str(args, text_key) {
        return Ok(txt);
    }
    if let Some(path) = arg_str(args, file_key) {
        return std::fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read `{path}`: {e}"));
    }
    Err(format!(
        "Missing required input: pass either `{text_key}` or `{file_key}`."
    ))
}

fn dispatch_tool(name: &str, args: &Value, ctx: &McpContext) -> Value {
    let league = arg_str(args, "league").unwrap_or_else(|| ctx.default_league.clone());

    match name {
        "pcb_advise" => {
            let item_text = match read_text_or_file(args, "item_text", "file") {
                Ok(t) => t,
                Err(msg) => {
                    return structured_tool_error(
                        "invalid_arguments",
                        msg,
                        name,
                        &["pcb_legal_moves", "pcb_price_item"],
                    );
                }
            };
            let no_live = args.get("no_live").and_then(|v| v.as_bool()).unwrap_or(false);
            let no_cache = args.get("no_cache").and_then(|v| v.as_bool()).unwrap_or(false);
            let min_net = args.get("min_net").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let min_confidence = args
                .get("min_confidence")
                .and_then(|v| v.as_u64())
                .map_or(poe2_merchant::DEFAULT_MIN_CONFIDENCE, |v| v.min(100) as u8);
            let advise_args = AdviseArgs {
                file: None,
                trade2_json: None,
                stdin: false,
                clipboard: false,
                league: Some(league.clone()),
                no_live,
                no_cache,
                no_log: true,
                min_net,
                min_confidence,
                json: true,
            };
            match run_advise_item_text(&item_text, &advise_args, &league, &ctx.state_dir, &ctx.data_dir) {
                Ok(raw_json) => {
                    let parsed: Value =
                        serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({ "raw": raw_json }));
                    structured_tool_ok(parsed)
                }
                Err(e) => structured_tool_error(
                    "advise_failed",
                    e.to_string(),
                    name,
                    &["pcb_legal_moves", "pcb_odds", "pcb_prices"],
                ),
            }
        }
        "pcb_legal_moves" => {
            let item_text = match read_text_or_file(args, "item_text", "file") {
                Ok(t) => t,
                Err(msg) => {
                    return structured_tool_error("invalid_arguments", msg, name, &["pcb_advise"]);
                }
            };
            let lm_args = LegalMovesArgs {
                input: ItemInputSource::Text(item_text),
                league,
                state_dir: ctx.state_dir.clone(),
                data_dir: ctx.data_dir.clone(),
                json: true,
            };
            match run_legal_moves(&lm_args) {
                Ok(raw_json) => {
                    let parsed: Value =
                        serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({ "raw": raw_json }));
                    structured_tool_ok(parsed)
                }
                Err(e) => structured_tool_error(
                    "legal_moves_failed",
                    e.to_string(),
                    name,
                    &["pcb_advise", "pcb_odds"],
                ),
            }
        }
        "pcb_price_item" => {
            let item_text = match read_text_or_file(args, "item_text", "file") {
                Ok(t) => t,
                Err(msg) => {
                    return structured_tool_error(
                        "invalid_arguments",
                        msg,
                        name,
                        &["pcb_advise", "pcb_prices"],
                    );
                }
            };
            let p_args = PriceItemArgs {
                text_file: None,
                file: None,
                trade2_json: None,
                stdin: false,
                clipboard: false,
                league: Some(league.clone()),
                no_live: args.get("no_live").and_then(|v| v.as_bool()).unwrap_or(false),
                no_cache: args.get("no_cache").and_then(|v| v.as_bool()).unwrap_or(false),
                json: true,
            };
            match run_price_item_text(&item_text, &p_args, &league, &ctx.state_dir, &ctx.data_dir) {
                Ok(raw_json) => {
                    let parsed: Value =
                        serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({ "raw": raw_json }));
                    structured_tool_ok(parsed)
                }
                Err(e) => structured_tool_error(
                    "trade_price_failed",
                    e.to_string(),
                    name,
                    &["pcb_advise", "pcb_prices"],
                ),
            }
        }
        "pcb_recipes" => {
            let r_args = RecipesArgs {
                slot: arg_str(args, "slot"),
                league: Some(league.clone()),
                live: args.get("live").and_then(|v| v.as_bool()).unwrap_or(false),
                no_cache: args.get("no_cache").and_then(|v| v.as_bool()).unwrap_or(false),
                urls: false,
                json: true,
                validate: args.get("validate").and_then(|v| v.as_bool()).unwrap_or(false),
                catalog: None,
            };
            match run_recipes(&r_args, &league, &ctx.state_dir, &ctx.data_dir) {
                Ok(raw_json) => {
                    let parsed: Value =
                        serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({ "raw": raw_json }));
                    structured_tool_ok(parsed)
                }
                Err(e) => structured_tool_error(
                    "recipes_failed",
                    e.to_string(),
                    name,
                    &["pcb_prices", "pcb_advise"],
                ),
            }
        }
        "pcb_regex" => {
            let catalog = match arg_str(args, "catalog").as_deref() {
                Some("tablet") => RegexCatalogArg::Tablet,
                _ => RegexCatalogArg::Waystone,
            };
            let r_args = RegexArgs {
                avoid: arg_str_vec(args, "avoid"),
                want: arg_str_vec(args, "want"),
                min_tier: args.get("min_tier").and_then(|v| v.as_u64()).map(|n| n as u32),
                min_rarity: args.get("min_rarity").and_then(|v| v.as_u64()).map(|n| n as u32),
                min_pack_size: args
                    .get("min_pack_size")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32),
                min_revives: args.get("min_revives").and_then(|v| v.as_u64()).map(|n| n as u32),
                round10: args.get("round10").and_then(|v| v.as_bool()).unwrap_or(false),
                max_len: args
                    .get("max_len")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(50)
                    .clamp(10, 500) as usize,
                catalog,
                list: args.get("list").and_then(|v| v.as_bool()).unwrap_or(false),
                json: true,
            };
            match run_regex(&r_args, &ctx.data_dir) {
                Ok(raw_json) => {
                    let parsed: Value =
                        serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({ "raw": raw_json }));
                    structured_tool_ok(parsed)
                }
                Err(e) => structured_tool_error("regex_failed", e.to_string(), name, &["pcb_regex"]),
            }
        }
        "pcb_sales" => {
            let s_args = SalesArgs {
                refresh: args.get("refresh").and_then(|v| v.as_bool()).unwrap_or(false),
                limit: args.get("limit").and_then(|v| v.as_u64()).unwrap_or(25) as usize,
                league: Some(league.clone()),
                json: true,
                no_auto_login: true,
            };
            match run_sales(
                &s_args,
                &league,
                ctx.explicit_state_dir.as_deref(),
                &ctx.state_dir,
            ) {
                Ok(raw_json) => {
                    let parsed: Value =
                        serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({ "raw": raw_json }));
                    structured_tool_ok(parsed)
                }
                Err(e) => structured_tool_error(
                    "sales_failed",
                    e.to_string(),
                    name,
                    &["pcb_merchant", "pcb_prices"],
                ),
            }
        }
        "pcb_merchant" => {
            let m_args = MerchantArgs {
                league: league.clone(),
                state_dir: ctx.explicit_state_dir.clone(),
                data_dir: ctx.data_dir.clone(),
                refresh: args.get("refresh").and_then(|v| v.as_bool()).unwrap_or(false),
                force: false,
                cached: args.get("cached").and_then(|v| v.as_bool()).unwrap_or(false),
                account: arg_str(args, "account"),
                tab: arg_str(args, "tab"),
                playbook: args.get("playbook").and_then(|v| v.as_bool()).unwrap_or(false),
                min_net: args.get("min_net").and_then(|v| v.as_f64()).unwrap_or(0.0),
                json: true,
            };
            match run_merchant(&m_args) {
                Ok(raw_json) => {
                    let parsed: Value =
                        serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({ "raw": raw_json }));
                    structured_tool_ok(parsed)
                }
                Err(e) => structured_tool_error(
                    "merchant_failed",
                    e.to_string(),
                    name,
                    &["pcb_sales", "pcb_prices"],
                ),
            }
        }
        "pcb_prices" => {
            let refresh = args.get("refresh").and_then(|v| v.as_bool()).unwrap_or(false);
            let search = arg_str(args, "search").map(|s| s.to_ascii_lowercase());
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let ninja = NinjaClient::new(ctx.state_dir.join("ninja"));
            let book = if refresh {
                match ninja.fetch_book(&league, true) {
                    Ok(b) => b,
                    Err(e) => {
                        return structured_tool_error(
                            "prices_fetch_failed",
                            e.to_string(),
                            name,
                            &["pcb_prices"],
                        );
                    }
                }
            } else {
                ninja.load_cached_book(&league)
            };
            let mut entries: Vec<_> = book.by_name.iter().collect();
            if let Some(ref q) = search {
                entries.retain(|(n, _)| n.to_ascii_lowercase().contains(q));
            }
            entries.sort_by(|a, b| b.1.divine.total_cmp(&a.1.divine));
            let items: Vec<Value> = entries
                .into_iter()
                .take(limit)
                .map(|(n, p)| {
                    json!({
                        "name": n,
                        "divine": p.divine,
                        "exalted": p.exalted,
                        "chaos": p.chaos,
                        "category": p.category,
                        "listings": p.listings,
                        "price_outlier": p.price_outlier,
                        "thin_liquidity": p.thin_liquidity,
                        "cx_divine": p.cx_divine,
                        "cx_volume_units": p.cx_volume_units,
                    })
                })
                .collect();
            structured_tool_ok(json!({
                "league": book.league,
                "fetched_at": book.fetched_at,
                "ex_per_div": book.ex_per_div,
                "chaos_per_div": book.chaos_per_div,
                "total_items": book.by_name.len(),
                "returned": items.len(),
                "items": items,
            }))
        }
        "pcb_odds" => {
            let Some(slot) = arg_str(args, "slot") else {
                return structured_tool_error(
                    "invalid_arguments",
                    "Missing required `slot` string (e.g. 'Boots (INT)').",
                    name,
                    &["pcb_sweetspot"],
                );
            };
            let target = arg_str_vec(args, "target");
            if target.is_empty() {
                return structured_tool_error(
                    "invalid_arguments",
                    "Missing required non-empty `target` array.",
                    name,
                    &["pcb_sweetspot"],
                );
            }
            let o_args = OddsArgs {
                slot,
                target,
                ilvl: args.get("ilvl").and_then(|v| v.as_u64()).unwrap_or(82) as u8,
                grade: parse_grade(arg_str(args, "grade").as_deref()),
                mechanic: parse_mechanic(arg_str(args, "mechanic").as_deref()),
                side: parse_side(arg_str(args, "side").as_deref()),
                block: arg_str_vec(args, "block"),
                two_draw: args.get("two_draw").and_then(|v| v.as_bool()).unwrap_or(false),
                cost_div: args.get("cost_div").and_then(|v| v.as_f64()),
                max_tier: args.get("max_tier").and_then(|v| v.as_u64()).map(|n| n as u8),
                echoes: args.get("echoes").and_then(|v| v.as_u64()).unwrap_or(0) as u8,
                choices: args.get("choices").and_then(|v| v.as_u64()).unwrap_or(3) as u8,
                open_prefixes: None,
                open_suffixes: None,
                side_split: false,
                essence_family: None,
                bloodvial_total: 10,
                bloodvial_hits: 1,
                bloodvial_min_ilvl: 65,
                league: Some(league.clone()),
                poe2db: None,
                json: true,
            };
            match run_odds(
                &o_args,
                &league,
                ctx.explicit_state_dir.as_deref(),
                &ctx.state_dir,
                &ctx.data_dir,
            ) {
                Ok(raw_json) => {
                    let parsed: Value =
                        serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({ "raw": raw_json }));
                    structured_tool_ok(parsed)
                }
                Err(e) => structured_tool_error(
                    "odds_failed",
                    e.to_string(),
                    name,
                    &["pcb_sweetspot", "pcb_legal_moves"],
                ),
            }
        }
        "pcb_sweetspot" => {
            let Some(slot) = arg_str(args, "slot") else {
                return structured_tool_error(
                    "invalid_arguments",
                    "Missing required `slot` string (e.g. 'Boots (INT)').",
                    name,
                    &["pcb_odds"],
                );
            };
            let target = arg_str_vec(args, "target");
            if target.is_empty() {
                return structured_tool_error(
                    "invalid_arguments",
                    "Missing required non-empty `target` array.",
                    name,
                    &["pcb_odds"],
                );
            }
            let sw_args = SweetspotArgs {
                slot,
                target,
                side: parse_side(arg_str(args, "side").as_deref()),
                min_ilvl: args.get("min_ilvl").and_then(|v| v.as_u64()).unwrap_or(1) as u8,
                max_ilvl: args.get("max_ilvl").and_then(|v| v.as_u64()).unwrap_or(84) as u8,
                grade: parse_grade(arg_str(args, "grade").as_deref()).unwrap_or(GradeArg::Normal),
                max_tier: args.get("max_tier").and_then(|v| v.as_u64()).map(|n| n as u8),
                block: arg_str_vec(args, "block"),
                two_draw: args.get("two_draw").and_then(|v| v.as_bool()).unwrap_or(false),
                side_split: false,
                cost_div: args.get("cost_div").and_then(|v| v.as_f64()),
                league: Some(league.clone()),
                poe2db: None,
                json: true,
            };
            match run_sweetspot(
                &sw_args,
                &league,
                ctx.explicit_state_dir.as_deref(),
                &ctx.data_dir,
            ) {
                Ok(raw_json) => {
                    let parsed: Value =
                        serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({ "raw": raw_json }));
                    structured_tool_ok(parsed)
                }
                Err(e) => structured_tool_error(
                    "sweetspot_failed",
                    e.to_string(),
                    name,
                    &["pcb_odds"],
                ),
            }
        }
        "pcb_filter_audit" => {
            let filter_text = match read_text_or_file(args, "filter_text", "file") {
                Ok(t) => t,
                Err(msg) => {
                    return structured_tool_error("invalid_arguments", msg, name, &["pcb_prices"]);
                }
            };
            let report = audit_filter(&filter_text);
            let val = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
            structured_tool_ok(val)
        }
        "pcb_check_crafting_claim" => {
            let Some(claim) = arg_str(args, "claim")
                .or_else(|| arg_str(args, "text"))
                .or_else(|| arg_str(args, "plan"))
            else {
                return structured_tool_error(
                    "invalid_arguments",
                    "Missing required `claim` string to verify against PoE2 1.0.1 crafting laws.",
                    name,
                    &["pcb_legal_moves", "pcb_advise"],
                );
            };
            let report = check_crafting_claim(&claim);
            let val = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
            structured_tool_ok(val)
        }
        unknown => structured_tool_error(
            "unknown_tool",
            format!("Unknown tool `{unknown}`."),
            unknown,
            &[
                "pcb_advise",
                "pcb_legal_moves",
                "pcb_check_crafting_claim",
                "pcb_price_item",
                "pcb_recipes",
                "pcb_regex",
                "pcb_sales",
                "pcb_merchant",
                "pcb_prices",
                "pcb_odds",
                "pcb_sweetspot",
                "pcb_filter_audit",
            ],
        ),
    }
}

/// Handle a single JSON-RPC 2.0 line and return an optional JSON-RPC response object.
/// Notifications (messages without `"id"` or `notifications/*`) return `None`.
pub fn handle_jsonrpc_line(line: &str, ctx: &McpContext) -> Option<Value> {
    let trimmed = line.trim().trim_start_matches('\u{FEFF}').trim();
    if trimmed.is_empty() {
        return None;
    }

    let req: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32700,
                    "message": format!("Parse error: {e}")
                }
            }));
        }
    };

    let Some(obj) = req.as_object() else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request: expected JSON object" }
        }));
    };

    let method = match obj.get("method").and_then(|m| m.as_str()) {
        Some(m) => m,
        None => {
            let id = obj.get("id").cloned().unwrap_or(Value::Null);
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32600, "message": "Invalid Request: missing `method`" }
            }));
        }
    };

    let id_opt = obj.get("id").cloned();
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    // JSON-RPC notifications have no `id` (or are explicit `notifications/*`) -> never reply!
    if method == "notifications/initialized" || method.starts_with("notifications/") || id_opt.is_none()
    {
        return None;
    }
    let id = id_opt.unwrap_or(Value::Null);

    match method {
        "initialize" => {
            let client_ver = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(MCP_PROTOCOL_LATEST);
            let negotiated = match client_ver {
                MCP_PROTOCOL_LATEST => MCP_PROTOCOL_LATEST,
                MCP_PROTOCOL_LEGACY => MCP_PROTOCOL_LEGACY,
                _ => MCP_PROTOCOL_LATEST,
            };
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {},
                        "resources": { "subscribe": false, "listChanged": false },
                        "prompts": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "poe2-crafting-bench",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "You are connected to PoE2 Crafting Bench for Path of Exile 2 1.0.1 (Conquerors of Wraeclast). Read the `pcb://crafting-laws` resource BEFORE proposing any PoE2 craft. ALWAYS verify legal moves with `pcb_legal_moves` / `pcb_advise` and validate any free-text crafting plan with `pcb_check_crafting_claim` — NEVER fall back on PoE1 crafting habits (no Crafting Bench, no Alteration/Scouring/Fusing/Chromatic, no Recombinator, no Metamods, no Prismatic Catalyst, no Omen of Homogenising)."
                }
            }))
        }
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": tool_definitions()
            }
        })),
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(|v| v.as_str()) else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32602,
                        "message": "Invalid params: `tools/call` requires string `name`"
                    }
                }));
            };
            let tool_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let result = dispatch_tool(tool_name, &tool_args, ctx);
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result
            }))
        }
        "resources/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "resources": resource_definitions()
            }
        })),
        "resources/read" => {
            let Some(uri) = params.get("uri").and_then(|v| v.as_str()) else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32602,
                        "message": "Invalid params: `resources/read` requires string `uri`"
                    }
                }));
            };
            match read_resource(uri) {
                Ok(result) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result
                })),
                Err(message) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32602,
                        "message": message
                    }
                })),
            }
        }
        "prompts/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "prompts": prompt_definitions()
            }
        })),
        "prompts/get" => {
            let Some(prompt_name) = params.get("name").and_then(|v| v.as_str()) else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32602,
                        "message": "Invalid params: `prompts/get` requires string `name`"
                    }
                }));
            };
            let prompt_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match get_prompt(prompt_name, &prompt_args) {
                Ok(result) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result
                })),
                Err(message) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32602,
                        "message": message
                    }
                })),
            }
        }
        other => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: `{other}`")
            }
        })),
    }
}

/// Run the newline-delimited JSON-RPC 2.0 MCP stdio loop on any reader/writer pair.
pub fn run_stdio_loop<R: BufRead, W: Write>(
    reader: R,
    mut writer: W,
    ctx: &McpContext,
) -> Result<()> {
    for line_res in reader.lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[pcb mcp] stdin read error: {e}");
                break;
            }
        };
        if let Some(resp) = handle_jsonrpc_line(&line, ctx) {
            let encoded = serde_json::to_string(&resp)?;
            writeln!(writer, "{encoded}")?;
            writer.flush()?;
        }
    }
    Ok(())
}

/// Entrypoint for `pcb mcp [--print-config]`.
pub fn run_mcp(args: &McpArgs, ctx: &McpContext) -> Result<()> {
    if args.print_config {
        let out = render_print_config(
            &ctx.data_dir,
            ctx.explicit_state_dir.as_deref(),
            args.league.as_deref(),
        )?;
        println!("{out}");
        return Ok(());
    }
    eprintln!(
        "[pcb mcp] PoE2 Crafting Bench MCP server v{} ready (league: {})",
        env!("CARGO_PKG_VERSION"),
        ctx.default_league
    );
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    run_stdio_loop(stdin.lock(), stdout.lock(), ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx() -> McpContext {
        let tmp = std::env::temp_dir().join(format!("pcb_mcp_test_{}", std::process::id()));
        McpContext {
            default_league: "Conquerors of Wraeclast".to_string(),
            explicit_state_dir: Some(tmp.clone()),
            state_dir: tmp,
            data_dir: PathBuf::from("data"),
        }
    }

    #[test]
    fn handshake_ping_notifications_and_tools_list_conform_to_mcp() {
        let ctx = test_ctx();

        // 1. initialize with 2025-06-18
        let r1 = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            &ctx,
        )
        .expect("init response");
        assert_eq!(r1["id"], 1);
        assert_eq!(r1["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r1["result"]["serverInfo"]["name"], "poe2-crafting-bench");
        assert!(r1["result"]["capabilities"]["tools"].is_object());
        assert_eq!(r1["result"]["capabilities"]["resources"]["subscribe"], false);
        assert_eq!(r1["result"]["capabilities"]["resources"]["listChanged"], false);
        assert_eq!(r1["result"]["capabilities"]["prompts"]["listChanged"], false);
        let instructions = r1["result"]["instructions"]
            .as_str()
            .expect("initialize instructions");
        assert!(instructions.contains("pcb://crafting-laws"));
        assert!(instructions.contains("pcb_check_crafting_claim"));

        // 2. initialize with legacy 2024-11-05
        let r_leg = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            &ctx,
        )
        .expect("legacy init response");
        assert_eq!(r_leg["result"]["protocolVersion"], "2024-11-05");

        // 3. notifications/initialized emits NO stdout response
        assert!(
            handle_jsonrpc_line(
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                &ctx
            )
            .is_none()
        );

        // 4. ping
        let r_ping = handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#, &ctx)
            .expect("ping response");
        assert_eq!(r_ping["result"], json!({}));

        // 5. tools/list contains all 12 typed tools with ToolAnnotations
        let r_list =
            handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":4,"method":"tools/list"}"#, &ctx)
                .expect("tools/list response");
        let tools = r_list["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 12);
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "pcb_advise",
            "pcb_legal_moves",
            "pcb_check_crafting_claim",
            "pcb_price_item",
            "pcb_recipes",
            "pcb_regex",
            "pcb_sales",
            "pcb_merchant",
            "pcb_prices",
            "pcb_odds",
            "pcb_sweetspot",
            "pcb_filter_audit",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
        for t in tools {
            assert_eq!(t["annotations"]["readOnlyHint"], Value::Bool(true));
            assert_eq!(t["annotations"]["idempotentHint"], Value::Bool(true));
            assert!(t["inputSchema"].is_object());
        }
    }

    #[test]
    fn tools_call_filter_audit_and_structured_error_envelope() {
        let ctx = test_ctx();

        // Successful tool call: pcb_filter_audit inline text
        let req = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "pcb_filter_audit",
                "arguments": {
                    "filter_text": "Show\n    BaseType == \"Crimson Copper\"\n    SetFontSize 40\n"
                }
            }
        });
        let resp = handle_jsonrpc_line(&req.to_string(), &ctx).expect("audit response");
        assert_eq!(resp["result"]["isError"], false);
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).expect("valid JSON text");
        assert_eq!(parsed["healthy"], false);
        assert!(parsed["error_count"].as_u64().unwrap() >= 1);

        // Structured error envelope on missing params / unknown tool
        let bad_req = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "pcb_does_not_exist",
                "arguments": {}
            }
        });
        let err_resp = handle_jsonrpc_line(&bad_req.to_string(), &ctx).expect("error response");
        assert_eq!(err_resp["result"]["isError"], true);
        let err_txt = err_resp["result"]["content"][0]["text"].as_str().unwrap();
        let err_obj: Value = serde_json::from_str(err_txt).expect("valid error JSON");
        assert_eq!(err_obj["error"], "unknown_tool");
        assert_eq!(err_obj["tool"], "pcb_does_not_exist");
        assert!(err_obj["next_tools"].as_array().is_some_and(|a| !a.is_empty()));
    }

    #[test]
    fn response_budgeter_enforces_60kb_and_always_preserves_valid_json() {
        let big_items: Vec<Value> = (0..1500)
            .map(|i| {
                json!({
                    "id": i,
                    "name": format!("Item Entry #{i:04}"),
                    "note": "x".repeat(80),
                })
            })
            .collect();
        let payload = json!({
            "league": "Conquerors of Wraeclast",
            "items": big_items
        });
        let raw_len = serde_json::to_string(&payload).unwrap().len();
        assert!(raw_len > MAX_RESPONSE_BYTES);

        let budgeted = budget_json_response(payload, MAX_RESPONSE_BYTES);
        assert!(
            budgeted.len() <= MAX_RESPONSE_BYTES,
            "budgeted len {} exceeded {}",
            budgeted.len(),
            MAX_RESPONSE_BYTES
        );
        let parsed: Value = serde_json::from_str(&budgeted).expect("budgeted output MUST be valid JSON");
        assert_eq!(parsed["_truncated"], true);
        assert_eq!(parsed["_original_bytes"], raw_len);
        assert!(parsed["items"].as_array().is_some_and(|a| !a.is_empty()));
    }

    #[test]
    fn stdio_loop_handles_multi_message_stream_cleanly() {
        let ctx = test_ctx();
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n"
        );
        let mut out = Vec::new();
        run_stdio_loop(input.as_bytes(), &mut out, &ctx).unwrap();
        let out_str = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = out_str.lines().collect();
        assert_eq!(lines.len(), 2, "notification must produce 0 lines: {out_str}");
        let v1: Value = serde_json::from_str(lines[0]).unwrap();
        let v2: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(v1["id"], 1);
        assert_eq!(v2["id"], 2);
    }

    #[test]
    fn print_config_emits_valid_mcp_servers_json() {
        let cfg_str = render_print_config(Path::new("data"), None, None).unwrap();
        let cfg: Value = serde_json::from_str(&cfg_str).unwrap();
        let srv = &cfg["mcpServers"]["poe2-crafting-bench"];
        assert!(srv["command"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(srv["args"].as_array().unwrap().contains(&json!("mcp")));
    }

    #[test]
    fn resources_list_and_read_work_and_reject_unknown_uri() {
        let ctx = test_ctx();

        let r_list = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":20,"method":"resources/list"}"#,
            &ctx,
        )
        .expect("resources/list");
        let resources = r_list["result"]["resources"].as_array().unwrap();
        assert_eq!(resources.len(), 2);
        let uris: Vec<&str> = resources
            .iter()
            .filter_map(|r| r["uri"].as_str())
            .collect();
        assert!(uris.contains(&"pcb://crafting-laws"));
        assert!(uris.contains(&"pcb://poe1-crafting-traps"));

        let r_laws = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":21,"method":"resources/read","params":{"uri":"pcb://crafting-laws"}}"#,
            &ctx,
        )
        .expect("resources/read crafting-laws");
        assert_eq!(r_laws["result"]["contents"][0]["mimeType"], "text/markdown");
        let laws_text = r_laws["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(laws_text.contains("PoE2 `1.0.1`"));
        assert!(laws_text.contains("Family Retention"));

        let r_traps = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":22,"method":"resources/read","params":{"uri":"pcb://poe1-crafting-traps"}}"#,
            &ctx,
        )
        .expect("resources/read poe1-crafting-traps");
        assert_eq!(r_traps["result"]["contents"][0]["mimeType"], "application/json");
        let traps_json: Value =
            serde_json::from_str(r_traps["result"]["contents"][0]["text"].as_str().unwrap())
                .expect("valid traps JSON");
        assert_eq!(traps_json["patch"], "1.0.1");
        assert!(traps_json["rule_count"].as_u64().unwrap() >= 25);

        let r_bad = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":23,"method":"resources/read","params":{"uri":"pcb://does-not-exist"}}"#,
            &ctx,
        )
        .expect("unknown resource error");
        assert_eq!(r_bad["error"]["code"], -32602);
    }

    #[test]
    fn prompts_list_and_get_work_and_validate_arguments() {
        let ctx = test_ctx();

        let r_list = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":30,"method":"prompts/list"}"#,
            &ctx,
        )
        .expect("prompts/list");
        let prompts = r_list["result"]["prompts"].as_array().unwrap();
        assert_eq!(prompts.len(), 2);
        let names: Vec<&str> = prompts
            .iter()
            .filter_map(|p| p["name"].as_str())
            .collect();
        assert!(names.contains(&"poe2_craft_plan"));
        assert!(names.contains(&"poe2_verify_craft"));

        let r_plan = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":31,"method":"prompts/get","params":{"name":"poe2_craft_plan","arguments":{"item_text":"Rarity: Rare\nSorcerer Boots"}}}"#,
            &ctx,
        )
        .expect("poe2_craft_plan");
        let msg = r_plan["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(msg.contains("pcb_legal_moves"));
        assert!(msg.contains("pcb_advise"));
        assert!(msg.contains("pcb_check_crafting_claim"));
        assert!(msg.contains("Sorcerer Boots"));

        let r_verify = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":32,"method":"prompts/get","params":{"name":"poe2_verify_craft","arguments":{"plan":"Use Omen of the Sovereign on a Preserved Rib"}}}"#,
            &ctx,
        )
        .expect("poe2_verify_craft");
        let v_msg = r_verify["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(v_msg.contains("pcb_check_crafting_claim"));
        assert!(v_msg.contains("Preserved Rib"));

        let r_missing = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":33,"method":"prompts/get","params":{"name":"poe2_verify_craft","arguments":{}}}"#,
            &ctx,
        )
        .expect("missing plan error");
        assert_eq!(r_missing["error"]["code"], -32602);

        let r_unknown = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":34,"method":"prompts/get","params":{"name":"no_such_prompt"}}"#,
            &ctx,
        )
        .expect("unknown prompt error");
        assert_eq!(r_unknown["error"]["code"], -32602);
    }

    #[test]
    fn tools_call_check_crafting_claim_catches_traps_and_passes_valid_plan() {
        let ctx = test_ctx();

        let bad_req = json!({
            "jsonrpc": "2.0",
            "id": 40,
            "method": "tools/call",
            "params": {
                "name": "pcb_check_crafting_claim",
                "arguments": {
                    "claim": "Scour and alt spam this ring, then apply Prismatic Catalyst."
                }
            }
        });
        let resp = handle_jsonrpc_line(&bad_req.to_string(), &ctx).expect("claim check response");
        assert_eq!(resp["result"]["isError"], false);
        let parsed: Value =
            serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["patch"], "1.0.1");
        assert_eq!(parsed["clean"], false);
        assert!(parsed["violation_count"].as_u64().unwrap() >= 3);

        let good_req = json!({
            "jsonrpc": "2.0",
            "id": 41,
            "method": "tools/call",
            "params": {
                "name": "pcb_check_crafting_claim",
                "arguments": {
                    "claim": "PoE2 has no Recombinator. Apply Bloodvial of Eldra to an ilvl 82 Focus."
                }
            }
        });
        let resp_ok = handle_jsonrpc_line(&good_req.to_string(), &ctx).expect("clean claim response");
        assert_eq!(resp_ok["result"]["isError"], false);
        let parsed_ok: Value =
            serde_json::from_str(resp_ok["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(parsed_ok["clean"], true);
        assert_eq!(parsed_ok["violation_count"], 0);
    }

    #[test]
    fn stdio_loop_and_handler_strip_leading_utf8_bom() {
        let ctx = test_ctx();

        // Direct handler with leading UTF-8 BOM char
        let bom_init = "\u{FEFF}{\"jsonrpc\":\"2.0\",\"id\":101,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\"}}";
        let resp = handle_jsonrpc_line(bom_init, &ctx).expect("BOM init must succeed");
        assert_eq!(resp["id"], 101);
        assert!(resp.get("error").is_none(), "must not return -32700: {resp}");
        assert_eq!(resp["result"]["protocolVersion"], "2025-06-18");

        // Full stdio loop with raw PowerShell UTF-8 BOM bytes (0xEF 0xBB 0xBF)
        let mut raw_stream: Vec<u8> = Vec::new();
        raw_stream.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        raw_stream.extend_from_slice(br#"{"jsonrpc":"2.0","id":102,"method":"ping"}"#);
        raw_stream.push(b'\n');

        let mut out = Vec::new();
        run_stdio_loop(raw_stream.as_slice(), &mut out, &ctx).unwrap();
        let out_str = String::from_utf8(out).unwrap();
        let parsed: Value = serde_json::from_str(out_str.trim()).expect("valid JSON-RPC response");
        assert_eq!(parsed["id"], 102);
        assert_eq!(parsed["result"], json!({}));
    }
}
