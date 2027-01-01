//! Interim API-swappable state contract (`state.json` + append-only `runs.jsonl`),
//! per-map profit tracker (Client.txt + inventory diff + hovered Waystone/Tablet mods),
//! persistent Settings, and EN/DE item-name localization (`data/names/de.json`).

use crate::client_log::{AreaEvent, LogEvent};
use crate::market::{PriceBook, atomic_write_json};
use crate::occluder::BagSnapshot;
use crate::stash::StashSlot;
use crate::waystones::{
    AtlasBiomeBridges, BiomeCatalog, MapOverlayReading, TabletReading, WaystoneReading,
};
use crate::models::PriceTier;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const STATE_SCHEMA_VERSION: u32 = 1;
pub const MAX_STASH_HISTORY_POINTS: usize = 500;
const MAX_LOADED_RUNS: usize = 100;

/// Map an arbitrary league name into a safe lowercase directory name (fallback `"standard"`).
pub fn sanitize_league_dir(league: &str) -> String {
    poe2_merchant::paths::league_slug(league)
}

/// Resolve the active application data root directory (`%LOCALAPPDATA%\poe2-crafting-bench`
/// primary, with seamless fallback to legacy `%LOCALAPPDATA%\poe2-ledger`).
pub fn resolve_app_data_root() -> PathBuf {
    poe2_merchant::paths::resolve_app_data_root()
}

/// Resolve the active per-league state directory under the primary or legacy app data root.
pub fn resolve_league_state_dir(league: &str) -> PathBuf {
    poe2_merchant::paths::resolve_league_dir(league)
}

/// Per-league isolated state directory: `<base>/leagues/<sanitized_league>`.
pub fn league_state_dir(base: &Path, league: &str) -> PathBuf {
    poe2_merchant::paths::league_dir_under(base, league)
}

/// One-time migration from legacy root `state.json`/`history.jsonl`/`runs.jsonl` into the
/// per-league directory if root `state.json` matches `league` and the target doesn't exist yet.
pub fn migrate_legacy_state_if_matching(base: &Path, league: &str) {
    let target_dir = league_state_dir(base, league);
    let target_state = target_dir.join("state.json");
    if target_state.exists() {
        return;
    }
    let root_state = base.join("state.json");
    let Ok(raw) = std::fs::read_to_string(&root_state) else {
        return;
    };
    let Ok(ps) = serde_json::from_str::<PlayerState>(&raw) else {
        return;
    };
    if ps.league != league {
        return;
    }
    if std::fs::create_dir_all(&target_dir).is_err() {
        return;
    }
    for fname in ["state.json", "history.jsonl", "runs.jsonl"] {
        let src = base.join(fname);
        let dst = target_dir.join(fname);
        if src.exists() && !dst.exists() {
            let _ = std::fs::copy(&src, &dst);
        }
    }
}

fn copy_dir_recursive_missing(src: &Path, dst: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(src) else {
        return 0;
    };
    if std::fs::create_dir_all(dst).is_err() {
        return 0;
    }
    let mut copied = 0;
    for entry in entries.flatten() {
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copied += copy_dir_recursive_missing(&src_path, &dst_path);
        } else if !dst_path.exists() && std::fs::copy(&src_path, &dst_path).is_ok() {
            copied += 1;
        }
    }
    copied
}

/// One-time non-destructive migration from a legacy app state folder (e.g. `%LOCALAPPDATA%\poe2-hud`
/// or `%LOCALAPPDATA%\poe2-ledger`) into the active app state directory (e.g.
/// `%LOCALAPPDATA%\poe2-crafting-bench`). Skips immediately if `target_dir` already contains
/// `settings.json` or `leagues/`, or if `legacy_dir` does not exist.
/// Returns `true` if any files were migrated.
pub fn migrate_legacy_app_dir(legacy_dir: &Path, target_dir: &Path) -> bool {
    if legacy_dir == target_dir || !legacy_dir.is_dir() {
        return false;
    }
    if target_dir.join("settings.json").exists() || target_dir.join("leagues").is_dir() {
        return false;
    }
    if std::fs::create_dir_all(target_dir).is_err() {
        return false;
    }
    let mut copied = 0usize;
    for fname in ["settings.json", "state.json", "history.jsonl", "runs.jsonl"] {
        let src = legacy_dir.join(fname);
        let dst = target_dir.join(fname);
        if src.is_file() && !dst.exists() && std::fs::copy(&src, &dst).is_ok() {
            copied += 1;
        }
    }
    for sub in ["leagues", "ninja", "cache", "diag"] {
        let src = legacy_dir.join(sub);
        if src.is_dir() {
            copied += copy_dir_recursive_missing(&src, &target_dir.join(sub));
        }
    }
    copied > 0
}

