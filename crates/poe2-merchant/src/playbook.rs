//! Canonical `morning_craft_playbook.json` model, verdict classification,
//! filtering/sorting helpers, and mtime-cached loader.

use crate::paths::{PLAYBOOK_FAVORITES_FILENAME, league_dir_under, resolve_playbook_path};
use crate::sheet::atomic_write_bytes;
use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Default cooldown between filesystem `stat` checks in [`PlaybookCache`].
pub const DEFAULT_PLAYBOOK_POLL_COOLDOWN: Duration = Duration::from_secs(2);

/// Highest `morning_craft_playbook.json` `schema_version` supported by this build.
pub const SUPPORTED_PLAYBOOK_SCHEMA_VERSION: u32 = 1;

/// Classified actionability verdict for a [`PlaybookStrategy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum StrategyVerdict {
    Go,
    Watch,
    Trap,
    Other,
}

impl StrategyVerdict {
    /// Classify a strategy from its `verdict` and `category` fields (case-insensitive).
    pub fn parse(verdict: &str, category: &str) -> Self {
        let v = verdict.trim();
        let c = category.trim();
        if v.eq_ignore_ascii_case("TRAP")
            || v.eq_ignore_ascii_case("AVOID")
            || c.eq_ignore_ascii_case("trap")
        {
            Self::Trap
        } else if v.eq_ignore_ascii_case("GO") {
            Self::Go
        } else if v.eq_ignore_ascii_case("WATCH") {
            Self::Watch
        } else {
            Self::Other
        }
    }

    /// Classify from a verdict string alone.
    pub fn from_verdict_str(verdict: &str) -> Self {
        Self::parse(verdict, "")
    }

    /// Canonical uppercase label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Go => "GO",
            Self::Watch => "WATCH",
            Self::Trap => "TRAP",
            Self::Other => "OTHER",
        }
    }

    /// Sort priority: `Go` (0) < `Watch` (1) < `Other` (2) < `Trap` (3).
    pub fn sort_rank(self) -> u8 {
        match self {
            Self::Go => 0,
            Self::Watch => 1,
            Self::Other => 2,
            Self::Trap => 3,
        }
    }
}

impl fmt::Display for StrategyVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Filter mode for playbook strategy views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PlaybookFilter {
    #[default]
    All,
    /// Pinned favorite strategies (`playbook_favorites.json`).
    Favorites,
    Go,
    Watch,
    Trap,
    /// All non-TRAP strategies (`Go`, `Watch`, `Other`).
    Actionable,
    /// Category `high_end` (endgame chase crafts).
    HighEnd,
    /// Category `profit` (repeatable liquid profit crafts).
    Profit,
    /// Category `rescue` (cheap base/snipe rescue flips).
    Rescue,
}

impl PlaybookFilter {
    /// Returns `true` if `verdict` passes this filter.
    pub fn matches(self, verdict: StrategyVerdict) -> bool {
        match self {
            Self::All => true,
            Self::Go => verdict == StrategyVerdict::Go,
            Self::Watch => verdict == StrategyVerdict::Watch,
            Self::Trap => verdict == StrategyVerdict::Trap,
            Self::Actionable => verdict != StrategyVerdict::Trap,
            Self::Favorites | Self::HighEnd | Self::Profit | Self::Rescue => false,
        }
    }
}

/// Sort order for playbook strategy queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PlaybookSort {
    /// Keep original file ordering.
    #[default]
    Original,
    /// Highest `ev_div` first (`None` last), tie-breaking by title.
    EvDesc,
    /// `GO` -> `WATCH` -> `OTHER` -> `TRAP`, then highest `ev_div` first.
    VerdictThenEvDesc,
    /// Alphabetical by title (ASCII case-insensitive).
    TitleAsc,
}

/// Summary counts of strategies by [`StrategyVerdict`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybookCounts {
    pub total: usize,
    pub go: usize,
    pub watch: usize,
    pub trap: usize,
    pub other: usize,
}

impl PlaybookCounts {
    /// Count of non-GO, non-TRAP strategies (`watch + other`) for CLI compatibility.
    pub fn watch_or_other(&self) -> usize {
        self.watch + self.other
    }
}

