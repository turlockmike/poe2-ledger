//! Warm `pob2 serve --stdio` JSON-RPC bridge for instant `Ctrl+C` item upgrade simulations,
//! equipped-gear inspection, lightweight passive tree snapshots, and 1-click "Equip to Build".

use crate::models::{HudUpgradeCard, UpgradeVerdict};
use crate::rare::{ClipboardItem, parse_clipboard_item};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildFileEntry {
    pub name: String,
    pub path: PathBuf,
    pub source_kind: String, // "pob2_xml" | "ggg_json" | "build_planner"
    pub modified_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BuildGearItem {
    pub slot: String,
    pub name: String,
    pub base: String,
    pub rarity: String,
    #[serde(default)]
    pub lines: Vec<String>,
}

/// One non-destructive in-session equipment swap staged in `Pob2Client` before saving XML to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EquippedSwap {
    pub slot: String,
    pub item_title: String,
    pub item_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_item_title: Option<String>,
}

/// Derive deduplicated dirty slot names in first-modified order from an in-session swap stack.
pub fn dirty_slots_from_swaps(swaps: &[EquippedSwap]) -> Vec<String> {
    let mut out = Vec::new();
    for sw in swaps {
        if !out.iter().any(|s| s == &sw.slot) {
            out.push(sw.slot.clone());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TreePreviewNode {
    pub id: u32,
    pub x: f32,
    pub y: f32,
    /// `0` = normal, `1` = notable, `2` = keystone, `3` = jewel_socket, `4` = class_start/ascendancy
    pub kind: u8,
    pub allocated: bool,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BuildTreePreview {
    pub tree_version: String,
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
    pub nodes: Vec<TreePreviewNode>,
    /// `(node_a_idx, node_b_idx)` pairs into `nodes` for allocated path edges.
    pub allocated_edges: Vec<(usize, usize)>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadedBuildSnapshot {
    pub build_id: String,
    pub name: String,
    pub source: String,
    pub source_path: Option<String>,
    pub class: String,
    pub ascendancy: String,
    pub level: u32,
    pub main_skill: Option<String>,
    pub allocated_nodes: u32,
    pub dps: f64,
    pub dps_label: String,
    pub ehp: f64,
    pub life: f64,
    pub energy_shield: f64,
    pub armour: f64,
    pub evasion: f64,
    pub spirit: f64,
    pub fire_res: f64,
    pub cold_res: f64,
    pub lightning_res: f64,
    pub chaos_res: f64,
    pub str_stat: f64,
    pub dex_stat: f64,
    pub int_stat: f64,
    pub items: Vec<BuildGearItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree: Option<BuildTreePreview>,
    /// Unsaved in-session item swaps stacked on top of the loaded build (not yet saved to XML).
    #[serde(default)]
    pub pending_swaps: Vec<EquippedSwap>,
    /// Deduplicated equipment slot names modified in-session relative to disk.
    #[serde(default)]
    pub dirty_slots: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemSimOutcome {
    pub card: HudUpgradeCard,
    pub raw_item_text: String,
    pub item_class: String,
    pub rarity: String,
}

/// Discover `pob2.exe` from explicit config, beside the running executable, or common local locations.
pub fn discover_pob2_exe(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = configured
        && !raw.trim().is_empty()
    {
        let p = PathBuf::from(raw.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(cur) = std::env::current_exe()
        && let Some(dir) = cur.parent()
    {
        let beside = dir.join("pob2.exe");
        if beside.is_file() {
            return Some(beside);
        }
        // Check sibling `../pob2-core/target/release/pob2.exe` relative to repo checkout.
        for anc in dir.ancestors().take(4) {
            let sibling = anc
                .join("pob2-core")
                .join("target")
                .join("release")
                .join("pob2.exe");
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local).join("pob2").join("pob2.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Discover local PoB2 `.xml` builds, synced GGG character `.json` files, and PoE2 `.build` files.
pub fn discover_local_builds(state_dir: &Path) -> Vec<BuildFileEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let mut scan_dir = |dir: PathBuf, max_depth: usize| {
        collect_builds_recursive(&dir, 0, max_depth, &mut seen, &mut out);
    };

    // 1. Saved builds inside poe2-ledger state dir (including OAuth synced characters)
    scan_dir(state_dir.join("builds"), 1);

    // 2. Standard Path of Building (PoE2) Documents folder
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let docs = PathBuf::from(home).join("Documents");
        scan_dir(docs.join("Path of Building (PoE2)").join("Builds"), 2);
        scan_dir(
            docs.join("My Games")
                .join("Path of Exile 2")
                .join("BuildPlanner"),
            1,
        );
    }

    out.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| a.name.cmp(&b.name))
    });
    out.truncate(64);
    out
}

fn collect_builds_recursive(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<BuildFileEntry>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < max_depth {
                collect_builds_recursive(&path, depth + 1, max_depth, seen, out);
            }
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let source_kind = match ext.as_str() {
            "xml" => "pob2_xml",
            "json" => "ggg_json",
            "build" => "build_planner",
            _ => continue,
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Build")
            .trim_end_matches(".ggg")
            .to_string();
        let modified_ms = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        out.push(BuildFileEntry {
            name,
            path,
            source_kind: source_kind.to_string(),
            modified_ms,
        });
    }
}

/// Map a PoE2 `Ctrl+C` `Item Class:` string to candidate PoB2 equipment slot name(s).
pub fn candidate_slots_for_item_class(item_class: &str) -> &'static [&'static str] {
    let c = item_class.trim().to_ascii_lowercase();
    match c.as_str() {
        "helmets" => &["Helmet"],
        "body armours" => &["Body Armour"],
        "gloves" => &["Gloves"],
        "boots" => &["Boots"],
        "belts" => &["Belt"],
        "amulets" => &["Amulet"],
        "rings" => &["Ring 1", "Ring 2"],
        "shields" | "bucklers" | "foci" | "focuses" | "quivers" => &["Weapon 2"],
        "bows" | "crossbows" | "quarterstaves" | "staves" | "two hand swords"
        | "two hand axes" | "two hand maces" | "spears" | "talismans" => &["Weapon 1"],
        "wands" | "sceptres" | "one hand swords" | "one hand axes" | "one hand maces"
        | "daggers" | "claws" | "flails" => &["Weapon 1", "Weapon 2"],
        "charms" => &["Charm 1", "Charm 2", "Charm 3", "Charm 4", "Charm 5", "Charm 6"],
        "life flasks" | "mana flasks" => &["Flask 1", "Flask 2"],
        _ => &[],
    }
}

struct CachedTreeLayout {
    tree_version: String,
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
    nodes: Vec<(u32, f32, f32, u8, String)>,
    id_to_idx: HashMap<u32, usize>,
    edges: Vec<(u32, u32)>,
}

/// Persistent warm `pob2 serve --stdio` JSON-RPC client.
pub struct Pob2Client {
    exe_path: PathBuf,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    active_build_id: Option<String>,
    active_build_name: String,
    active_source_path: Option<String>,
    base_load_params: Option<Value>,
    swap_stack: Vec<EquippedSwap>,
    cached_layout: Option<CachedTreeLayout>,
    last_snapshot: Option<LoadedBuildSnapshot>,
    /// Baseline `(code, stat) -> deficit (limit - value)` before any item swap,
    /// so pre-existing uncapped resists or off-weapon-set requirements are never blamed on a new item.
    baseline_flags: HashMap<(String, String), f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlotWeightsResult {
    pub slot: String,
    pub league: String,
    pub trade_url: String,
    pub min_weight: f64,
    pub top_weights: Vec<(String, f64)>,
}

/// Discover `packs/poe2-1_0.pack` via `POB2_PACK`, beside `pob2.exe`, or in its repo root.
pub fn discover_pob2_pack_1_0(exe_path: &Path) -> Option<PathBuf> {
    if let Ok(env_pack) = std::env::var("POB2_PACK")
        && !env_pack.trim().is_empty()
    {
        let p = PathBuf::from(env_pack.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(parent) = exe_path.parent() {
        for cand in [
            parent.join("packs").join("poe2-1_0.pack"),
            parent.join("poe2-1_0.pack"),
        ] {
            if cand.is_file() {
                return Some(cand);
            }
        }
        if let Some(repo_root) = parent.parent().and_then(|p| p.parent()) {
            let p = repo_root.join("packs").join("poe2-1_0.pack");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local).join("pob2").join("packs").join("poe2-1_0.pack");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

impl Pob2Client {
    pub fn spawn(exe_path: &Path) -> Result<Self> {
        let mut cmd = Command::new(exe_path);
        cmd.args(["serve", "--stdio"]);
        if let Some(pack) = discover_pob2_pack_1_0(exe_path) {
            cmd.arg("--pack").arg(pack);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(parent) = exe_path.parent() {
            // Help pob2.exe find `packs/poe2-1_0.pack` when launched from `target/release/`
            if let Some(repo_root) = parent.parent().and_then(|p| p.parent())
                && repo_root.join("packs").is_dir()
            {
                cmd.current_dir(repo_root);
            } else {
                cmd.current_dir(parent);
            }
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn {}", exe_path.display()))?;
        let stdin = child.stdin.take().context("pob2 stdin missing")?;
        let stdout = BufReader::new(child.stdout.take().context("pob2 stdout missing")?);

        let mut client = Self {
            exe_path: exe_path.to_path_buf(),
            child,
            stdin,
            stdout,
            next_id: 1,
            active_build_id: None,
            active_build_name: String::new(),
            active_source_path: None,
            base_load_params: None,
            swap_stack: Vec::new(),
            cached_layout: None,
            last_snapshot: None,
            baseline_flags: HashMap::new(),
        };
        // Consume initial ready record (`{"id":0,"result":{...}}`)
        let mut ready_line = String::new();
        let n = client
            .stdout
            .read_line(&mut ready_line)
            .context("failed reading pob2 serve ready line")?;
        if n == 0 {
            bail!("pob2 serve exited immediately before ready handshake");
        }
        Ok(client)
    }

    pub fn exe_path(&self) -> &Path {
        &self.exe_path
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        let mut line = serde_json::to_string(&req)?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .with_context(|| format!("pob2 RPC write failed for {method}"))?;
        self.stdin.flush()?;

        loop {
            let mut resp_line = String::new();
            let n = self
                .stdout
                .read_line(&mut resp_line)
                .with_context(|| format!("pob2 RPC read failed for {method}"))?;
            if n == 0 {
                bail!("pob2 serve closed stdout while waiting for {method}");
            }
            let val: Value = serde_json::from_str(&resp_line)
                .with_context(|| format!("invalid JSON from pob2 serve for {method}"))?;
            // Skip asynchronous notifications (no matching id)
            let resp_id = val.get("id").and_then(|v| v.as_i64());
            if resp_id != Some(id) {
                continue;
            }
            if let Some(err) = val.get("error") {
                let code = err.get("code").and_then(|v| v.as_str()).unwrap_or("error");
                let msg = err
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown pob2 error");
                bail!("pob2 {method} error ({code}): {msg}");
            }
            return Ok(val.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    /// Load a local PoB2 `.xml`, GGG character `.json`, or `.build` planner file and return a full snapshot.
    pub fn load_build_file(&mut self, path: &Path) -> Result<LoadedBuildSnapshot> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("failed reading build file {}", path.display()))?;
        let display_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Build")
            .trim_end_matches(".ggg")
            .to_string();
        let trimmed = content.trim_start();
        let params = if trimmed.starts_with('<') {
            json!({ "xml": content, "name": display_name })
        } else if trimmed.starts_with('{') {
            // Distinguish GGG character JSON vs in-game `.build` planner JSON
            let parsed: Value = serde_json::from_str(&content)
                .with_context(|| format!("invalid JSON in {}", path.display()))?;
            let is_planner = parsed
                .get("passives")
                .is_some_and(|v| v.is_array())
                && parsed.get("character").is_none()
                && parsed.get("equipment").is_none()
                && parsed.get("class").is_none();
            if is_planner {
                json!({ "build": content, "name": display_name })
            } else {
                json!({ "json": content, "name": display_name })
            }
        } else {
            json!({ "code": content.trim(), "name": display_name })
        };
        self.load_with_params(params, display_name, Some(path.display().to_string()))
    }

    /// Load a raw PoB2 share code string (e.g. copied from PoB2 or pobb.in).
    pub fn load_share_code(
        &mut self,
        code: &str,
        name: Option<&str>,
    ) -> Result<LoadedBuildSnapshot> {
        let label = name.unwrap_or("Imported Build").to_string();
        let params = json!({ "code": code.trim(), "name": label });
        self.load_with_params(params, label, None)
    }

    /// Load raw GGG Character API JSON directly into `pob2-core`.
    pub fn load_ggg_character_json(
        &mut self,
        json_text: &str,
        name: &str,
        saved_path: Option<&Path>,
    ) -> Result<LoadedBuildSnapshot> {
        let params = json!({ "json": json_text, "name": name });
        self.load_with_params(
            params,
            name.to_string(),
            saved_path.map(|p| p.display().to_string()),
        )
    }

    fn load_with_params(
        &mut self,
        params: Value,
        display_name: String,
        source_path: Option<String>,
    ) -> Result<LoadedBuildSnapshot> {
        // Drop previous build so memory stays tiny
        if let Some(prev) = self.active_build_id.take() {
            let _ = self.call("drop", json!({ "build": prev }));
        }
        let res = self.call("load", params.clone())?;
        let build_id = res
            .get("build_id")
            .and_then(|v| v.as_str())
            .context("pob2 load missing build_id")?
            .to_string();
        self.active_build_id = Some(build_id);
        self.active_build_name = res
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&display_name)
            .to_string();
        self.active_source_path = source_path;
        self.base_load_params = Some(params);
        self.swap_stack.clear();
        self.refresh_snapshot()
    }

    /// Return the current unsaved in-session swap stack.
    pub fn swap_stack(&self) -> &[EquippedSwap] {
        &self.swap_stack
    }

    pub fn refresh_snapshot(&mut self) -> Result<LoadedBuildSnapshot> {
        let build_id = self
            .active_build_id
            .clone()
            .context("no active build loaded in pob2")?;
        let summary = self.call("summary", json!({ "build": build_id }))?;
        let inspect = self.call("inspect", json!({ "build": build_id }))?;
        let build_ref = summary.get("build").unwrap_or(&Value::Null);
        let player = summary.get("player").unwrap_or(&Value::Null);

        let f_stat = |k: &str| -> f64 {
            player.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0)
        };
        let minion = summary.get("minion").unwrap_or(&Value::Null);
        let m_stat = |k: &str| -> f64 {
            minion.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0)
        };
        let (dps, dps_label) = if f_stat("FullDPS") > 0.0 {
            (f_stat("FullDPS"), "Full DPS".to_string())
        } else if f_stat("CombinedDPS") > 0.0 {
            (f_stat("CombinedDPS"), "Combined DPS".to_string())
        } else if f_stat("TotalDPS") > 0.0 {
            (f_stat("TotalDPS"), "Total DPS".to_string())
        } else if m_stat("CombinedDPS") > 0.0 {
            (m_stat("CombinedDPS"), "Minion DPS".to_string())
        } else if m_stat("TotalDPS") > 0.0 {
            (m_stat("TotalDPS"), "Minion DPS".to_string())
        } else {
            (0.0, "Total DPS".to_string())
        };

        let mut items = Vec::new();
        if let Some(arr) = inspect.get("items").and_then(|v| v.as_array()) {
            for it in arr {
                let slot = it
                    .get("slot")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if slot.is_empty() || slot.starts_with("Jewel ") {
                    continue;
                }
                let name = it
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let base = it
                    .get("base")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let rarity = it
                    .get("rarity")
                    .and_then(|v| v.as_str())
                    .unwrap_or("NORMAL")
                    .to_string();
                let lines = it
                    .get("lines")
                    .and_then(|v| v.as_array())
                    .map(|larr| {
                        larr.iter()
                            .filter_map(|l| l.get("text").and_then(|t| t.as_str()))
                            .map(ToOwned::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                items.push(BuildGearItem {
                    slot,
                    name,
                    base,
                    rarity,
                    lines,
                });
            }
        }

        let tree_version = build_ref
            .get("treeVersion")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let tree = self.build_tree_preview(&build_id, &tree_version).ok();

        let snap = LoadedBuildSnapshot {
            build_id,
            name: self.active_build_name.clone(),
            source: build_ref
                .get("source")
                .and_then(|v| v.as_str())
                .unwrap_or("xml")
                .to_string(),
            source_path: self.active_source_path.clone(),
            class: build_ref
                .get("class")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown")
                .to_string(),
            ascendancy: build_ref
                .get("ascendancy")
                .and_then(|v| v.as_str())
                .unwrap_or("None")
                .to_string(),
            level: build_ref
                .get("level")
                .and_then(|v| v.as_u64())
                .unwrap_or(1) as u32,
            main_skill: build_ref
                .get("mainSkill")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            allocated_nodes: build_ref
                .get("allocatedNodes")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            dps,
            dps_label,
            ehp: f_stat("TotalEHP"),
            life: f_stat("Life"),
            energy_shield: f_stat("EnergyShield"),
            armour: f_stat("Armour"),
            evasion: f_stat("Evasion"),
            spirit: f_stat("Spirit"),
            fire_res: f_stat("FireResist"),
            cold_res: f_stat("ColdResist"),
            lightning_res: f_stat("LightningResist"),
            chaos_res: f_stat("ChaosResist"),
            str_stat: f_stat("Str"),
            dex_stat: f_stat("Dex"),
            int_stat: f_stat("Int"),
            items,
            tree,
            pending_swaps: self.swap_stack.clone(),
            dirty_slots: dirty_slots_from_swaps(&self.swap_stack),
        };
        self.last_snapshot = Some(snap.clone());
        // Capture baseline red-flag deficits once on load so pre-existing uncapped resists
        // or off-set gear requirements aren't mistakenly blamed on a newly copied item.
        self.baseline_flags = self
            .call(
                "whatif",
                json!({
                    "build": snap.build_id,
                    "edits": [],
                    "fast": true,
                }),
            )
            .ok()
            .map(|v| extract_flag_deficits(&v))
            .unwrap_or_default();
        Ok(snap)
    }

    fn build_tree_preview(&mut self, build_id: &str, tree_version: &str) -> Result<BuildTreePreview> {
        let need_layout = self
            .cached_layout
            .as_ref()
            .is_none_or(|c| !tree_version.is_empty() && c.tree_version != tree_version);
        if need_layout {
            let params = if tree_version.is_empty() {
                json!({})
            } else {
                json!({ "tree_version": tree_version })
            };
            let layout = self.call("tree_layout", params)?;
            let b = layout.get("bounds").unwrap_or(&Value::Null);
            let min_x = b.get("min_x").and_then(|v| v.as_f64()).unwrap_or(-10000.0) as f32;
            let min_y = b.get("min_y").and_then(|v| v.as_f64()).unwrap_or(-10000.0) as f32;
            let max_x = b.get("max_x").and_then(|v| v.as_f64()).unwrap_or(10000.0) as f32;
            let max_y = b.get("max_y").and_then(|v| v.as_f64()).unwrap_or(10000.0) as f32;
            let mut nodes = Vec::new();
            let mut id_to_idx = HashMap::new();
            if let Some(arr) = layout.get("nodes").and_then(|v| v.as_array()) {
                for n in arr {
                    let ntype = n.get("type").and_then(|v| v.as_str()).unwrap_or("normal");
                    if ntype == "only_image" {
                        continue;
                    }
                    let Some(id) = n.get("id").and_then(|v| v.as_u64()).map(|v| v as u32) else {
                        continue;
                    };
                    let x = n.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let y = n.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let kind = match ntype {
                        "notable" => 1,
                        "keystone" => 2,
                        "jewel_socket" => 3,
                        "class_start" | "ascendancy_start" => 4,
                        _ => 0,
                    };
                    let name = n
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    id_to_idx.insert(id, nodes.len());
                    nodes.push((id, x, y, kind, name));
                }
            }
            let mut edges = Vec::new();
            if let Some(arr) = layout.get("edges").and_then(|v| v.as_array()) {
                for e in arr {
                    if let (Some(a), Some(b)) = (
                        e.get("a").and_then(|v| v.as_u64()),
                        e.get("b").and_then(|v| v.as_u64()),
                    ) {
                        edges.push((a as u32, b as u32));
                    }
                }
            }
            let ver = layout
                .get("tree_version")
                .and_then(|v| v.as_str())
                .unwrap_or(tree_version)
                .to_string();
            self.cached_layout = Some(CachedTreeLayout {
                tree_version: ver,
                min_x,
                min_y,
                max_x,
                max_y,
                nodes,
                id_to_idx,
                edges,
            });
        }

        let state = self.call("tree_state", json!({ "build": build_id, "mode": 0 }))?;
        let mut alloc_set: HashSet<u32> = HashSet::new();
        if let Some(arr) = state.get("nodes").and_then(|v| v.as_array()) {
            for n in arr {
                if n.get("allocated").and_then(|v| v.as_bool()) == Some(true)
                    && let Some(id) = n.get("id").and_then(|v| v.as_u64())
                {
                    alloc_set.insert(id as u32);
                }
            }
        }

        let layout = self.cached_layout.as_ref().context("tree layout missing")?;
        let preview_nodes: Vec<TreePreviewNode> = layout
            .nodes
            .iter()
            .map(|(id, x, y, kind, name)| TreePreviewNode {
                id: *id,
                x: *x,
                y: *y,
                kind: *kind,
                allocated: alloc_set.contains(id),
                name: name.clone(),
            })
            .collect();

        let mut allocated_edges = Vec::new();
        for &(a, b) in &layout.edges {
            if alloc_set.contains(&a)
                && alloc_set.contains(&b)
                && let (Some(&ia), Some(&ib)) = (layout.id_to_idx.get(&a), layout.id_to_idx.get(&b))
            {
                allocated_edges.push((ia, ib));
            }
        }

        Ok(BuildTreePreview {
            tree_version: layout.tree_version.clone(),
            min_x: layout.min_x,
            min_y: layout.min_y,
            max_x: layout.max_x,
            max_y: layout.max_y,
            nodes: preview_nodes,
            allocated_edges,
        })
    }

    /// Simulate equipping a `Ctrl+C` clipboard item against the active build via warm `whatif`.
    pub fn compare_clipboard_item(
        &mut self,
        item_text: &str,
        cursor_screen: (i32, i32),
    ) -> Result<Option<ItemSimOutcome>> {
        let Some(parsed) = parse_clipboard_item(item_text) else {
            return Ok(None);
        };
        let slots = candidate_slots_for_item_class(&parsed.item_class);
        if slots.is_empty() {
            return Ok(None);
        }
        let build_id = self
            .active_build_id
            .clone()
            .context("no active build loaded in pob2")?;
        let t0 = Instant::now();
        let item_title = format_item_title(&parsed);

        // Fast check: is this exact item already equipped in one of the candidate slots?
        if let Some(ref snap) = self.last_snapshot
            && let Some(eq_slot) = find_matching_equipped_slot(&parsed, slots, &snap.items)
        {
            return Ok(Some(ItemSimOutcome {
                card: HudUpgradeCard {
                    anchor_x: cursor_screen.0,
                    anchor_y: cursor_screen.1,
                    verdict: UpgradeVerdict::Equipped,
                    slot: eq_slot.to_string(),
                    item_title,
                    build_name: self.active_build_name.clone(),
                    dps_pct: 0.0,
                    ehp_pct: 0.0,
                    life_delta: 0.0,
                    es_delta: 0.0,
                    spirit_delta: 0.0,
                    red_flags: Vec::new(),
                    elapsed_ms: t0.elapsed().as_millis() as u64,
                    price_headline: None,
                    price_detail: None,
                    craft_hud: None,
                },
                raw_item_text: item_text.to_string(),
                item_class: parsed.item_class,
                rarity: parsed.rarity,
            }));
        }

        let dps_stat = self
            .last_snapshot
            .as_ref()
            .map(|s| match s.dps_label.as_str() {
                "Full DPS" => "FullDPS",
                "Minion DPS" => "AllDPS",
                "Combined DPS" => "CombinedDPS",
                _ => "TotalDPS",
            })
            .unwrap_or("AllDPS");

        let mut best: Option<(f64, HudUpgradeCard)> = None;
        for &slot in slots {
            let params = json!({
                "build": build_id,
                "edits": [{
                    "kind": "replace_item",
                    "slot": slot,
                    "item": item_text,
                }],
                "stats": [
                    dps_stat,
                    "AllDPS",
                    "Minion.CombinedDPS",
                    "CombinedDPS",
                    "TotalDPS",
                    "TotalEHP",
                    "Life",
                    "EnergyShield",
                    "Spirit",
                    "SpiritUnreserved",
                    "FireResistOverCap",
                    "ColdResistOverCap",
                    "LightningResistOverCap",
                ],
                "fast": true,
            });
            let Ok(res) = self.call("whatif", params) else {
                continue;
            };
            let pct_map = res.get("pct").unwrap_or(&Value::Null);
            let delta_map = res.get("delta").unwrap_or(&Value::Null);
            let dps_pct = extract_dps_pct(pct_map, dps_stat);
            let ehp_pct = pct_map
                .get("TotalEHP")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let life_delta = delta_map
                .get("Life")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let es_delta = delta_map
                .get("EnergyShield")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            // Prefer usable `SpiritUnreserved` delta (reflects reservation changes like Bones of Ullr / auras).
            let spirit_delta = delta_map
                .get("SpiritUnreserved")
                .and_then(|v| v.as_f64())
                .or_else(|| delta_map.get("Spirit").and_then(|v| v.as_f64()))
                .unwrap_or(0.0);
            let red_flags = filter_new_or_worsened_flags(&res, &self.baseline_flags);

            let verdict = classify_upgrade(dps_pct, ehp_pct);
            let score = dps_pct + 0.5 * ehp_pct - (red_flags.len() as f64 * 2.0);
            let card = HudUpgradeCard {
                anchor_x: cursor_screen.0,
                anchor_y: cursor_screen.1,
                verdict,
                slot: slot.to_string(),
                item_title: item_title.clone(),
                build_name: self.active_build_name.clone(),
                dps_pct,
                ehp_pct,
                life_delta,
                es_delta,
                spirit_delta,
                red_flags,
                elapsed_ms: t0.elapsed().as_millis() as u64,
                price_headline: None,
                price_detail: None,
                craft_hud: None,
            };
            if best.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best = Some((score, card));
            }
        }

        let Some((_, card)) = best else {
            return Ok(None);
        };
        Ok(Some(ItemSimOutcome {
            card,
            raw_item_text: item_text.to_string(),
            item_class: parsed.item_class,
            rarity: parsed.rarity,
        }))
    }

    /// Non-destructively equip a replacement item into the warm in-memory `pob2` session and
    /// push it onto `swap_stack` (allowing multi-slot comparison stacking with full Undo/Undo All)
    /// WITHOUT touching the user's XML file on disk until [`Self::save_active_xml`] is called.
    pub fn equip_item_in_session(
        &mut self,
        slot: &str,
        item_text: &str,
    ) -> Result<LoadedBuildSnapshot> {
        let build_id = self
            .active_build_id
            .clone()
            .context("no active build loaded in pob2")?;
        let previous_item_title = self.last_snapshot.as_ref().and_then(|snap| {
            snap.items.iter().find(|it| it.slot == slot).map(|it| {
                if !it.name.is_empty() && !it.base.is_empty() && it.name != it.base {
                    format!("{} · {}", it.name, it.base)
                } else if !it.name.is_empty() {
                    it.name.clone()
                } else {
                    it.base.clone()
                }
            })
        });
        let item_title = parse_clipboard_item(item_text)
            .map(|p| format_item_title(&p))
            .unwrap_or_else(|| slot.to_string());

        let opened = self.call("session_open", json!({ "build": build_id }))?;
        let session = opened
            .get("session")
            .and_then(|v| v.as_str())
            .context("session_open missing session id")?
            .to_string();
        let rev = opened
            .get("revision")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let _ = self.call(
            "session_apply",
            json!({
                "session": session,
                "base_revision": rev,
                "edits": [{
                    "kind": "replace_item",
                    "slot": slot,
                    "item": item_text,
                }],
            }),
        )?;
        let _ = self.call("session_commit", json!({ "session": session }))?;

        self.swap_stack.push(EquippedSwap {
            slot: slot.to_string(),
            item_title,
            item_text: item_text.to_string(),
            previous_item_title,
        });
        self.refresh_snapshot()
    }

    fn rebuild_from_base_and_swaps(&mut self) -> Result<LoadedBuildSnapshot> {
        let base_params = self
            .base_load_params
            .clone()
            .context("no baseline build state available to replay swaps")?;
        if let Some(prev) = self.active_build_id.take() {
            let _ = self.call("drop", json!({ "build": prev }));
        }
        let res = self.call("load", base_params)?;
        let build_id = res
            .get("build_id")
            .and_then(|v| v.as_str())
            .context("pob2 reload missing build_id")?
            .to_string();
        self.active_build_id = Some(build_id.clone());

        if !self.swap_stack.is_empty() {
            let opened = self.call("session_open", json!({ "build": build_id }))?;
            let session = opened
                .get("session")
                .and_then(|v| v.as_str())
                .context("session_open missing session id")?
                .to_string();
            let rev = opened
                .get("revision")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let edits: Vec<Value> = self
                .swap_stack
                .iter()
                .map(|sw| {
                    json!({
                        "kind": "replace_item",
                        "slot": sw.slot,
                        "item": sw.item_text,
                    })
                })
                .collect();
            let _ = self.call(
                "session_apply",
                json!({
                    "session": session,
                    "base_revision": rev,
                    "edits": edits,
                }),
            )?;
            let _ = self.call("session_commit", json!({ "session": session }))?;
        }
        self.refresh_snapshot()
    }

    /// Pop the most recent in-session equipment swap and recompute the build cleanly.
    /// Returns `Ok(None)` when the undo stack is already empty.
    pub fn undo_last_swap(&mut self) -> Result<Option<(EquippedSwap, LoadedBuildSnapshot)>> {
        let Some(popped) = self.swap_stack.pop() else {
            return Ok(None);
        };
        let snap = self.rebuild_from_base_and_swaps()?;
        Ok(Some((popped, snap)))
    }

    /// Discard ALL unsaved in-session equipment swaps and restore the loaded baseline in memory.
    pub fn undo_all_swaps(&mut self) -> Result<LoadedBuildSnapshot> {
        self.swap_stack.clear();
        self.rebuild_from_base_and_swaps()
    }

    /// Explicitly export the active in-session build (including any stacked swaps) to `save_path`
    /// atomically, promoting it to the new clean baseline and clearing `swap_stack`.
    pub fn save_active_xml(&mut self, save_path: &Path) -> Result<LoadedBuildSnapshot> {
        let build_id = self
            .active_build_id
            .clone()
            .context("no active build loaded in pob2")?;
        let exported = self.call("export", json!({ "build": build_id, "format": "xml" }))?;
        let xml = exported
            .get("xml")
            .and_then(|v| v.as_str())
            .context("pob2 export missing xml")?
            .to_string();
        if let Some(parent) = save_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        crate::market::atomic_write_bytes(save_path, xml.as_bytes())?;
        self.active_source_path = Some(save_path.display().to_string());
        self.base_load_params = Some(json!({ "xml": xml, "name": self.active_build_name }));
        self.swap_stack.clear();
        self.refresh_snapshot()
    }

    /// Reload the active build cleanly from its `source_path` on disk, discarding unsaved swaps.
    pub fn reload_from_disk(&mut self) -> Result<LoadedBuildSnapshot> {
        let src = self
            .active_source_path
            .clone()
            .context("active build has no backing file on disk to reload")?;
        let path = PathBuf::from(src);
        self.load_build_file(&path)
    }

    /// Commit a replacement item into the active build via edit session and optionally export XML.
    pub fn equip_item(
        &mut self,
        slot: &str,
        item_text: &str,
        save_xml_path: Option<&Path>,
    ) -> Result<LoadedBuildSnapshot> {
        let snap = self.equip_item_in_session(slot, item_text)?;
        if let Some(save_path) = save_xml_path {
            self.save_active_xml(save_path)
        } else {
            Ok(snap)
        }
    }

    /// Compute PoE2 1.0 Flux-aware marginal stat weights + weighted Trade2 URL for `slot`.
    pub fn compute_slot_weights(
        &mut self,
        slot: &str,
        league: &str,
        flux: bool,
        max_price: Option<f64>,
        currency: &str,
    ) -> Result<SlotWeightsResult> {
        let build_id = self
            .active_build_id
            .clone()
            .context("no active build loaded in pob2")?;
        let mut params = json!({
            "build": build_id,
            "slot": slot,
            "mode": "balanced",
            "league": league,
            "flux": flux,
            "currency": currency,
        });
        if let Some(mp) = max_price
            && mp > 0.0
        {
            params["max_price"] = json!(mp);
        }
        let res = self.call("weights", params)?;
        let trade_url = res
            .get("trade_url")
            .and_then(|v| v.as_str())
            .context("pob2 weights missing trade_url")?
            .to_string();
        let min_weight = res.get("min_weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let top_weights = res
            .get("weights")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .take(4)
                    .filter_map(|w| {
                        Some((
                            w.get("label")?.as_str()?.to_string(),
                            w.get("weight")?.as_f64()?,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(SlotWeightsResult {
            slot: res
                .get("slot")
                .and_then(|v| v.as_str())
                .unwrap_or(slot)
                .to_string(),
            league: res
                .get("league")
                .and_then(|v| v.as_str())
                .unwrap_or(league)
                .to_string(),
            trade_url,
            min_weight,
            top_weights,
        })
    }
}

impl Drop for Pob2Client {
    fn drop(&mut self) {
        let _ = self.call("shutdown", json!({}));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn format_item_title(item: &ClipboardItem) -> String {
    if !item.name.is_empty() && !item.base_type.is_empty() && item.name != item.base_type {
        format!("{} · {}", item.name, item.base_type)
    } else if !item.base_type.is_empty() {
        item.base_type.clone()
    } else {
        item.name.clone()
    }
}

fn find_matching_equipped_slot<'a>(
    parsed: &ClipboardItem,
    candidate_slots: &'a [&'a str],
    equipped: &[BuildGearItem],
) -> Option<&'a str> {
    let want_base = parsed.base_type.trim().to_ascii_lowercase();
    let want_name = parsed.name.trim().to_ascii_lowercase();
    for &slot in candidate_slots {
        if let Some(eq) = equipped.iter().find(|it| it.slot == slot) {
            let eq_base = eq.base.trim().to_ascii_lowercase();
            let eq_name = eq.name.trim().to_ascii_lowercase();
            if eq_base != want_base {
                continue;
            }
            if !want_name.is_empty() && !eq_name.contains(&want_name) {
                continue;
            }
            // Confirm at least 2 explicit lines match (or all explicits when <= 2)
            let eq_lines: HashSet<String> = eq
                .lines
                .iter()
                .map(|l| l.trim().to_ascii_lowercase())
                .collect();
            let matched = parsed
                .explicits
                .iter()
                .filter(|l| eq_lines.contains(&l.trim().to_ascii_lowercase()))
                .count();
            let needed = parsed.explicits.len().min(2);
            if matched >= needed && (!parsed.explicits.is_empty() || !want_name.is_empty()) {
                return Some(slot);
            }
        }
    }
    None
}

fn extract_flag_deficits(whatif_res: &Value) -> HashMap<(String, String), f64> {
    let mut map = HashMap::new();
    let Some(arr) = whatif_res.get("red_flags").and_then(|v| v.as_array()) else {
        return map;
    };
    for rf in arr {
        let code = rf
            .get("code")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let stat = rf
            .get("stat")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let val = rf.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let lim = rf.get("limit").and_then(|v| v.as_f64()).unwrap_or(0.0);
        map.insert((code, stat), (lim - val).max(0.0));
    }
    map
}

/// Keep only red flags that were newly introduced or meaningfully worsened by the swapped item,
/// filtering out pre-existing uncapped resists or off-weapon-set attribute requirements.
/// For uncapped elemental resistances, annotates how much spare overcapped elemental resistance
/// is available on the other elements to migrate (e.g. via runes / bench / swapping other slots).
pub fn filter_new_or_worsened_flags(
    whatif_res: &Value,
    baseline: &HashMap<(String, String), f64>,
) -> Vec<String> {
    let Some(arr) = whatif_res.get("red_flags").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let after = whatif_res.get("after").unwrap_or(&Value::Null);
    let overcap = |stat: &str| -> f64 {
        after
            .get(format!("{stat}OverCap"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .max(0.0)
    };
    let ele_overcaps = [
        ("FireResist", "Fire", overcap("FireResist")),
        ("ColdResist", "Cold", overcap("ColdResist")),
        ("LightningResist", "Light", overcap("LightningResist")),
    ];

    let mut out = Vec::new();
    for rf in arr {
        let code = rf.get("code").and_then(|v| v.as_str()).unwrap_or("");
        let stat = rf.get("stat").and_then(|v| v.as_str()).unwrap_or("");
        let val = rf.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let lim = rf.get("limit").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let deficit = (lim - val).max(0.0);
        let key = (code.to_string(), stat.to_string());
        if let Some(&base_def) = baseline.get(&key)
            && deficit <= base_def + 0.5
        {
            continue;
        }
        let pretty = match code {
            "resist_uncapped" => {
                let label = stat.replace("Resist", " Res");
                let spare_parts: Vec<String> = ele_overcaps
                    .iter()
                    .filter(|(k, _, oc)| *k != stat && *oc >= 1.0)
                    .map(|(_, short, oc)| format!("{short} +{:.0}%", oc))
                    .collect();
                let spare_total: f64 = ele_overcaps
                    .iter()
                    .filter(|(k, _, _)| *k != stat)
                    .map(|(_, _, oc)| *oc)
                    .sum();
                if spare_total >= 1.0 {
                    let detail = spare_parts.join(", ");
                    if spare_total + 0.5 >= deficit {
                        format!(
                            "{label} {:.0}% (-{:.0}% under cap) · +{:.0}% spare overcap ({detail})",
                            val, deficit, spare_total
                        )
                    } else {
                        let net = deficit - spare_total;
                        format!(
                            "{label} {:.0}% (-{:.0}% under cap) · +{:.0}% spare ({detail}), net -{:.0}%",
                            val, deficit, spare_total, net
                        )
                    }
                } else {
                    format!("{label} {:.0}% (-{:.0}% under cap)", val, deficit)
                }
            }
            "attribute_unmet" => format!("{stat} {:.0} / {:.0} needed", val, lim),
            "spirit_over_reserved" => format!("Spirit over-reserved by {:.0}", -val),
            _ => rf
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string(),
        };
        if !pretty.is_empty() {
            out.push(pretty);
        }
        if out.len() >= 3 {
            break;
        }
    }
    out
}

/// Resolve DPS % delta from a `pob2 whatif` `pct` map, supporting player AND minion builds
/// (`FullDPS` -> `AllDPS` -> `Minion.CombinedDPS` -> `CombinedDPS` -> `TotalDPS`).
pub fn extract_dps_pct(pct_map: &Value, preferred: &str) -> f64 {
    let pick = |k: &str| pct_map.get(k).and_then(|v| v.as_f64());
    pick(preferred)
        .or_else(|| pick("AllDPS"))
        .or_else(|| pick("Minion.CombinedDPS"))
        .or_else(|| pick("FullDPS"))
        .or_else(|| pick("CombinedDPS"))
        .or_else(|| pick("TotalDPS"))
        .unwrap_or(0.0)
}

pub fn classify_upgrade(dps_pct: f64, ehp_pct: f64) -> UpgradeVerdict {
    if (dps_pct >= 1.0 && ehp_pct >= -1.5)
        || (ehp_pct >= 2.0 && dps_pct >= -1.0)
        || (dps_pct + ehp_pct >= 4.0 && dps_pct >= -2.0 && ehp_pct >= -2.0)
    {
        UpgradeVerdict::Upgrade
    } else if (dps_pct <= -1.0 && ehp_pct <= 1.0)
        || (ehp_pct <= -2.0 && dps_pct <= 0.5)
        || (dps_pct + ehp_pct <= -4.0 && dps_pct <= 1.5 && ehp_pct <= 1.5)
    {
        UpgradeVerdict::Downgrade
    } else {
        UpgradeVerdict::Sidegrade
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_class_maps_to_expected_pob2_slots() {
        assert_eq!(candidate_slots_for_item_class("Rings"), &["Ring 1", "Ring 2"]);
        assert_eq!(candidate_slots_for_item_class("Body Armours"), &["Body Armour"]);
        assert_eq!(candidate_slots_for_item_class("Wands"), &["Weapon 1", "Weapon 2"]);
        assert_eq!(candidate_slots_for_item_class("Foci"), &["Weapon 2"]);
        assert_eq!(candidate_slots_for_item_class("Bows"), &["Weapon 1"]);
        assert!(candidate_slots_for_item_class("Stackable Currency").is_empty());
    }

    #[test]
    fn minion_only_whatif_pct_resolves_all_dps_and_downgrade_verdict() {
        let pct = json!({
            "FullDPS": null,
            "CombinedDPS": null,
            "TotalDPS": null,
            "AllDPS": -25.56,
            "Minion.CombinedDPS": -25.56,
            "TotalEHP": 0.0
        });
        let dps_pct = extract_dps_pct(&pct, "CombinedDPS");
        assert!((dps_pct - (-25.56)).abs() < 1e-6);
        assert_eq!(classify_upgrade(dps_pct, 0.0), UpgradeVerdict::Downgrade);
    }

    #[test]
    fn classify_upgrade_verdicts_and_baseline_flag_filtering() {
        // +35.7% EHP with 0% DPS change is clearly an Upgrade (regression!)
        assert_eq!(classify_upgrade(0.0, 35.7), UpgradeVerdict::Upgrade);
        assert_eq!(classify_upgrade(5.2, 2.0), UpgradeVerdict::Upgrade);
        assert_eq!(classify_upgrade(-4.0, -1.0), UpgradeVerdict::Downgrade);
        assert_eq!(classify_upgrade(3.0, -3.5), UpgradeVerdict::Sidegrade);

        // Pre-existing baseline flags (same or smaller deficit) must be filtered out;
        // newly introduced or worsened flags are kept.
        let baseline = HashMap::from([
            (("resist_uncapped".into(), "ColdResist".into()), 25.0),
            (("attribute_unmet".into(), "Dex".into()), 16.0),
        ]);
        let res = json!({
            "after": {
                "FireResistOverCap": 0.0,
                "ColdResistOverCap": 22.0,
                "LightningResistOverCap": 14.0
            },
            "red_flags": [
                {"code": "resist_uncapped", "stat": "ColdResist", "value": 50.0, "limit": 75.0, "message": "ColdResist 50%"},
                {"code": "attribute_unmet", "stat": "Dex", "value": 64.0, "limit": 80.0, "message": "Dex 64"},
                {"code": "resist_uncapped", "stat": "FireResist", "value": 62.0, "limit": 75.0, "message": "FireResist 62%"}
            ]
        });
        let kept = filter_new_or_worsened_flags(&res, &baseline);
        assert_eq!(
            kept,
            vec!["Fire Res 62% (-13% under cap) · +36% spare overcap (Cold +22%, Light +14%)"]
        );
    }

    #[test]
    fn equipped_swap_stack_deduplicates_dirty_slots_and_preserves_order() {
        let mut stack = vec![
            EquippedSwap {
                slot: "Boots".into(),
                item_title: "Storm Stride · Sekhema Sandals".into(),
                item_text: "Rarity: Rare\nStorm Stride\nSekhema Sandals".into(),
                previous_item_title: Some("Old Boots".into()),
            },
            EquippedSwap {
                slot: "Gloves".into(),
                item_title: "Gale Grip · Sirenscale Gloves".into(),
                item_text: "Rarity: Rare\nGale Grip\nSirenscale Gloves".into(),
                previous_item_title: Some("Old Gloves".into()),
            },
            EquippedSwap {
                slot: "Boots".into(),
                item_title: "Vortex Walk · Sekhema Sandals".into(),
                item_text: "Rarity: Rare\nVortex Walk\nSekhema Sandals".into(),
                previous_item_title: Some("Storm Stride · Sekhema Sandals".into()),
            },
        ];
        assert_eq!(dirty_slots_from_swaps(&stack), vec!["Boots", "Gloves"]);
        stack.pop();
        assert_eq!(dirty_slots_from_swaps(&stack), vec!["Boots", "Gloves"]);
        stack.pop();
        assert_eq!(dirty_slots_from_swaps(&stack), vec!["Boots"]);
        stack.pop();
        assert!(dirty_slots_from_swaps(&stack).is_empty());

        // Legacy snapshot JSON without pending_swaps/dirty_slots deserializes cleanly.
        let legacy = LoadedBuildSnapshot::default();
        let raw = serde_json::to_string(&legacy).unwrap();
        let parsed: LoadedBuildSnapshot = serde_json::from_str(&raw).unwrap();
        assert!(parsed.pending_swaps.is_empty());
        assert!(parsed.dirty_slots.is_empty());
    }
}