// ----------------------------------------------------------------------------- Interim JSON State Contract

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PricedItemCount {
    pub name: String,
    pub count: u32,
    pub unit_div: f64,
    pub total_div: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StashTabState {
    pub kind: String,
    pub seen_at: DateTime<Utc>,
    pub total_div: f64,
    pub items: Vec<PricedItemCount>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AngeSummary {
    pub checked_at: DateTime<Utc>,
    pub uncollected_div: f64,
    pub recent_sales_count: usize,
    pub recent_sales_div: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerState {
    pub schema_version: u32,
    /// `"screen_capture"` today; swap to `"ggg_api"` when GGG ships an official PoE2 API.
    pub source: String,
    pub updated_at: DateTime<Utc>,
    pub league: String,
    pub current_zone: Option<String>,
    pub stash_total_div: f64,
    pub stash: HashMap<String, StashTabState>,
    pub inventory_seen_at: Option<DateTime<Utc>>,
    pub inventory_total_div: f64,
    pub inventory: Vec<PricedItemCount>,
    pub ange: Option<AngeSummary>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            source: "screen_capture".to_string(),
            updated_at: Utc::now(),
            league: String::new(),
            current_zone: None,
            stash_total_div: 0.0,
            stash: HashMap::new(),
            inventory_seen_at: None,
            inventory_total_div: 0.0,
            inventory: Vec::new(),
            ange: None,
        }
    }
}

/// Normalize floating-point negative zero (`-0.0`) and sub-nanodivine dust (`|v| < 1e-9`)
/// or non-finite values to canonical `+0.0`.
#[inline]
pub fn normalize_zero_f64(v: f64) -> f64 {
    if !v.is_finite() || v.abs() < 1e-9 {
        0.0
    } else {
        v
    }
}

impl PlayerState {
    /// Normalize all Divine total fields (`stash_total_div`, `inventory_total_div`, per-tab
    /// totals, item unit/total values, and Ange summary totals) so `-0.0` never leaks into
    /// `state.json` or `/api/data`.
    pub fn normalize_totals(&mut self) {
        for tab in self.stash.values_mut() {
            for item in &mut tab.items {
                item.unit_div = normalize_zero_f64(item.unit_div);
                item.total_div = normalize_zero_f64(item.total_div);
            }
            tab.total_div = normalize_zero_f64(tab.total_div);
        }
        self.stash_total_div = normalize_zero_f64(self.stash_total_div);
        for item in &mut self.inventory {
            item.unit_div = normalize_zero_f64(item.unit_div);
            item.total_div = normalize_zero_f64(item.total_div);
        }
        self.inventory_total_div = normalize_zero_f64(self.inventory_total_div);
        if let Some(ref mut ange) = self.ange {
            ange.uncollected_div = normalize_zero_f64(ange.uncollected_div);
            ange.recent_sales_div = normalize_zero_f64(ange.recent_sales_div);
        }
    }

    pub fn update_stash_tab(&mut self, kind: &str, slots: &[StashSlot], book: &PriceBook) {
        let mut counts: HashMap<String, u32> = HashMap::new();
        for s in slots {
            if !s.present {
                continue;
            }
            if let Some(name) = &s.name {
                *counts.entry(name.clone()).or_insert(0) += s.stack_count.unwrap_or(1);
            }
        }
        let mut items = Vec::with_capacity(counts.len());
        let mut total = 0.0;
        for (name, count) in counts {
            let unit_div = normalize_zero_f64(book.find(&name).map(|p| p.divine).unwrap_or(0.0));
            let total_div = normalize_zero_f64(unit_div * count as f64);
            total += total_div;
            items.push(PricedItemCount {
                name,
                count,
                unit_div,
                total_div,
            });
        }
        items.sort_by(|a, b| b.total_div.total_cmp(&a.total_div));
        self.stash.insert(
            kind.to_string(),
            StashTabState {
                kind: kind.to_string(),
                seen_at: Utc::now(),
                total_div: normalize_zero_f64(total),
                items,
            },
        );
        self.stash_total_div = normalize_zero_f64(self.stash.values().map(|t| t.total_div).sum());
        self.updated_at = Utc::now();
    }

    pub fn update_inventory(&mut self, bag: &BagSnapshot, book: &PriceBook) {
        let mut items = Vec::with_capacity(bag.items.len());
        let mut total = 0.0;
        for (name, &count) in &bag.items {
            let unit_div = normalize_zero_f64(book.find(name).map(|p| p.divine).unwrap_or(0.0));
            let total_div = normalize_zero_f64(unit_div * count as f64);
            total += total_div;
            items.push(PricedItemCount {
                name: name.clone(),
                count,
                unit_div,
                total_div,
            });
        }
        items.sort_by(|a, b| b.total_div.total_cmp(&a.total_div));
        self.inventory = items;
        self.inventory_total_div = normalize_zero_f64(total);
        self.inventory_seen_at = Some(Utc::now());
        self.updated_at = Utc::now();
    }

    /// Reprice all saved stash tabs and inventory items against a fresh `PriceBook`.
    /// Never clobbers existing prices when `book.by_name` is empty.
    /// Returns `true` if any tab, stash, or inventory total changed by `> 1e-6`.
    pub fn reprice(&mut self, book: &PriceBook) -> bool {
        if book.by_name.is_empty() {
            self.normalize_totals();
            return false;
        }
        let old_stash_total = normalize_zero_f64(self.stash_total_div);
        let old_inv_total = normalize_zero_f64(self.inventory_total_div);
        let mut changed = false;

        for tab in self.stash.values_mut() {
            let old_tab_total = normalize_zero_f64(tab.total_div);
            for item in &mut tab.items {
                if let Some(p) = book.find(&item.name) {
                    item.unit_div = normalize_zero_f64(p.divine);
                    item.total_div = normalize_zero_f64(item.unit_div * item.count as f64);
                } else {
                    item.unit_div = normalize_zero_f64(item.unit_div);
                    item.total_div = normalize_zero_f64(item.total_div);
                }
            }
            tab.items
                .sort_by(|a, b| b.total_div.total_cmp(&a.total_div));
            tab.total_div = normalize_zero_f64(tab.items.iter().map(|i| i.total_div).sum());
            if (old_tab_total - tab.total_div).abs() > 1e-6 {
                changed = true;
            }
        }
        self.stash_total_div = normalize_zero_f64(self.stash.values().map(|t| t.total_div).sum());
        if (old_stash_total - self.stash_total_div).abs() > 1e-6 {
            changed = true;
        }

        for item in &mut self.inventory {
            if let Some(p) = book.find(&item.name) {
                item.unit_div = normalize_zero_f64(p.divine);
                item.total_div = normalize_zero_f64(item.unit_div * item.count as f64);
            } else {
                item.unit_div = normalize_zero_f64(item.unit_div);
                item.total_div = normalize_zero_f64(item.total_div);
            }
        }
        self.inventory
            .sort_by(|a, b| b.total_div.total_cmp(&a.total_div));
        self.inventory_total_div =
            normalize_zero_f64(self.inventory.iter().map(|i| i.total_div).sum());
        if (old_inv_total - self.inventory_total_div).abs() > 1e-6 {
            changed = true;
        }

        if changed {
            self.updated_at = Utc::now();
        }
        changed
    }

    pub fn save_atomic(&self, path: &Path) -> anyhow::Result<()> {
        let mut normalized = self.clone();
        normalized.normalize_totals();
        atomic_write_json(path, &normalized)
    }

    pub fn load_or_default(path: &Path) -> Self {
        let mut state: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        state.normalize_totals();
        state
    }
}

// ----------------------------------------------------------------------------- Per-Map Run Ledger (`runs.jsonl`)

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LootDeltaItem {
    pub name: String,
    pub count_delta: i64,
    pub unit_div: f64,
    pub value_div: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapRunRecord {
    pub run_id: String,
    pub league: String,
    pub area: String,
    pub area_level: u32,
    pub seed: u64,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub duration_s: f64,
    pub active_s: f64,
    pub waystone: Option<WaystoneReading>,
    pub tablets: Vec<TabletReading>,
    #[serde(default)]
    pub map_overlay: Option<MapOverlayReading>,
    #[serde(default)]
    pub biomes: Vec<String>,
    pub loot_delta: Vec<LootDeltaItem>,
    pub gross_div: f64,
    pub cost_div: f64,
    pub net_div: f64,
    pub div_per_hr: f64,
}

#[derive(Debug, Clone)]
struct FinalizedRunState {
    area: AreaEvent,
    run_id: String,
    ended_at: DateTime<Utc>,
    afk_accum_s: f64,
    hideout_accum_s: f64,
    waystone: Option<(WaystoneReading, f64)>,
    tablets: Vec<(TabletReading, f64)>,
    map_overlay: Option<MapOverlayReading>,
    committed_loot: HashMap<String, u32>,
    current_portal_bag: BagSnapshot,
    pre_map_bag: Option<BagSnapshot>,
}

pub struct MapRunTracker {
    runs_path: PathBuf,
    csv_export_path: Option<PathBuf>,
    biomes: BiomeCatalog,
    biome_bridges: AtlasBiomeBridges,
    league: String,
    active_area: Option<AreaEvent>,
    active_map_overlay: Option<MapOverlayReading>,
    afk_since: Option<DateTime<Utc>>,
    afk_accum_s: f64,
    paused_at: Option<DateTime<Utc>>,
    hideout_accum_s: f64,
    pending_post_bag_finalize: bool,
    pre_map_bag: Option<BagSnapshot>,
    committed_portal_loot: HashMap<String, u32>,
    emitted_run_id: Option<String>,
    last_finalized: Option<FinalizedRunState>,
    staged_waystone: Option<(WaystoneReading, f64)>,
    staged_tablets: Vec<(TabletReading, f64)>,
    pub session_runs: Vec<MapRunRecord>,
}

impl MapRunTracker {
    pub fn new(runs_path: impl AsRef<Path>, league: impl Into<String>) -> Self {
        let runs_path = runs_path.as_ref().to_path_buf();
        let league = league.into();
        let session_runs = load_recent_runs(&runs_path, &league, MAX_LOADED_RUNS);
        Self {
            runs_path,
            csv_export_path: None,
            biomes: BiomeCatalog::default(),
            biome_bridges: AtlasBiomeBridges::default(),
            league,
            active_area: None,
            active_map_overlay: None,
            afk_since: None,
            afk_accum_s: 0.0,
            paused_at: None,
            hideout_accum_s: 0.0,
            pending_post_bag_finalize: false,
            pre_map_bag: None,
            committed_portal_loot: HashMap::new(),
            emitted_run_id: None,
            last_finalized: None,
            staged_waystone: None,
            staged_tablets: Vec::new(),
            session_runs,
        }
    }

    /// Optional extra CSV path (configured via `Settings::farming_csv_path`) to mirror every
    /// completed map run alongside `<league_dir>/farming_runs.csv`.
    pub fn set_csv_export_path(&mut self, path: Option<PathBuf>) {
        self.csv_export_path = path;
    }

    /// Configure the PoE2 1.0 `Map -> Biomes` catalog and optional Atlas cross-biome bridges.
    pub fn set_biome_lookup(&mut self, catalog: BiomeCatalog, bridges: AtlasBiomeBridges) {
        self.biomes = catalog;
        self.biome_bridges = bridges;
    }

    /// Resolve the biomes for an area using the loaded catalog + bridges.
    pub fn resolve_biomes(
        &self,
        area_id: &str,
        display_name: Option<&str>,
        overlay: Option<&MapOverlayReading>,
    ) -> Vec<String> {
        self.biomes
            .resolve(area_id, display_name, overlay, &self.biome_bridges)
    }

    /// Attach an in-map top-right `Tab` overlay OCR snapshot to the currently active map run.
    /// Idempotent against double-clicks: never overwrites a richer capture with a weaker one.
    pub fn capture_map_overlay(&mut self, reading: MapOverlayReading) -> bool {
        let keep_new = self
            .active_map_overlay
            .as_ref()
            .is_none_or(|prev| reading.richness() >= prev.richness());
        if keep_new {
            self.active_map_overlay = Some(reading);
        }
        keep_new
    }

    pub fn active_map_overlay(&self) -> Option<&MapOverlayReading> {
        self.active_map_overlay.as_ref()
    }

    /// Seed `active_area` on app startup when `Client.txt` shows the player is already mid-map,
    /// so restarting mid-map still captures map mods and finalizes on hideout return.
    pub fn seed_active_area(&mut self, area: AreaEvent) {
        if !area.is_haven && self.active_area.is_none() {
            self.active_area = Some(area);
        }
    }

    pub fn active_map_identity(&self) -> Option<(&str, u64)> {
        self.active_area
            .as_ref()
            .map(|a| (a.area_name.as_str(), a.seed))
    }

    pub fn stage_waystone(&mut self, reading: WaystoneReading, estimated_cost_div: f64) {
        self.staged_waystone = Some((reading, estimated_cost_div));
    }

    pub fn stage_tablet(&mut self, reading: TabletReading, estimated_cost_div: f64) {
        if self.staged_tablets.len() >= 3 {
            self.staged_tablets.remove(0);
        }
        self.staged_tablets.push((reading, estimated_cost_div));
    }

    pub fn observe_hideout_bag(&mut self, bag: BagSnapshot) {
        if self.active_area.is_none() {
            self.pre_map_bag = Some(bag);
        }
    }

    /// Handle a hideout inventory bag scan.
    ///
    /// Robust & idempotent against double-clicks, post-stash scans, and multi-portal maps:
    /// - First hideout scan after a map finalizes the run and remembers `last_finalized`.
    /// - Pressing `~` again on the exact same bag is a zero-write no-op.
    /// - Pressing `~` after dumping some/all loot into stash (`new_qty < prev_qty`) is ignored
    ///   (never overwrites the logged map run and never poisons the next map's baseline).
    /// - Pressing `~` after clearing an obstructing tooltip (`new_qty > prev_qty`) updates the
    ///   existing `run_id` row in-place in `runs.jsonl` and `farming_runs.csv`.
    pub fn on_hideout_bag(
        &mut self,
        bag: &BagSnapshot,
        book: &PriceBook,
    ) -> Option<MapRunRecord> {
        if self.pending_post_bag_finalize && self.active_area.is_some() {
            let ended_at = self.paused_at.unwrap_or_else(Utc::now);
            let finished = self.finalize_active_run(ended_at, Some(bag), book);
            self.pre_map_bag = None;
            finished
        } else if self.active_area.is_none() {
            if let Some(ref prev) = self.last_finalized {
                if &prev.current_portal_bag == bag {
                    return None;
                }
                let prev_qty: u32 = prev.current_portal_bag.items.values().sum();
                let new_qty: u32 = bag.items.values().sum();
                if new_qty > prev_qty
                    && let Some(mut st) = self.last_finalized.take()
                {
                    // Re-scan of the SAME hideout visit found more items (e.g. tooltip dismissed):
                    // re-hydrate and upsert the exact same run_id in place!
                    self.active_area = Some(st.area);
                    self.emitted_run_id = Some(st.run_id);
                    self.afk_accum_s = st.afk_accum_s;
                    self.hideout_accum_s = st.hideout_accum_s;
                    self.staged_waystone = st.waystone.take();
                    self.staged_tablets = st.tablets;
                    self.active_map_overlay = st.map_overlay.take();
                    self.committed_portal_loot = st.committed_loot;
                    self.pre_map_bag = st.pre_map_bag.take();
                    let finished = self.finalize_active_run(st.ended_at, Some(bag), book);
                    self.pre_map_bag = None;
                    return finished;
                }
                // Smaller or empty bag after finalizing (player is dumping to stash / scanning
                // stash tabs): ignore completely so we never overwrite or poison next map.
                return None;
            }
            self.pre_map_bag = Some(bag.clone());
            None
        } else {
            None
        }
    }

    /// Process a `Client.txt` event and optionally finalize the active map run when returning to hideout.
    pub fn on_log_event(
        &mut self,
        event: &LogEvent,
        post_map_bag: Option<&BagSnapshot>,
        book: &PriceBook,
    ) -> Option<MapRunRecord> {
        match event {
            LogEvent::AfkChanged(true) => {
                if self.afk_since.is_none() {
                    self.afk_since = Some(Utc::now());
                }
                None
            }
            LogEvent::AfkChanged(false) => {
                if let Some(since) = self.afk_since.take() {
                    self.afk_accum_s +=
                        (Utc::now() - since).num_milliseconds().max(0) as f64 / 1000.0;
                }
                None
            }
            LogEvent::SceneName { name, .. } => {
                if let Some(ref mut active) = self.active_area
                    && active.display_name.is_none()
                {
                    active.display_name = Some(name.clone());
                }
                None
            }
            LogEvent::GameVersion(_)
            | LogEvent::PlayerDeath { .. }
            | LogEvent::PlayerLevelUp { .. }
            | LogEvent::TradeWhisper(_)
            | LogEvent::TradeAccepted { .. } => None,
            LogEvent::Area(area) => {
                if area.is_haven {
                    if self.active_area.is_some() {
                        if let Some(bag) = post_map_bag {
                            let finished =
                                self.finalize_active_run(area.timestamp, Some(bag), book);
                            self.pre_map_bag = Some(bag.clone());
                            finished
                        } else {
                            // Pause while awaiting either post-map bag scan or portal-back into same map
                            if self.paused_at.is_none() {
                                self.paused_at = Some(area.timestamp);
                            }
                            self.pending_post_bag_finalize = true;
                            None
                        }
                    } else {
                        if let Some(b) = post_map_bag {
                            self.pre_map_bag = Some(b.clone());
                        }
                        None
                    }
                } else {
                    // Entering a map (or returning via portal to the same map seed)
                    let same_active = self
                        .active_area
                        .as_ref()
                        .is_some_and(|a| a.area_name == area.area_name && a.seed == area.seed);
                    let same_finalized = self
                        .active_area
                        .is_none()
                        && self.last_finalized.as_ref().is_some_and(|f| {
                            f.area.area_name == area.area_name && f.area.seed == area.seed
                        });
                    if same_active {
                        if let Some(paused) = self.paused_at.take() {
                            self.hideout_accum_s += (area.timestamp - paused)
                                .num_milliseconds()
                                .max(0) as f64
                                / 1000.0;
                        }
                        self.pending_post_bag_finalize = false;
                        None
                    } else if same_finalized
                        && let Some(st) = self.last_finalized.take()
                    {
                        // Multi-portal return to the SAME map after scanning Portal #1 in hideout:
                        // re-open the run, fold Portal #1's loot into `committed_portal_loot`, and
                        // upsert the exact same `run_id` when Portal #2 finishes!
                        let mut committed = st.committed_loot;
                        for (name, qty) in st.current_portal_bag.items {
                            *committed.entry(name).or_insert(0) += qty;
                        }
                        let pause_s = (area.timestamp - st.ended_at)
                            .num_milliseconds()
                            .max(0) as f64
                            / 1000.0;
                        self.active_area = Some(st.area);
                        self.emitted_run_id = Some(st.run_id);
                        self.afk_accum_s = st.afk_accum_s;
                        self.afk_since = None;
                        self.paused_at = None;
                        self.hideout_accum_s = st.hideout_accum_s + pause_s;
                        self.staged_waystone = st.waystone;
                        self.staged_tablets = st.tablets;
                        self.active_map_overlay = st.map_overlay;
                        self.committed_portal_loot = committed;
                        self.pre_map_bag = st.pre_map_bag;
                        self.pending_post_bag_finalize = false;
                        None
                    } else {
                        let end_ts = self.paused_at.unwrap_or(area.timestamp);
                        let prev = self.finalize_active_run(end_ts, post_map_bag, book);
                        self.active_area = Some(area.clone());
                        self.active_map_overlay = None;
                        self.committed_portal_loot.clear();
                        self.emitted_run_id = None;
                        self.last_finalized = None;
                        self.afk_accum_s = 0.0;
                        self.afk_since = None;
                        self.paused_at = None;
                        self.hideout_accum_s = 0.0;
                        self.pending_post_bag_finalize = false;
                        prev
                    }
                }
            }
        }
    }

    fn finalize_active_run(
        &mut self,
        ended_at: DateTime<Utc>,
        post_bag: Option<&BagSnapshot>,
        book: &PriceBook,
    ) -> Option<MapRunRecord> {
        let active = self.active_area.take()?;
        let mut afk_total = self.afk_accum_s;
        if let Some(since) = self.afk_since.take() {
            afk_total += (ended_at - since).num_milliseconds().max(0) as f64 / 1000.0;
        }
        let mut hideout_total = self.hideout_accum_s;
        if let Some(paused) = self.paused_at.take() {
            hideout_total += (ended_at - paused).num_milliseconds().max(0) as f64 / 1000.0;
        }
        let duration_s =
            ((ended_at - active.timestamp).num_milliseconds().max(1000)) as f64 / 1000.0;
        let active_s = (duration_s - afk_total - hideout_total).max(1.0);
        self.afk_accum_s = 0.0;
        self.hideout_accum_s = 0.0;
        self.pending_post_bag_finalize = false;

        let mut loot_delta = Vec::new();
        let mut gross_div = 0.0;
        let mut bag_consumed_div = 0.0;

        let committed_snapshot = self.committed_portal_loot.clone();
        let pre_bag_snapshot = self.pre_map_bag.clone();

        if post_bag.is_some() || !committed_snapshot.is_empty() {
            let mut combined_items = committed_snapshot.clone();
            if let Some(after) = post_bag {
                for (name, &qty) in &after.items {
                    *combined_items.entry(name.clone()).or_insert(0) += qty;
                }
            }
            let combined_after = BagSnapshot {
                cells_occupied: post_bag.map(|b| b.cells_occupied).unwrap_or(0),
                items: combined_items,
            };
            let empty_bag = BagSnapshot {
                items: HashMap::new(),
                cells_occupied: 0,
            };
            let before = pre_bag_snapshot.as_ref().unwrap_or(&empty_bag);
            for (name, delta) in before.diff(&combined_after) {
                let unit_div = book.find(&name).map(|p| p.divine).unwrap_or(0.0);
                let val = unit_div * delta as f64;
                if delta > 0 {
                    gross_div += val;
                } else {
                    bag_consumed_div += -val;
                }
                loot_delta.push(LootDeltaItem {
                    name,
                    count_delta: delta,
                    unit_div,
                    value_div: val,
                });
            }
            loot_delta.sort_by(|a, b| b.value_div.abs().total_cmp(&a.value_div.abs()));
        }

        let staged_ws = self.staged_waystone.take();
        let (waystone, ws_cost) = match &staged_ws {
            Some((w, c)) => (Some(w.clone()), *c),
            None => (None, 0.0),
        };
        let staged_tabs = std::mem::take(&mut self.staged_tablets);
        let tab_cost: f64 = staged_tabs.iter().map(|(_, c)| *c).sum();
        let tablets: Vec<TabletReading> = staged_tabs.iter().map(|(t, _)| t.clone()).collect();
        let map_overlay = self.active_map_overlay.take();

        let gross_div = normalize_zero_f64(gross_div);
        let cost_div = normalize_zero_f64(bag_consumed_div + ws_cost + tab_cost);
        let net_div = normalize_zero_f64(gross_div - cost_div);
        let div_per_hr = normalize_zero_f64(net_div / (active_s / 3600.0));
        let run_id = self
            .emitted_run_id
            .take()
            .unwrap_or_else(|| format!("{}-{}", active.seed, active.timestamp.timestamp()));
        self.committed_portal_loot.clear();

        let biomes = self.biomes.resolve(
            &active.area_name,
            map_overlay.as_ref().and_then(|o| o.map_name.as_deref()),
            map_overlay.as_ref(),
            &self.biome_bridges,
        );

        let rec = MapRunRecord {
            run_id: run_id.clone(),
            league: self.league.clone(),
            area: active.area_name.clone(),
            area_level: active.area_level,
            seed: active.seed,
            started_at: active.timestamp,
            ended_at,
            duration_s,
            active_s,
            waystone,
            tablets,
            map_overlay: map_overlay.clone(),
            biomes,
            loot_delta,
            gross_div,
            cost_div,
            net_div,
            div_per_hr,
        };

        if let Err(e) = upsert_run_jsonl(&self.runs_path, &rec) {
            tracing::warn!(
                path = %self.runs_path.display(),
                error = %e,
                "failed to persist map run to runs.jsonl"
            );
        }
        let ex_per_div = book
            .find("Exalted Orb")
            .filter(|p| p.divine > 1e-9)
            .map(|p| 1.0 / p.divine)
            .unwrap_or(0.0);
        // Mirror every run with loot or captured map mods into farming_runs.csv (upserted by run_id)
        if !rec.loot_delta.is_empty() || rec.map_overlay.is_some() {
            if let Some(dir) = self.runs_path.parent() {
                let csv_path = dir.join("farming_runs.csv");
                if let Err(e) = upsert_run_csv(&csv_path, &rec, ex_per_div) {
                    tracing::warn!(
                        path = %csv_path.display(),
                        error = %e,
                        "failed to persist map run to farming_runs.csv"
                    );
                }
            }
            if let Some(ref extra_csv) = self.csv_export_path
                && let Err(e) = upsert_run_csv(extra_csv, &rec, ex_per_div)
            {
                tracing::warn!(
                    path = %extra_csv.display(),
                    error = %e,
                    "failed to persist map run to custom farming CSV"
                );
            }
        }
        if let Some(existing) = self
            .session_runs
            .iter_mut()
            .rev()
            .find(|r| r.run_id == rec.run_id)
        {
            *existing = rec.clone();
        } else {
            self.session_runs.push(rec.clone());
        }
        if let Some(after) = post_bag {
            self.last_finalized = Some(FinalizedRunState {
                area: active,
                run_id,
                ended_at,
                afk_accum_s: afk_total,
                hideout_accum_s: hideout_total,
                waystone: staged_ws,
                tablets: staged_tabs,
                map_overlay,
                committed_loot: committed_snapshot,
                current_portal_bag: after.clone(),
                pre_map_bag: pre_bag_snapshot,
            });
        } else {
            self.last_finalized = None;
        }
        Some(rec)
    }

    pub fn session_div_per_hr(&self) -> f64 {
        let total_net: f64 = self.session_runs.iter().map(|r| r.net_div).sum();
        let total_s: f64 = self.session_runs.iter().map(|r| r.active_s).sum();
        if total_s <= 0.0 {
            0.0
        } else {
            normalize_zero_f64(total_net / (total_s / 3600.0))
        }
    }
}

fn load_recent_runs(path: &Path, league: &str, limit: usize) -> Vec<MapRunRecord> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut runs: Vec<MapRunRecord> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<MapRunRecord>(l).ok())
        .filter(|r| r.league == league)
        .collect();
    if runs.len() > limit {
        let drain_to = runs.len() - limit;
        runs.drain(..drain_to);
    }
    runs
}