/// Deserialize `roi_pct` accepting either a string (e.g. `"+297% ROI"`) or a JSON number
/// (e.g. `-30` -> `"-30%"`, `145.5` -> `"145.5%"`).
fn deserialize_roi_pct<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match val {
        Some(serde_json::Value::String(s)) => s,
        Some(serde_json::Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                format!("{i}%")
            } else if let Some(u) = n.as_u64() {
                format!("{u}%")
            } else if let Some(f) = n.as_f64() {
                if f.fract().abs() < 1e-9 {
                    format!("{f:.0}%")
                } else {
                    format!("{f:.1}%")
                }
            } else {
                n.to_string()
            }
        }
        Some(serde_json::Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    })
}

/// One strategy entry loaded from `morning_craft_playbook.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaybookStrategy {
    #[serde(default)]
    pub id: String,
    #[serde(default, alias = "name")]
    pub title: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub odds_label: String,
    #[serde(default)]
    pub avg_attempts: String,
    #[serde(default, alias = "base_cost")]
    pub cost_per_attempt: String,
    #[serde(default)]
    pub exit_summary: String,
    #[serde(default)]
    pub nocraft_baseline: String,
    #[serde(default)]
    pub ev_div: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_roi_pct")]
    pub roi_pct: String,
    #[serde(default)]
    pub bankroll_rec: String,
    #[serde(default)]
    pub source: String,
    #[serde(default, alias = "steps")]
    pub decision_tree: Vec<String>,
    #[serde(default)]
    pub salvage_rules: Vec<String>,
    #[serde(default, alias = "notes")]
    pub pitfalls: String,
    #[serde(default)]
    pub buy_url: String,
    #[serde(default)]
    pub buy_label: String,
    #[serde(default)]
    pub buy_url_alt: String,
    #[serde(default)]
    pub buy_label_alt: String,
    #[serde(default)]
    pub exit_url: String,
    #[serde(default)]
    pub nocraft_url: String,
    #[serde(default)]
    pub updated_utc: String,
}

impl PlaybookStrategy {
    /// Classified [`StrategyVerdict`] combining `verdict` and `category`.
    pub fn parsed_verdict(&self) -> StrategyVerdict {
        StrategyVerdict::parse(&self.verdict, &self.category)
    }

    /// Returns `true` if this strategy passes `filter` (supporting both style categories
    /// `high_end` / `profit` / `rescue` and legacy verdict filters).
    ///
    /// Legacy/extended profit categories (`high_roi`, `volume`) and uncategorized non-TRAP
    /// strategies (`BUY & CRAFT` with empty `category`) fold cleanly into [`PlaybookFilter::Profit`]
    /// so every strategy stays reachable under the style-category filter pills.
    pub fn matches_filter(&self, filter: PlaybookFilter) -> bool {
        match filter {
            PlaybookFilter::Favorites => false,
            PlaybookFilter::HighEnd => self.category.trim().eq_ignore_ascii_case("high_end"),
            PlaybookFilter::Profit => {
                let c = self.category.trim();
                c.eq_ignore_ascii_case("profit")
                    || c.eq_ignore_ascii_case("high_roi")
                    || c.eq_ignore_ascii_case("volume")
                    || (c.is_empty() && !self.is_trap())
            }
            PlaybookFilter::Rescue => self.category.trim().eq_ignore_ascii_case("rescue"),
            other => other.matches(self.parsed_verdict()),
        }
    }

    /// Returns `true` if this strategy passes `filter`, including [`PlaybookFilter::Favorites`]
    /// when `is_favorite` is `true`.
    pub fn matches_filter_with_favorites(&self, filter: PlaybookFilter, is_favorite: bool) -> bool {
        match filter {
            PlaybookFilter::Favorites => is_favorite,
            other => self.matches_filter(other),
        }
    }

    pub fn is_go(&self) -> bool {
        self.parsed_verdict() == StrategyVerdict::Go
    }

    pub fn is_watch(&self) -> bool {
        self.parsed_verdict() == StrategyVerdict::Watch
    }

    pub fn is_trap(&self) -> bool {
        self.parsed_verdict() == StrategyVerdict::Trap
    }

    /// Expected value in divines, defaulting to `0.0` when absent.
    pub fn ev_div_or_zero(&self) -> f64 {
        self.ev_div.unwrap_or(0.0)
    }

    /// Stable key for UI expansion state (falls back to `strat-<idx>` if `id` is empty).
    pub fn effective_id(&self, fallback_index: usize) -> String {
        if self.id.is_empty() {
            format!("strat-{fallback_index}")
        } else {
            self.id.clone()
        }
    }

