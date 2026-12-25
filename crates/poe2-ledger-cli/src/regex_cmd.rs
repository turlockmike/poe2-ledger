//! `pcb regex`: 0-false-positive Waystone / Tablet stash-search regex compiler CLI.

use anyhow::{Context, Result};
use clap::{Args, ValueEnum};
use poe2_core::waystones::{
    TabletCatalog, WaystoneCatalog, WaystoneRegexRequest, compile_tablet_regex,
    compile_waystone_regex,
};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RegexCatalogArg {
    Waystone,
    Tablet,
}

#[derive(Args, Debug, Clone)]
pub struct RegexArgs {
    /// Comma-separated mod queries to EXCLUDE (`!"..."`) — matches stat IDs or mod substrings.
    #[arg(long, value_delimiter = ',')]
    pub avoid: Vec<String>,
    /// Comma-separated mod queries to REQUIRE (`"..."`) — matches stat IDs or mod substrings.
    #[arg(long, value_delimiter = ',')]
    pub want: Vec<String>,
    /// Minimum Waystone tier (e.g. `--min-tier 15`).
    #[arg(long)]
    pub min_tier: Option<u32>,
    /// Minimum Waystone Item Rarity % (e.g. `--min-rarity 85`).
    #[arg(long)]
    pub min_rarity: Option<u32>,
    /// Minimum Monster Pack Size % (e.g. `--min-pack-size 30`).
    #[arg(long)]
    pub min_pack_size: Option<u32>,
    /// Minimum Revives Available (e.g. `--min-revives 2`).
    #[arg(long)]
    pub min_revives: Option<u32>,
    /// Round >= 10 numeric floors down to nearest 10 to save characters.
    #[arg(long)]
    pub round10: bool,
    /// Character budget (`50` for PoE2 stash box, `250` for extended search).
    #[arg(long, default_value_t = 50)]
    pub max_len: usize,
    /// Catalog to compile against (`waystone` or `tablet`).
    #[arg(long, value_enum, default_value_t = RegexCatalogArg::Waystone)]
    pub catalog: RegexCatalogArg,
    /// List available catalog mods instead of compiling a regex.
    #[arg(long)]
    pub list: bool,
    /// Emit structured JSON output.
    #[arg(long)]
    pub json: bool,
}

pub fn run_regex(args: &RegexArgs, data_dir: &Path) -> Result<String> {
    let req = WaystoneRegexRequest {
        avoid: args
            .avoid
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        want: args
            .want
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        min_tier: args.min_tier,
        min_rarity: args.min_rarity,
        min_pack_size: args.min_pack_size,
        min_revives: args.min_revives,
        round10: args.round10,
        max_len: args.max_len,
    };

    match args.catalog {
        RegexCatalogArg::Waystone => {
            let path = data_dir.join("waystones").join("mods.json");
            let cat = WaystoneCatalog::load(&path)
                .with_context(|| format!("failed to load {}", path.display()))?;
            if args.list {
                if args.json {
                    let entries: Vec<_> = cat
                        .mod_entries()
                        .into_iter()
                        .map(|(stat, text)| serde_json::json!({ "stat": stat, "text": text }))
                        .collect();
                    return Ok(serde_json::to_string_pretty(&entries)?);
                }
                let mut out = String::new();
                for (stat, text) in cat.mod_entries() {
                    out.push_str(&format!("{stat:48} {text}\n"));
                }
                return Ok(out);
            }
            let compiled = compile_waystone_regex(&cat, &req);
            format_compiled(&compiled, args.json)
        }
        RegexCatalogArg::Tablet => {
            let path = data_dir.join("tablets").join("mods.json");
            let cat = TabletCatalog::load(&path)
                .with_context(|| format!("failed to load {}", path.display()))?;
            if args.list {
                if args.json {
                    let entries: Vec<_> = cat
                        .mod_entries()
                        .into_iter()
                        .map(|(stat, text)| serde_json::json!({ "stat": stat, "text": text }))
                        .collect();
                    return Ok(serde_json::to_string_pretty(&entries)?);
                }
                let mut out = String::new();
                for (stat, text) in cat.mod_entries() {
                    out.push_str(&format!("{stat:48} {text}\n"));
                }
                return Ok(out);
            }
            let compiled = compile_tablet_regex(&cat, &req);
            format_compiled(&compiled, args.json)
        }
    }
}

fn format_compiled(compiled: &poe2_core::waystones::CompiledRegex, json: bool) -> Result<String> {
    if json {
        return Ok(serde_json::to_string_pretty(compiled)?);
    }
    let mut out = String::new();
    out.push_str(&format!("{}\n", compiled.regex));
    out.push_str(&format!(
        "Length: {}/{} chars | False positives: {} | Budget: {}\n",
        compiled.length,
        compiled.max_len,
        compiled.false_positives.len(),
        if compiled.within_budget { "OK" } else { "TRIMMED" }
    ));
    if !compiled.matched_avoid.is_empty() {
        out.push_str(&format!("Avoided ({}):\n", compiled.matched_avoid.len()));
        for m in &compiled.matched_avoid {
            out.push_str(&format!("  - {m}\n"));
        }
    }
    if !compiled.matched_want.is_empty() {
        out.push_str(&format!("Wanted ({}):\n", compiled.matched_want.len()));
        for m in &compiled.matched_want {
            out.push_str(&format!("  + {m}\n"));
        }
    }
    if !compiled.dropped_avoid.is_empty() {
        out.push_str(&format!(
            "Dropped to fit {} chars ({}):\n",
            compiled.max_len,
            compiled.dropped_avoid.len()
        ));
        for d in &compiled.dropped_avoid {
            out.push_str(&format!("  ! {d}\n"));
        }
    }
    if !compiled.unmatched_queries.is_empty() {
        out.push_str(&format!(
            "Unmatched queries: {}\n",
            compiled.unmatched_queries.join(", ")
        ));
    }
    Ok(out)
}