fn append_jsonl<T: Serialize>(path: &Path, rec: &T) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{}", serde_json::to_string(rec)?)?;
    Ok(())
}

pub const FARMING_CSV_HEADER: &str = "run_id,timestamp,map_name,area_level,biomes,mechanics,rarity_inc_pct,rarity_more_pct,pack_size_inc_pct,pack_size_more_pct,rare_monsters_inc_pct,magic_rare_more_pct,monster_rarity_inc_pct,rare_mods_inc_pct,rare_mods_more_pct,effectiveness_more_pct,waystones_more_pct,cost_div,raw_divines,raw_exalts,raw_chaos,notable_drops,est_gross_ex,est_gross_div,est_net_div,duration_min,div_per_hr,map_mods_summary,notes";

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn opt_i32(v: Option<i32>) -> String {
    v.map(|n| n.to_string()).unwrap_or_default()
}

fn format_run_csv_row(seq_id: usize, rec: &MapRunRecord, ex_per_div: f64) -> String {
    let ov = rec.map_overlay.as_ref();
    let map_name = ov
        .and_then(|o| o.map_name.as_deref())
        .unwrap_or(rec.area.strip_prefix("Map").unwrap_or(&rec.area));
    let area_level = ov
        .and_then(|o| o.area_level)
        .unwrap_or(rec.area_level);
    let biomes = rec.biomes.join("; ");
    let mechanics = ov.map(|o| o.mechanics.join("; ")).unwrap_or_default();

    let raw_count = |needle: &str| -> i64 {
        rec.loot_delta
            .iter()
            .filter(|d| d.name.eq_ignore_ascii_case(needle) && d.count_delta > 0)
            .map(|d| d.count_delta)
            .sum()
    };
    let raw_divines = raw_count("Divine Orb");
    let raw_exalts = raw_count("Exalted Orb");
    let raw_chaos = raw_count("Chaos Orb");

    let notable_drops: String = rec
        .loot_delta
        .iter()
        .filter(|d| d.count_delta > 0)
        .map(|d| format!("{} x{}", d.name, d.count_delta))
        .collect::<Vec<_>>()
        .join("; ");

    let est_gross_ex = if ex_per_div > 0.0 {
        format!("{:.1}", rec.gross_div * ex_per_div)
    } else {
        String::new()
    };
    let cost_str = if rec.cost_div.abs() > 1e-6 {
        format!("{:.3}", rec.cost_div)
    } else {
        String::new()
    };
    let duration_min = rec.duration_s / 60.0;
    let map_mods_summary = ov.map(|o| o.mods_summary()).unwrap_or_default();

    let cols = [
        seq_id.to_string(),
        rec.ended_at.to_rfc3339(),
        csv_escape(map_name),
        area_level.to_string(),
        csv_escape(&biomes),
        csv_escape(&mechanics),
        opt_i32(ov.and_then(|o| o.rarity_inc_pct)),
        opt_i32(ov.and_then(|o| o.rarity_more_pct)),
        opt_i32(ov.and_then(|o| o.pack_size_inc_pct)),
        opt_i32(ov.and_then(|o| o.pack_size_more_pct)),
        opt_i32(ov.and_then(|o| o.rare_monsters_inc_pct)),
        opt_i32(ov.and_then(|o| o.magic_rare_more_pct)),
        opt_i32(ov.and_then(|o| o.monster_rarity_inc_pct)),
        opt_i32(ov.and_then(|o| o.rare_mods_inc_pct)),
        opt_i32(ov.and_then(|o| o.rare_mods_more_pct)),
        opt_i32(ov.and_then(|o| o.effectiveness_more_pct)),
        opt_i32(ov.and_then(|o| o.waystones_more_pct)),
        cost_str,
        raw_divines.to_string(),
        raw_exalts.to_string(),
        raw_chaos.to_string(),
        csv_escape(&notable_drops),
        est_gross_ex,
        format!("{:.3}", rec.gross_div),
        format!("{:.3}", rec.net_div),
        format!("{:.2}", duration_min),
        format!("{:.2}", rec.div_per_hr),
        csv_escape(&map_mods_summary),
        csv_escape(&format!("auto:{}", rec.run_id)),
    ];
    cols.join(",")
}