    /// Primary warning/reason text for TRAP entries (`pitfalls`, falling back to `nocraft_baseline`).
    pub fn trap_note(&self) -> &str {
        if !self.pitfalls.is_empty() {
            &self.pitfalls
        } else {
            &self.nocraft_baseline
        }
    }
}

/// Top-level `morning_craft_playbook.json` payload.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CraftPlaybook {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub updated_utc: String,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub strategies: Vec<PlaybookStrategy>,
}

impl CraftPlaybook {
    /// Returns a human-readable warning when the playbook declares a newer `schema_version`
    /// than supported by this build (`> 1`).
    pub fn schema_warning(&self) -> Option<String> {
        let v = self.schema_version?;
        if v > SUPPORTED_PLAYBOOK_SCHEMA_VERSION {
            Some(format!(
                "morning_craft_playbook.json uses schema_version {v} (supported: <= {SUPPORTED_PLAYBOOK_SCHEMA_VERSION}); some fields may be ignored — consider updating PoE2 Crafting Bench."
            ))
        } else {
            None
        }
    }

    /// Parse `morning_craft_playbook.json` supporting either a wrapped object
    /// (`{ "updated_utc": ..., "league": ..., "strategies": [...] }`) or a bare JSON array `[...]`.
    pub fn parse_json(raw: &str) -> Result<Self> {
        let trimmed = raw.trim_start();
        if trimmed.starts_with('[') {
            let strategies: Vec<PlaybookStrategy> =
                serde_json::from_str(trimmed).context("invalid playbook strategy array JSON")?;
            return Ok(Self {
                schema_version: None,
                updated_utc: String::new(),
                league: String::new(),
                strategies,
            });
        }

        serde_json::from_str::<Self>(trimmed).context("invalid playbook object JSON")
    }

    /// Read and parse a `morning_craft_playbook.json` file from disk.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read playbook at {}", path.display()))?;
        Self::parse_json(&raw)
    }

    /// Load `morning_craft_playbook.json` from `<root>/leagues/<slug>/`, optionally falling
    /// back to `<data_dir>/morning_craft_playbook.json`.
    pub fn load_for_league(root: &Path, data_dir: Option<&Path>, league: &str) -> Option<Self> {
        let path = resolve_playbook_path(root, data_dir, league)?;
        Self::load(&path).ok()
    }

    /// Tally strategy counts by [`StrategyVerdict`].
    pub fn counts(&self) -> PlaybookCounts {
        let mut c = PlaybookCounts {
            total: self.strategies.len(),
            ..PlaybookCounts::default()
        };
        for s in &self.strategies {
            match s.parsed_verdict() {
                StrategyVerdict::Go => c.go += 1,
                StrategyVerdict::Watch => c.watch += 1,
                StrategyVerdict::Trap => c.trap += 1,
                StrategyVerdict::Other => c.other += 1,
            }
        }
        c
    }

    /// Return strategies matching `filter` in their original order.
    pub fn filter(&self, filter: PlaybookFilter) -> Vec<&PlaybookStrategy> {
        self.strategies
            .iter()
            .filter(|s| s.matches_filter(filter))
            .collect()
    }

    /// Return strategies whose `slot` contains `slot_substr` (ASCII case-insensitive).
    pub fn filter_by_slot(&self, slot_substr: &str) -> Vec<&PlaybookStrategy> {
        let needle = slot_substr.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return self.strategies.iter().collect();
        }
        self.strategies
            .iter()
            .filter(|s| s.slot.to_ascii_lowercase().contains(&needle))
            .collect()
    }

    /// Filter by verdict and optional slot substring, then sort according to `sort`.
    pub fn query(
        &self,
        filter: PlaybookFilter,
        slot_substr: Option<&str>,
        sort: PlaybookSort,
    ) -> Vec<&PlaybookStrategy> {
        let needle = slot_substr
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let mut list: Vec<&PlaybookStrategy> = self
            .strategies
            .iter()
            .filter(|s| s.matches_filter(filter))
            .filter(|s| match &needle {
                Some(q) => s.slot.to_ascii_lowercase().contains(q),
                None => true,
            })
            .collect();

        sort_strategies(&mut list, sort);
        list
    }
}

fn cmp_ev_desc(a: Option<f64>, b: Option<f64>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(av), Some(bv)) => bv.total_cmp(&av),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Sort a slice of strategy references in place using [`PlaybookSort`].
pub fn sort_strategies(list: &mut [&PlaybookStrategy], sort: PlaybookSort) {
    match sort {
        PlaybookSort::Original => {}
        PlaybookSort::EvDesc => {
            list.sort_by(|a, b| {
                cmp_ev_desc(a.ev_div, b.ev_div)
                    .then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()))
            });
        }
        PlaybookSort::VerdictThenEvDesc => {
            list.sort_by(|a, b| {
                a.parsed_verdict()
                    .sort_rank()
                    .cmp(&b.parsed_verdict().sort_rank())
                    .then_with(|| cmp_ev_desc(a.ev_div, b.ev_div))
                    .then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()))
            });
        }
        PlaybookSort::TitleAsc => {
            list.sort_by(|a, b| {
                a.title
                    .to_ascii_lowercase()
                    .cmp(&b.title.to_ascii_lowercase())
            });
        }
    }
}

/// Resolve per-league `playbook_favorites.json` path:
/// `<state_dir>/leagues/<league_slug>/playbook_favorites.json`.
pub fn resolve_playbook_favorites_path(state_dir: &Path, league: &str) -> PathBuf {
    league_dir_under(state_dir, league).join(PLAYBOOK_FAVORITES_FILENAME)
}