fn upsert_run_jsonl(path: &Path, rec: &MapRunRecord) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let serialized = serde_json::to_string(rec)?;
    let needle = format!("\"run_id\":\"{}\"", rec.run_id);
    if let Ok(existing) = std::fs::read_to_string(path)
        && existing.contains(&needle)
    {
        let mut lines: Vec<String> = existing.lines().map(|l| l.to_string()).collect();
        if let Some(pos) = lines.iter().rposition(|l| l.contains(&needle)) {
            lines[pos] = serialized;
            let tmp = path.with_extension("jsonl.tmp");
            let mut body = lines.join("\n");
            body.push('\n');
            std::fs::write(&tmp, body)?;
            let _ = std::fs::rename(&tmp, path).or_else(|_| {
                let r = std::fs::copy(&tmp, path).map(|_| ());
                let _ = std::fs::remove_file(&tmp);
                r
            });
            return Ok(());
        }
    }
    append_jsonl(path, rec)
}

/// Upsert a single completed `MapRunRecord` into `farming_runs.csv`:
/// - If a row with `auto:<run_id>` already exists (re-scan or multi-portal update), replaces that
///   row in-place while preserving its original integer `run_id` column.
/// - Otherwise appends a new row with the next sequential `run_id`.
pub fn upsert_run_csv(path: &Path, rec: &MapRunRecord, ex_per_div: f64) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    if existing.trim().is_empty() {
        return append_run_csv(path, rec, ex_per_div);
    }
    let tag = format!("auto:{}", rec.run_id);
    let mut lines: Vec<String> = existing.lines().map(|l| l.to_string()).collect();
    if let Some(pos) = lines.iter().rposition(|l| l.ends_with(&tag)) {
        let seq_id = lines[pos]
            .split(',')
            .next()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(pos);
        lines[pos] = format_run_csv_row(seq_id, rec, ex_per_div);
        let tmp = path.with_extension("csv.tmp");
        let mut body = lines.join("\n");
        body.push('\n');
        std::fs::write(&tmp, body)?;
        let _ = std::fs::rename(&tmp, path).or_else(|_| {
            let r = std::fs::copy(&tmp, path).map(|_| ());
            let _ = std::fs::remove_file(&tmp);
            r
        });
        return Ok(());
    }
    append_run_csv(path, rec, ex_per_div)
}