fn dedup_favorite_ids(ids: &[String]) -> Vec<String> {
    let mut seen = HashSet::with_capacity(ids.len());
    let mut out = Vec::with_capacity(ids.len());
    for raw in ids {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Load ordered pinned playbook strategy IDs for `league`.
///
/// Returns an empty `Vec` if the file is missing or corrupt, and deduplicates IDs while
/// preserving exact user-pinned order.
pub fn load_playbook_favorites(state_dir: &Path, league: &str) -> Vec<String> {
    let path = resolve_playbook_favorites_path(state_dir, league);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw) else {
        return Vec::new();
    };
    dedup_favorite_ids(&parsed)
}

/// Atomically persist ordered pinned playbook strategy IDs to `playbook_favorites.json`.
pub fn save_playbook_favorites(
    state_dir: &Path,
    league: &str,
    favorites: &[String],
) -> Result<()> {
    let path = resolve_playbook_favorites_path(state_dir, league);
    let deduped = dedup_favorite_ids(favorites);
    let bytes = serde_json::to_vec_pretty(&deduped)
        .context("failed to serialize playbook favorites JSON")?;
    atomic_write_bytes(&path, &bytes)
}

/// Order `strategies` so pinned favorites always come first in exact `favorites` order
/// (`Some(0)`, `Some(1)`, ...), followed by unpinned strategies in their original order (`None`).
///
/// Returns `(orig_idx, strat, pin_rank)` tuples.
pub fn order_strategies_with_favorites<'a>(
    strategies: &'a [PlaybookStrategy],
    favorites: &[String],
) -> Vec<(usize, &'a PlaybookStrategy, Option<usize>)> {
    let mut pinned: Vec<(usize, &'a PlaybookStrategy)> = Vec::new();
    let mut is_pinned = vec![false; strategies.len()];
    let mut seen_favs = HashSet::with_capacity(favorites.len());

    for fav in favorites {
        let needle = fav.trim();
        if needle.is_empty() || !seen_favs.insert(needle) {
            continue;
        }
        for (orig_idx, strat) in strategies.iter().enumerate() {
            if !is_pinned[orig_idx] && strat.effective_id(orig_idx) == needle {
                is_pinned[orig_idx] = true;
                pinned.push((orig_idx, strat));
                break;
            }
        }
    }

    let mut out = Vec::with_capacity(strategies.len());
    for (pin_rank, (orig_idx, strat)) in pinned.into_iter().enumerate() {
        out.push((orig_idx, strat, Some(pin_rank)));
    }
    for (orig_idx, strat) in strategies.iter().enumerate() {
        if !is_pinned[orig_idx] {
            out.push((orig_idx, strat, None));
        }
    }
    out
}

/// Mtime-cached loader for `morning_craft_playbook.json`.
///
/// Throttles filesystem `stat` calls by `poll_cooldown` and only re-reads and re-parses
/// the JSON when the file path or modification timestamp changes (or when `force` is true).
#[derive(Debug)]
pub struct PlaybookCache {
    poll_cooldown: Duration,
    last_stat_check: Option<Instant>,
    cached_league_key: Option<(PathBuf, Option<PathBuf>, String)>,
    cache_key: Option<(PathBuf, Option<SystemTime>)>,
    playbook: Option<CraftPlaybook>,
}

impl Default for PlaybookCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybookCache {
    /// Create a new cache with the default 2-second poll cooldown.
    pub fn new() -> Self {
        Self::with_cooldown(DEFAULT_PLAYBOOK_POLL_COOLDOWN)
    }

    /// Create a new cache with a custom filesystem `stat` poll cooldown.
    pub fn with_cooldown(poll_cooldown: Duration) -> Self {
        Self {
            poll_cooldown,
            last_stat_check: None,
            cached_league_key: None,
            cache_key: None,
            playbook: None,
        }
    }

    /// Refresh from an explicit `path` if the cooldown expired or `force` is true.
    /// Returns `true` if the cached playbook was reloaded or cleared due to a change.
    pub fn ensure_loaded(&mut self, path: &Path, force: bool) -> bool {
        let path_changed = self
            .cache_key
            .as_ref()
            .is_some_and(|(cached_path, _)| cached_path.as_path() != path);

        if !force
            && !path_changed
            && self
                .last_stat_check
                .is_some_and(|t| t.elapsed() < self.poll_cooldown)
        {
            return false;
        }
        self.last_stat_check = Some(Instant::now());

        let mtime = std::fs::metadata(path)
            .ok()
            .and_then(|m| m.modified().ok());
        let key = (path.to_path_buf(), mtime);
        if !force && self.cache_key.as_ref() == Some(&key) {
            return false;
        }

        self.cache_key = Some(key);
        self.playbook = if mtime.is_some() {
            CraftPlaybook::load(path).ok()
        } else {
            None
        };
        true
    }

    /// Refresh for a league under `root`, optionally falling back to `data_dir`.
    /// Returns `true` if the cached playbook was reloaded or cleared.
    pub fn ensure_loaded_for_league(
        &mut self,
        root: &Path,
        data_dir: Option<&Path>,
        league: &str,
        force: bool,
    ) -> bool {
        let league_key = (
            root.to_path_buf(),
            data_dir.map(Path::to_path_buf),
            league.to_string(),
        );
        let target_changed = self.cached_league_key.as_ref() != Some(&league_key);
        if !force
            && !target_changed
            && self
                .last_stat_check
                .is_some_and(|t| t.elapsed() < self.poll_cooldown)
        {
            return false;
        }
        self.cached_league_key = Some(league_key);
        let target = resolve_playbook_path(root, data_dir, league)
            .unwrap_or_else(|| crate::paths::playbook_path(root, league));
        self.ensure_loaded(&target, force || target_changed)
    }

    /// Clear cached metadata so the next call checks the filesystem immediately.
    pub fn invalidate(&mut self) {
        self.last_stat_check = None;
        self.cached_league_key = None;
        self.cache_key = None;
    }

    /// Cached playbook, if loaded.
    pub fn playbook(&self) -> Option<&CraftPlaybook> {
        self.playbook.as_ref()
    }

    /// Cached strategies slice (empty if no playbook is loaded).
    pub fn strategies(&self) -> &[PlaybookStrategy] {
        self.playbook
            .as_ref()
            .map(|p| p.strategies.as_slice())
            .unwrap_or(&[])
    }

    /// Cached `updated_utc` timestamp (empty string if no playbook is loaded).
    pub fn updated_utc(&self) -> &str {
        self.playbook
            .as_ref()
            .map(|p| p.updated_utc.as_str())
            .unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playbook_filter_matches_style_categories_and_legacy_verdicts() {
        let mk = |id: &str, cat: &str, verdict: &str| PlaybookStrategy {
            id: id.into(),
            title: id.into(),
            category: cat.into(),
            verdict: verdict.into(),
            ..PlaybookStrategy::default()
        };
        let pb = CraftPlaybook {
            strategies: vec![
                mk("s_he", "high_end", "GO"),
                mk("s_pr", "profit", "GO"),
                mk("s_re", "rescue", "GO"),
                mk("s_trap", "trap", "TRAP"),
            ],
            ..CraftPlaybook::default()
        };

        assert_eq!(pb.filter(PlaybookFilter::All).len(), 4);
        assert_eq!(
            pb.filter(PlaybookFilter::HighEnd)
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            vec!["s_he"]
        );
        assert_eq!(
            pb.filter(PlaybookFilter::Profit)
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            vec!["s_pr"]
        );
        assert_eq!(
            pb.filter(PlaybookFilter::Rescue)
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            vec!["s_re"]
        );
        assert_eq!(pb.filter(PlaybookFilter::Go).len(), 3);
        assert_eq!(pb.filter(PlaybookFilter::Trap).len(), 1);
        assert_eq!(pb.filter(PlaybookFilter::Actionable).len(), 3);
        assert!(pb.filter(PlaybookFilter::Favorites).is_empty());
        assert!(pb.strategies[0].matches_filter_with_favorites(PlaybookFilter::Favorites, true));
        assert!(!pb.strategies[0].matches_filter_with_favorites(PlaybookFilter::Favorites, false));
    }

    #[test]
    fn playbook_favorites_roundtrip_dedup_and_corrupt_handling() {
        let dir = std::env::temp_dir().join(format!(
            "poe2-merchant-pb-fav-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "Test League";

        let expected_path = resolve_playbook_favorites_path(&dir, league);
        assert!(expected_path.ends_with(
            Path::new("leagues")
                .join("test_league")
                .join("playbook_favorites.json")
        ));

        // Missing file returns empty
        assert!(load_playbook_favorites(&dir, league).is_empty());

        // Save deduplicates while preserving exact pin order and skipping empty entries
        let raw_favs = vec![
            "strat_beta".to_string(),
            " ".to_string(),
            "strat_alpha".to_string(),
            "strat_beta".to_string(),
            "  strat_gamma  ".to_string(),
        ];
        save_playbook_favorites(&dir, league, &raw_favs).expect("save favorites");
        let loaded = load_playbook_favorites(&dir, league);
        assert_eq!(loaded, vec!["strat_beta", "strat_alpha", "strat_gamma"]);

        // External file with duplicates still deduplicates on load preserving order
        std::fs::write(
            &expected_path,
            r#"["strat_gamma", "strat_alpha", "strat_gamma", "", "strat_beta"]"#,
        )
        .expect("write manual favorites");
        assert_eq!(
            load_playbook_favorites(&dir, league),
            vec!["strat_gamma", "strat_alpha", "strat_beta"]
        );

        // Corrupt JSON gracefully returns empty vec
        std::fs::write(&expected_path, "{not valid json").expect("write corrupt favorites");
        assert!(load_playbook_favorites(&dir, league).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn order_strategies_with_favorites_preserves_exact_pin_order() {
        let mk = |id: &str| PlaybookStrategy {
            id: id.into(),
            title: id.into(),
            ..PlaybookStrategy::default()
        };
        let strategies = vec![mk("s_0"), mk("s_1"), mk("s_2"), mk("s_3")];
        let favorites = vec![
            "stale_missing".to_string(),
            "s_3".to_string(),
            "s_1".to_string(),
            "s_3".to_string(),
        ];

        let ordered = order_strategies_with_favorites(&strategies, &favorites);
        let summary: Vec<(usize, &str, Option<usize>)> = ordered
            .iter()
            .map(|(orig_idx, s, rank)| (*orig_idx, s.id.as_str(), *rank))
            .collect();
        assert_eq!(
            summary,
            vec![
                (3, "s_3", Some(0)),
                (1, "s_1", Some(1)),
                (0, "s_0", None),
                (2, "s_2", None),
            ]
        );
    }

    #[test]
    fn strategy_optional_buy_label_and_alt_url_backwards_compatible() {
        let legacy_json = r#"{
            "strategies": [
                {
                    "id": "legacy_strat",
                    "title": "Legacy Strategy",
                    "buy_url": "https://example.invalid/base"
                },
                {
                    "id": "dual_buy_strat",
                    "title": "Dual Buy Strategy",
                    "buy_url": "https://example.invalid/snipes",
                    "buy_label": "Buy Snipes ↗",
                    "buy_url_alt": "https://example.invalid/whites",
                    "buy_label_alt": "Buy 25c Whites ↗"
                }
            ]
        }"#;
        let pb = CraftPlaybook::parse_json(legacy_json).expect("parse playbook");
        assert_eq!(pb.strategies.len(), 2);

        let legacy = &pb.strategies[0];
        assert_eq!(legacy.buy_url, "https://example.invalid/base");
        assert!(legacy.buy_label.is_empty());
        assert!(legacy.buy_url_alt.is_empty());
        assert!(legacy.buy_label_alt.is_empty());

        let dual = &pb.strategies[1];
        assert_eq!(dual.buy_url, "https://example.invalid/snipes");
        assert_eq!(dual.buy_label, "Buy Snipes ↗");
        assert_eq!(dual.buy_url_alt, "https://example.invalid/whites");
        assert_eq!(dual.buy_label_alt, "Buy 25c Whites ↗");
    }
}