/// Append a single completed `MapRunRecord` to `farming_runs.csv`, creating the header row if needed
/// and auto-incrementing the integer `run_id` column based on existing rows.
pub fn append_run_csv(path: &Path, rec: &MapRunRecord, ex_per_div: f64) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let needs_header = existing.trim().is_empty();
    let next_id = if needs_header {
        1
    } else {
        existing
            .lines()
            .skip(1)
            .filter(|l| !l.trim().is_empty())
            .count()
            + 1
    };
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if needs_header {
        writeln!(file, "{FARMING_CSV_HEADER}")?;
    }
    writeln!(file, "{}", format_run_csv_row(next_id, rec, ex_per_div))?;
    Ok(())
}

/// Export a slice of `MapRunRecord`s into a fresh CSV file with the standard farming schema.
pub fn export_runs_csv(path: &Path, runs: &[MapRunRecord], ex_per_div: f64) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = String::new();
    out.push_str(FARMING_CSV_HEADER);
    out.push('\n');
    for (idx, rec) in runs.iter().enumerate() {
        out.push_str(&format_run_csv_row(idx + 1, rec, ex_per_div));
        out.push('\n');
    }
    std::fs::write(path, out)?;
    Ok(())
}

// ----------------------------------------------------------------------------- Settings & i18n

pub const MAX_HUD_TIERS: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HudTier {
    pub label: String,
    pub min_div: f64,
    pub color: String,
    pub size: f32,
}

impl Default for HudTier {
    fn default() -> Self {
        Self {
            label: "Tier".into(),
            min_div: 0.0,
            color: "#adb0ba".into(),
            size: 10.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HudTheme {
    pub mid_threshold_div: f64,
    pub high_threshold_div: f64,
    pub low_color: String,
    pub mid_color: String,
    pub high_color: String,
    pub low_size: f32,
    pub mid_size: f32,
    pub high_size: f32,
    pub unit_hint_min_div: f64,
    /// Dynamic ordered list of price tiers (ascending by `min_div`, tier 0 starts at `0.0`).
    /// Left empty by legacy `settings.json`, in which case `effective_tiers()` synthesizes
    /// the 3 standard Low/Mid/High tiers from the legacy fields above.
    #[serde(default)]
    pub tiers: Vec<HudTier>,
}

impl Default for HudTheme {
    fn default() -> Self {
        Self {
            mid_threshold_div: 1.0,
            high_threshold_div: 5.0,
            low_color: "#adb0ba".into(),
            mid_color: "#fff078".into(),
            high_color: "#4df273".into(),
            low_size: 10.0,
            mid_size: 12.0,
            high_size: 13.5,
            unit_hint_min_div: 0.25,
            tiers: Vec::new(),
        }
    }
}

impl HudTheme {
    /// Return the active ordered tiers (at least 1, ascending by `min_div`, tier 0 anchored at `0.0`).
    pub fn effective_tiers(&self) -> Vec<HudTier> {
        if self.tiers.is_empty() {
            return vec![
                HudTier {
                    label: "Low".into(),
                    min_div: 0.0,
                    color: self.low_color.clone(),
                    size: self.low_size,
                },
                HudTier {
                    label: "Mid".into(),
                    min_div: self.mid_threshold_div.max(0.0),
                    color: self.mid_color.clone(),
                    size: self.mid_size,
                },
                HudTier {
                    label: "High".into(),
                    min_div: self.high_threshold_div.max(self.mid_threshold_div.max(0.0)),
                    color: self.high_color.clone(),
                    size: self.high_size,
                },
            ];
        }
        let mut sorted = self.tiers.clone();
        sorted.sort_by(|a, b| a.min_div.total_cmp(&b.min_div));
        if let Some(first) = sorted.first_mut() {
            first.min_div = 0.0;
        }
        sorted
    }

    /// Synchronize the 3 legacy fields (`low_*`, `mid_*`, `high_*`) from `self.tiers`
    /// so older readers and logs stay meaningful after dynamic tier edits.
    pub fn sync_legacy_fields(&mut self) {
        let eff = self.effective_tiers();
        if let Some(first) = eff.first() {
            self.low_color = first.color.clone();
            self.low_size = first.size;
        }
        if let Some(mid) = eff.get(1).or_else(|| eff.first()) {
            self.mid_threshold_div = mid.min_div;
            self.mid_color = mid.color.clone();
            self.mid_size = mid.size;
        }
        if let Some(last) = eff.last() {
            self.high_threshold_div = last.min_div;
            self.high_color = last.color.clone();
            self.high_size = last.size;
        }
    }

    /// Resolve the matching `(tier_index, HudTier)` for a value in Divines.
    pub fn resolve_tier(&self, div: f64) -> (usize, HudTier) {
        let eff = self.effective_tiers();
        for (idx, tier) in eff.iter().enumerate().rev() {
            if idx == 0 || div + 1e-9 >= tier.min_div {
                return (idx, tier.clone());
            }
        }
        (0, eff.into_iter().next().unwrap_or_default())
    }

    pub fn classify(&self, div: f64) -> PriceTier {
        let eff = self.effective_tiers();
        let (idx, _) = self.resolve_tier(div);
        if eff.len() >= 3 && idx == eff.len() - 1 {
            PriceTier::Divine
        } else if idx > 0 {
            PriceTier::High
        } else {
            PriceTier::Low
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StashHistoryPoint {
    pub timestamp: DateTime<Utc>,
    pub total_div: f64,
}

pub fn load_stash_history(path: &Path) -> Vec<StashHistoryPoint> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut pts: Vec<StashHistoryPoint> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    if pts.len() > MAX_STASH_HISTORY_POINTS {
        let drain_to = pts.len() - MAX_STASH_HISTORY_POINTS;
        pts.drain(..drain_to);
    }
    pts
}

pub fn append_stash_history(path: &Path, point: &StashHistoryPoint) -> anyhow::Result<()> {
    append_jsonl(path, point)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub league: Option<String>,
    /// Manual screen-scan hotkey (`~`, `F2`, `F3`, `F4`, `Alt+S`, `Alt+E`).
    /// GGG Developer Policy: screen reading only runs once per manual key press.
    pub scan_key: String,
    pub toggle_key: String,
    pub diagnose_key: String,
    pub exact_key: String,
    pub live_trade_price: bool,
    pub trade_in_person: bool,
    pub auto_interval_seconds: f64,
    pub glance_interval_seconds: f64,
    pub auto_rumours: bool,
    pub auto_remnant: bool,
    pub auto_stash: bool,
    pub auto_map_runs: bool,
    pub enable_rare_check: bool,
    /// Run a local `pob2-core` upgrade sim on manual `Ctrl+C` in PoE2 (1 clipboard read per press).
    pub enable_ctrl_c_sim: bool,
    /// `F5` in PoE2 sends `/hideout` in chat (one command per press).
    pub enable_hideout_key: bool,
    pub tooltip_cutout: bool,
    pub start_minimized: bool,
    pub price_refresh_minutes: u32,
    pub floor_value: f64,
    pub floor_unit: String,
    pub price_unit: String,
    pub capture_game_window: bool,
    pub language: String,
    pub data_directory: String,
    pub state_directory: String,
    pub pob2_exe: Option<String>,
    pub pob2_build_xml: Option<String>,
    /// User-supplied GGG OAuth 2.1 `client_id` (empty by default; never hardcoded).
    pub oauth_client_id: Option<String>,
    /// Localhost callback port for GGG OAuth 2.1 PKCE (default 47822).
    pub oauth_redirect_port: u16,
    /// Localhost callback path for GGG OAuth 2.1 PKCE (default `/oauth/callback`).
    pub oauth_redirect_path: String,
    /// Optional custom path for auto-appending completed map runs as CSV rows.
    pub farming_csv_path: Option<String>,
    /// Number of leftmost inventory bag columns (0..=11) to skip during bag loot scans
    /// (e.g., `1` when column 0 holds permanent mapping supplies like scrolls/orbs/omens).
    pub bag_skip_left_cols: usize,
    /// Optional PoE2 1.0 Atlas cross-biome bridge passives (`Cultivate the Sea`, City histories).
    pub atlas_biome_bridges: AtlasBiomeBridges,
    /// Optional extra tabs to surface alongside the 4 primary tabs (`"runs"`, `"sim"`, `"build"`,
    /// `"theme"`, `"diag"`, `"settings"`).
    pub extra_tabs: Vec<String>,
    /// Whether muted items are hidden in the Stash view (persisted across launches).
    pub hide_muted_stash: bool,
    /// Minimum expected craft value cutoff (Divines) synced between Craft Stash UI & F7 HUD.
    pub craft_stash_min_gain_div: f64,
    /// Minimum net crafting profit (Divines) required before recommending a craft over `Sell As-Is`
    /// in Craft Lab, live `Ctrl+C` HUD, and Craft Stash (`0.0` = Off / no filter).
    #[serde(default, alias = "min_craft_net_div")]
    pub min_craft_net_div: f64,
    /// Keep the active Direct2D HUD visible when PoE2 loses foreground focus on Alt+Tab
    /// (multi-monitor ergonomics; still dismisses on Esc, movement, zone change, or minimize/exit).
    #[serde(default, alias = "keep_overlay_visible_when_unfocused")]
    pub keep_overlay_visible_when_unfocused: bool,
    pub theme: HudTheme,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            league: None,
            scan_key: "~".into(),
            toggle_key: "Alt+F".into(),
            diagnose_key: "Alt+Shift+F".into(),
            exact_key: "Alt+D".into(),
            live_trade_price: false,
            trade_in_person: false,
            auto_interval_seconds: 0.2,
            glance_interval_seconds: 0.05,
            auto_rumours: true,
            auto_remnant: true,
            auto_stash: true,
            auto_map_runs: true,
            enable_rare_check: true,
            enable_ctrl_c_sim: true,
            enable_hideout_key: true,
            tooltip_cutout: true,
            start_minimized: false,
            price_refresh_minutes: 5,
            floor_value: 0.0,
            floor_unit: "div".into(),
            price_unit: "div".into(),
            capture_game_window: true,
            language: "en".into(),
            data_directory: String::new(),
            state_directory: String::new(),
            pob2_exe: None,
            pob2_build_xml: None,
            oauth_client_id: None,
            oauth_redirect_port: 47822,
            oauth_redirect_path: "/oauth/callback".into(),
            farming_csv_path: None,
            bag_skip_left_cols: 0,
            atlas_biome_bridges: AtlasBiomeBridges::default(),
            extra_tabs: Vec::new(),
            hide_muted_stash: true,
            craft_stash_min_gain_div: 0.5,
            min_craft_net_div: 0.0,
            keep_overlay_visible_when_unfocused: false,
            theme: HudTheme::default(),
        }
    }
}

impl Settings {
    pub fn save_atomic(&self, path: &Path) -> anyhow::Result<()> {
        atomic_write_json(path, self)
    }

    pub fn load_with_backup(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(s) => s,
            Err(_) => {
                let broken = path.with_extension("broken.json");
                let _ = std::fs::copy(path, broken);
                Self::default()
            }
        }
    }
}

/// EN <-> DE item name dictionary (`data/names/de.json`).
#[derive(Debug, Default)]
pub struct NameDictionary {
    en_to_de: HashMap<String, String>,
    de_to_en: HashMap<String, String>,
}

impl NameDictionary {
    pub fn load_de(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let en_to_de: HashMap<String, String> =
            serde_json::from_str(&std::fs::read_to_string(path)?)?;
        let mut de_to_en = HashMap::with_capacity(en_to_de.len());
        for (en, de) in &en_to_de {
            de_to_en.insert(de.clone(), en.clone());
        }
        Ok(Self { en_to_de, de_to_en })
    }

    pub fn to_en<'a>(&'a self, name: &'a str) -> &'a str {
        self.de_to_en.get(name).map(|s| s.as_str()).unwrap_or(name)
    }

    pub fn to_de<'a>(&'a self, name: &'a str) -> &'a str {
        self.en_to_de.get(name).map(|s| s.as_str()).unwrap_or(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_min_craft_net_div_round_trips_and_defaults_on_legacy_json() {
        // Default must stay 0.0 so all existing callers/tests keep exact behavior
        let def = Settings::default();
        assert_eq!(def.min_craft_net_div, 0.0);

        // Legacy settings.json without minCraftNetDiv must deserialize cleanly to 0.0
        let legacy_raw = r#"{"league":"Conquerors of Wraeclast","language":"en"}"#;
        let legacy: Settings = serde_json::from_str(legacy_raw).expect("legacy settings json");
        assert_eq!(legacy.min_craft_net_div, 0.0);

        // Snake-case alias also deserializes cleanly
        let snake_raw = r#"{"min_craft_net_div":1.5}"#;
        let snake: Settings = serde_json::from_str(snake_raw).expect("snake alias settings");
        assert!((snake.min_craft_net_div - 1.5).abs() < 1e-9);

        // Round-trip via disk save_atomic + load_with_backup
        let tmp = std::env::temp_dir().join(format!(
            "poe2-settings-min-net-{}.json",
            std::process::id()
        ));
        let s = Settings {
            min_craft_net_div: 1.5,
            ..Default::default()
        };
        s.save_atomic(&tmp).expect("save settings");
        let loaded = Settings::load_with_backup(&tmp);
        let _ = std::fs::remove_file(&tmp);
        assert!((loaded.min_craft_net_div - 1.5).abs() < 1e-9);
    }

    #[test]
    fn settings_keep_overlay_visible_when_unfocused_defaults_false_and_round_trips() {
        let def = Settings::default();
        assert!(!def.keep_overlay_visible_when_unfocused);

        let legacy: Settings =
            serde_json::from_str(r#"{"league":"Conquerors of Wraeclast"}"#).expect("legacy json");
        assert!(!legacy.keep_overlay_visible_when_unfocused);

        let camel: Settings =
            serde_json::from_str(r#"{"keepOverlayVisibleWhenUnfocused":true}"#).expect("camel json");
        assert!(camel.keep_overlay_visible_when_unfocused);

        let snake: Settings =
            serde_json::from_str(r#"{"keep_overlay_visible_when_unfocused":true}"#)
                .expect("snake alias json");
        assert!(snake.keep_overlay_visible_when_unfocused);

        let tmp = std::env::temp_dir().join(format!(
            "poe2-settings-keep-overlay-{}.json",
            std::process::id()
        ));
        let s = Settings {
            keep_overlay_visible_when_unfocused: true,
            ..Default::default()
        };
        s.save_atomic(&tmp).expect("save settings");
        let loaded = Settings::load_with_backup(&tmp);
        let _ = std::fs::remove_file(&tmp);
        assert!(loaded.keep_overlay_visible_when_unfocused);
    }

    #[test]
    fn player_state_normalizes_negative_zero_in_totals_and_json() {
        assert!(normalize_zero_f64(-0.0).is_sign_positive());
        assert!(normalize_zero_f64(-1e-12).is_sign_positive());
        assert_eq!(normalize_zero_f64(-0.5), -0.5);
        assert_eq!(normalize_zero_f64(0.001), 0.001);

        let mut st = PlayerState {
            league: "Conquerors of Wraeclast".into(),
            stash_total_div: -0.0,
            inventory_total_div: -0.0,
            ..Default::default()
        };
        st.stash.insert(
            "currency".into(),
            StashTabState {
                kind: "currency".into(),
                seen_at: Utc::now(),
                total_div: -0.0,
                items: vec![PricedItemCount {
                    name: "Chaos Orb".into(),
                    count: 0,
                    unit_div: -0.0,
                    total_div: -0.0,
                }],
            },
        );
        st.inventory.push(PricedItemCount {
            name: "Exalted Orb".into(),
            count: 0,
            unit_div: -0.0,
            total_div: -0.0,
        });

        let tmp = std::env::temp_dir().join(format!(
            "poe2-state-neg-zero-{}.json",
            std::process::id()
        ));
        st.save_atomic(&tmp).expect("save state");
        let raw = std::fs::read_to_string(&tmp).expect("read state json");
        assert!(
            !raw.contains("-0.0"),
            "saved state.json must NEVER contain -0.0: {raw}"
        );

        // Even if a pre-existing state.json on disk contains `-0.0`, load_or_default heals it.
        std::fs::write(&tmp, raw.replace(": 0.0", ": -0.0")).expect("write neg-zero json");
        let loaded = PlayerState::load_or_default(&tmp);
        let _ = std::fs::remove_file(&tmp);
        assert!(loaded.stash_total_div.is_sign_positive());
        assert!(loaded.inventory_total_div.is_sign_positive());
        assert!(loaded.stash["currency"].total_div.is_sign_positive());

        // Repricing with negative-zero book entries also yields +0.0
        let mut book = PriceBook::new("Conquerors of Wraeclast");
        book.by_name.insert(
            "Chaos Orb".into(),
            crate::market::Price {
                divine: -0.0,
                ..Default::default()
            },
        );
        let mut st2 = loaded;
        st2.reprice(&book);
        assert!(st2.stash_total_div.is_sign_positive());
        assert!(st2.inventory_total_div.is_sign_positive());
        assert!(st2.stash["currency"].total_div.is_sign_positive());
    }
}
