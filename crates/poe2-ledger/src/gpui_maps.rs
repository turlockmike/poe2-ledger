//! PoE Overlay II-inspired Session / Leveling / Mapping Dashboard & Loot Runs Ledger
//! for `PoE2 Crafting Bench` (`gpui 0.2.2`).
//!
//! Backed by `poe2_core::session_tracker` (`Client.txt` tailing, `[SCENE] Set Source [...]`
//! readable map names, Level 1–100 XP table, append-only `session_maps.jsonl`, and
//! rate-guarded GGG OAuth character XP snapshots) plus `runs.jsonl` Map Profit Ledger.
//!
//! Zero UI-thread blocking: all `Client.txt` parsing, JSONL I/O, and optional GGG OAuth XP
//! polls execute on a single-flight background thread while live zone/session timers tick
//! smoothly from `entered_at`.

#![cfg(windows)]

use crate::AtomicFlagGuard;
use crate::gpui_app::{
    ActiveTab, BLUE, BORDER, BORDER_HI, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_DIM, GOLD_HI, GREEN,
    LedgerApp, MUTED, RECESS_BG, RED, TEXT, TEXT_SOFT, poe_btn, resolve_tier_index, status_pill,
};
use crate::gpui_charts::{SplinePoint, render_spline_area_chart_with_height, spline_hit_index};
use crate::gpui_primitives::{
    FONT_DISPLAY, FONT_UI, poe_surface, row_divider, section_kicker, shortcut_hint_strip,
};
use crate::theme_presets::{fmt_div, fmt_div_signed, parse_hex_u32};
use chrono::{DateTime, Local, Utc};
use gpui::{
    AnyElement, Bounds, Context, Div, FontWeight, MouseMoveEvent, Pixels, SharedString, div,
    prelude::*, px, relative, rgb, rgba,
};
use poe2_core::oauth::OAuthToken;
use poe2_core::session_tracker::{
    CurrentZoneSnapshot, DEFAULT_SESSION_GAP_SECS, DEFAULT_SESSION_TAIL_BYTES,
    MIN_XP_POLL_INTERVAL_SECS, MapHistoryEntry, SessionTrackerSnapshot, XpSamplePoint,
    append_map_history_entry, apply_character_xp_snapshot, compute_next_level_eta_s,
    fetch_character_xp_if_due, humanize_area_code, load_map_history,
    merge_client_log_with_persisted, parse_client_log_session, poe2_level_xp_bounds,
    recompute_session_metrics,
};
use poe2_core::state::league_state_dir;
use poe2_core::trades::discover_client_log_path;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Periodic background refresh cadence while the Mapping tab is actively viewed.
pub(crate) const SESSION_AUTO_REFRESH_SECS: u64 = 15;

// Palette accents tailored for PoE Overlay II-inspired Session bars & pills
const BAR_TRACK_BG: u32 = 0x1c1915;
const BAR_WORLD_GOLD: u32 = 0x9c8865;
const BAR_HIDEOUT_COPPER: u32 = 0x9d5b49;
const TILE_BG: u32 = 0x0c0b09;

// Shared column widths for Map History table
const HIST_LVL_W: f32 = 84.0;
const HIST_TIME_W: f32 = 96.0;
const HIST_DEATH_W: f32 = 76.0;
const HIST_XP_W: f32 = 116.0;
const HIST_LOOT_W: f32 = 118.0;

// Shared column widths for Loot Runs table
const RUN_CHEV_W: f32 = 24.0;
const RUN_TIER_W: f32 = 74.0;
const RUN_TIME_W: f32 = 72.0;
const RUN_GROSS_W: f32 = 88.0;
const RUN_COST_W: f32 = 78.0;
const RUN_NET_W: f32 = 100.0;
const RUN_PACE_W: f32 = 96.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MappingSubTab {
    #[default]
    Overview,
    Leveling,
    Mapping,
    LootRuns,
}

impl MappingSubTab {
    const ALL: [Self; 4] = [Self::Overview, Self::Leveling, Self::Mapping, Self::LootRuns];

    const fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Leveling => "Leveling",
            Self::Mapping => "Mapping",
            Self::LootRuns => "Loot Runs",
        }
    }
}

/// Baseline XP captured when entering the active zone so live per-zone XP deltas stay exact.
#[derive(Debug, Clone)]
pub(crate) struct ZoneEntryXp {
    pub(crate) area_code: String,
    pub(crate) entered_at: DateTime<Utc>,
    pub(crate) start_xp: u64,
}

/// Non-blocking UI + background worker state for the Mapping / Session dashboard.
#[derive(Debug)]
pub struct SessionUiState {
    pub(crate) subtab: MappingSubTab,
    pub(crate) snapshot: Arc<Mutex<SessionTrackerSnapshot>>,
    pub(crate) refreshing: Arc<AtomicBool>,
    pub(crate) last_zone_seen: String,
    pub(crate) last_refresh_at: Option<Instant>,
    pub(crate) last_xp_poll: Arc<Mutex<Option<Instant>>>,
    pub(crate) session_seq: Arc<AtomicU64>,
    pub(crate) last_seen_seq: u64,
    pub(crate) parsed_at: Arc<Mutex<Option<DateTime<Utc>>>>,
    pub(crate) zone_entry_xp: Arc<Mutex<Option<ZoneEntryXp>>>,
    pub(crate) status_note: Arc<Mutex<Option<String>>>,
    pub(crate) reset_cutoff: Option<DateTime<Utc>>,
    pub(crate) last_tick_sec: i64,
    pub(crate) xp_chart_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) xp_hover_idx: Option<usize>,
}

impl Default for SessionUiState {
    fn default() -> Self {
        Self {
            subtab: MappingSubTab::Overview,
            snapshot: Arc::new(Mutex::new(SessionTrackerSnapshot::default())),
            refreshing: Arc::new(AtomicBool::new(false)),
            last_zone_seen: String::new(),
            last_refresh_at: None,
            last_xp_poll: Arc::new(Mutex::new(None)),
            session_seq: Arc::new(AtomicU64::new(0)),
            last_seen_seq: 0,
            parsed_at: Arc::new(Mutex::new(None)),
            zone_entry_xp: Arc::new(Mutex::new(None)),
            status_note: Arc::new(Mutex::new(None)),
            reset_cutoff: None,
            last_tick_sec: 0,
            xp_chart_bounds: Rc::new(Cell::new(Bounds::default())),
            xp_hover_idx: None,
        }
    }
}

impl SessionUiState {
    /// Returns `true` when the background session worker published a fresher snapshot.
    pub(crate) fn poll_background_changed(&mut self) -> bool {
        let cur = self.session_seq.load(Ordering::Acquire);
        if cur != self.last_seen_seq {
            self.last_seen_seq = cur;
            true
        } else {
            false
        }
    }

    pub(crate) fn is_refreshing(&self) -> bool {
        self.refreshing.load(Ordering::Acquire)
    }

    pub(crate) fn is_periodic_refresh_due(&self) -> bool {
        match self.last_refresh_at {
            None => true,
            Some(prev) => prev.elapsed() >= Duration::from_secs(SESSION_AUTO_REFRESH_SECS),
        }
    }

    pub(crate) fn snapshot_clone(&self) -> SessionTrackerSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn snapshot_parsed_at(&self) -> Option<DateTime<Utc>> {
        *self.parsed_at.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn status_note(&self) -> Option<String> {
        self.status_note
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn maps_completed_badge(&self) -> u32 {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .maps_completed
    }

    /// Resolve a clean display zone name for the top status bar (never raw `"HideoutSummit"`).
    pub(crate) fn readable_zone_for(&self, raw_zone: Option<&str>) -> Option<String> {
        let guard = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        resolve_readable_zone(raw_zone, guard.current_zone.as_ref())
    }
}

// ----------------------------------------------------------------------------- Pure Formatting & View Math

/// Resolve the cleanest human-readable zone name from `[SCENE] Set Source [...]` or
/// `humanize_area_code(...)` fallback.
pub(crate) fn resolve_readable_zone(
    raw_zone: Option<&str>,
    current_zone: Option<&CurrentZoneSnapshot>,
) -> Option<String> {
    let trimmed_raw = raw_zone.map(str::trim).filter(|s| !s.is_empty());
    if let Some(cz) = current_zone {
        let clean_scene = cz.map_name.trim();
        match trimmed_raw {
            None => {
                if !clean_scene.is_empty() {
                    return Some(clean_scene.to_string());
                }
            }
            Some(raw) => {
                if !clean_scene.is_empty()
                    && (raw.eq_ignore_ascii_case(&cz.area_code)
                        || raw.eq_ignore_ascii_case(clean_scene))
                {
                    return Some(clean_scene.to_string());
                }
                return Some(humanize_area_code(raw));
            }
        }
    }
    trimmed_raw.map(humanize_area_code)
}

/// Format seconds as `MM:SS` (`02:15`, `13:54`) or `H:MM:SS` when >= 1 hour.
pub(crate) fn fmt_mm_ss(secs: u64) -> String {
    if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        format!("{h}:{m:02}:{s:02}")
    } else {
        let m = secs / 60;
        let s = secs % 60;
        format!("{m:02}:{s:02}")
    }
}

/// Format total session duration (`22 min, 49 sec`, `1 hr, 12 min, 05 sec`, `42 sec`).
pub(crate) fn fmt_session_duration(secs: u64) -> String {
    if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        if s == 0 {
            format!("{h} hr, {m} min")
        } else {
            format!("{h} hr, {m} min, {s} sec")
        }
    } else if secs >= 60 {
        let m = secs / 60;
        let s = secs % 60;
        format!("{m} min, {s} sec")
    } else {
        format!("{secs} sec")
    }
}

/// Format XP / XP-per-hour values compactly (`3.4B`, `25.8M`, `2.37M`, `518K`, `4.5K`, `850`).
pub(crate) fn fmt_xp_compact(val: f64) -> String {
    if !val.is_finite() {
        return "0".to_string();
    }
    let neg = val < 0.0;
    let abs = val.abs();
    let body = if abs >= 1_000_000_000.0 {
        format!("{:.1}B", abs / 1_000_000_000.0)
    } else if abs >= 10_000_000.0 {
        format!("{:.1}M", abs / 1_000_000.0)
    } else if abs >= 1_000_000.0 {
        format!("{:.2}M", abs / 1_000_000.0)
    } else if abs >= 10_000.0 {
        format!("{:.0}K", abs / 1_000.0)
    } else if abs >= 1_000.0 {
        format!("{:.1}K", abs / 1_000.0)
    } else {
        format!("{:.0}", abs)
    };
    if neg && body != "0" {
        format!("-{body}")
    } else {
        body
    }
}

/// Signed compact XP formatter (`+518K`, `+2.37M`, `-12.5M`, `0`).
pub(crate) fn fmt_xp_signed(delta: i64) -> String {
    if delta > 0 {
        format!("+{}", fmt_xp_compact(delta as f64))
    } else if delta < 0 {
        fmt_xp_compact(delta as f64)
    } else {
        "0".to_string()
    }
}

/// Format ETA seconds as `HH:MM:SS` (`21:33:26`).
pub(crate) fn fmt_eta_hms(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Clamp `(world_frac, hideout_frac)` cleanly into `[0.0, 1.0]` with `world + hideout <= 1.0`.
pub(crate) fn world_hideout_fractions(world_s: u64, hideout_s: u64) -> (f32, f32) {
    let total = world_s.saturating_add(hideout_s);
    if total == 0 {
        return (0.0, 0.0);
    }
    let world = (world_s as f64 / total as f64).clamp(0.0, 1.0) as f32;
    let hideout = (1.0 - world).clamp(0.0, 1.0);
    (world, hideout)
}

fn fmt_ago_short(ts: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - ts).num_seconds().max(0);
    if secs < 45 {
        "now".to_string()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

/// Derived live view of [`SessionTrackerSnapshot`] with live elapsed timers and optional
/// visual `Reset Session` cutoff applied.
struct EffectiveSessionView {
    character_name: String,
    character_class: String,
    league: String,
    level: u32,
    current_xp: u64,
    level_start_xp: u64,
    next_level_xp: u64,
    xp_per_hour: Option<f64>,
    next_level_eta_s: Option<u64>,
    session_start: Option<DateTime<Utc>>,
    world_s: u64,
    hideout_s: u64,
    maps_completed: u32,
    maps_per_hour: f64,
    avg_map_s: f64,
    avg_xp_per_map: Option<f64>,
    session_deaths: u32,
    current_zone: Option<CurrentZoneSnapshot>,
    current_zone_elapsed_s: u64,
    map_history: Vec<MapHistoryEntry>,
    xp_curve: Vec<XpSamplePoint>,
}

fn build_effective_view(
    snap: &SessionTrackerSnapshot,
    parsed_at: Option<DateTime<Utc>>,
    reset_cutoff: Option<DateTime<Utc>>,
    fallback_league: &str,
    now: DateTime<Utc>,
) -> EffectiveSessionView {
    let league = if snap.league.trim().is_empty() {
        fallback_league.to_string()
    } else {
        snap.league.clone()
    };

    let (current_zone_elapsed_s, extra_live_s) = if let Some(ref cz) = snap.current_zone {
        let entered_effective = reset_cutoff.map_or(cz.entered_at, |cut| cz.entered_at.max(cut));
        let elapsed = (now - entered_effective).num_seconds().max(0) as u64;
        let extra = if let Some(pa) = parsed_at {
            let since_entered_at_parse = (pa - cz.entered_at).num_seconds();
            if since_entered_at_parse >= 0
                && since_entered_at_parse <= DEFAULT_SESSION_GAP_SECS as i64
            {
                (now - pa).num_seconds().max(0) as u64
            } else {
                0
            }
        } else {
            0
        };
        (elapsed, extra)
    } else {
        (0, 0)
    };

    let (world_s, hideout_s, session_start, session_maps, xp_curve) = if let Some(cut) =
        reset_cutoff
    {
        let maps: Vec<MapHistoryEntry> = snap
            .map_history
            .iter()
            .filter(|e| !e.is_hideout && e.ended_at >= cut)
            .cloned()
            .collect();
        let mut w_s: u64 = maps
            .iter()
            .map(|e| (e.ended_at - e.started_at.max(cut)).num_seconds().max(0) as u64)
            .sum();
        if let Some(ref cz) = snap.current_zone
            && !cz.is_hideout
        {
            w_s = w_s.saturating_add(current_zone_elapsed_s);
        }
        let total_since_cut = (now - cut).num_seconds().max(0) as u64;
        let h_s = total_since_cut.saturating_sub(w_s);
        let curve: Vec<XpSamplePoint> = snap
            .xp_curve
            .iter()
            .filter(|p| p.timestamp >= cut)
            .cloned()
            .collect();
        (w_s, h_s, Some(cut), maps, curve)
    } else {
        let mut w_s = snap.session_world_s;
        let mut h_s = snap.session_hideout_s;
        if let Some(ref cz) = snap.current_zone {
            if cz.is_hideout {
                h_s = h_s.saturating_add(extra_live_s);
            } else {
                w_s = w_s.saturating_add(extra_live_s);
            }
        }
        let maps: Vec<MapHistoryEntry> = snap
            .map_history
            .iter()
            .filter(|e| !e.is_hideout)
            .filter(|e| snap.session_start.is_none_or(|s| e.started_at >= s))
            .cloned()
            .collect();
        (w_s, h_s, snap.session_start, maps, snap.xp_curve.clone())
    };

    let maps_completed = session_maps.len() as u32;
    let total_active_s = world_s.saturating_add(hideout_s);
    let maps_per_hour = if maps_completed > 0 && total_active_s > 0 {
        (maps_completed as f64) * 3600.0 / (total_active_s as f64)
    } else {
        0.0
    };
    let avg_map_s = if !session_maps.is_empty() {
        let sum: u64 = session_maps.iter().map(|e| e.duration_s).sum();
        sum as f64 / session_maps.len() as f64
    } else {
        0.0
    };
    let xp_entries: Vec<i64> = session_maps.iter().filter_map(|e| e.xp_gained).collect();
    let avg_xp_per_map = if !xp_entries.is_empty() {
        Some(xp_entries.iter().sum::<i64>() as f64 / xp_entries.len() as f64)
    } else {
        None
    };
    let session_deaths: u32 = session_maps.iter().map(|e| e.deaths).sum();

    let (xp_per_hour, next_level_eta_s) = if reset_cutoff.is_some() {
        let rate = xp_curve
            .last()
            .map(|p| p.xp_per_hour)
            .filter(|&r| r > 0.0)
            .or_else(|| {
                avg_xp_per_map
                    .filter(|&a| a > 0.0 && maps_per_hour > 0.0)
                    .map(|a| a * maps_per_hour)
            });
        let eta = rate.and_then(|r| compute_next_level_eta_s(snap.level, snap.current_xp, r));
        (rate, eta)
    } else {
        (snap.xp_per_hour, snap.next_level_eta_s)
    };

    let (level_start_xp, next_level_xp) = if snap.level > 0 && snap.next_level_xp == 0 {
        poe2_level_xp_bounds(snap.level)
    } else {
        (snap.level_start_xp, snap.next_level_xp)
    };

    let history_rows = if let Some(cut) = reset_cutoff {
        snap.map_history
            .iter()
            .filter(|e| e.ended_at >= cut)
            .cloned()
            .collect()
    } else {
        snap.map_history.clone()
    };

    EffectiveSessionView {
        character_name: snap.character_name.clone(),
        character_class: snap.character_class.clone(),
        league,
        level: snap.level,
        current_xp: snap.current_xp,
        level_start_xp,
        next_level_xp,
        xp_per_hour,
        next_level_eta_s,
        session_start,
        world_s,
        hideout_s,
        maps_completed,
        maps_per_hour,
        avg_map_s,
        avg_xp_per_map,
        session_deaths,
        current_zone: snap.current_zone.clone(),
        current_zone_elapsed_s,
        map_history: history_rows,
        xp_curve,
    }
}

// ----------------------------------------------------------------------------- Background Refresh Worker

fn discover_client_txt() -> Option<PathBuf> {
    poe2_win::capture::win::find_poe2_window()
        .and_then(|w| w.client_txt_path())
        .or_else(discover_client_log_path)
}

fn history_entry_matches(a: &MapHistoryEntry, b: &MapHistoryEntry) -> bool {
    a.area_code == b.area_code && (a.started_at - b.started_at).num_seconds().abs() <= 5
}

impl LedgerApp {
    /// Spawn a single-flight non-blocking background refresh of `Client.txt` + `session_maps.jsonl`
    /// + rate-guarded GGG OAuth character XP snapshot.
    pub(crate) fn trigger_session_refresh(&mut self) {
        if self
            .session_ui
            .refreshing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        self.session_ui.last_refresh_at = Some(Instant::now());

        let state_dir = self.state_dir.clone();
        let league = self.snap.league.clone();
        let build_meta = self.snap.active_build.as_ref().map(|b| {
            let cls = if !b.ascendancy.trim().is_empty() {
                b.ascendancy.clone()
            } else {
                b.class.clone()
            };
            (b.name.clone(), cls, b.level)
        });
        let oauth_char_meta = self
            .snap
            .oauth_characters
            .iter()
            .find(|c| c.current)
            .or_else(|| {
                self.snap
                    .oauth_characters
                    .iter()
                    .find(|c| c.league.eq_ignore_ascii_case(&league))
            })
            .or_else(|| self.snap.oauth_characters.first())
            .map(|c| (c.name.clone(), c.class.clone(), c.level, c.experience));

        let snap_arc = Arc::clone(&self.session_ui.snapshot);
        let refreshing_arc = Arc::clone(&self.session_ui.refreshing);
        let last_xp_poll_arc = Arc::clone(&self.session_ui.last_xp_poll);
        let seq_arc = Arc::clone(&self.session_ui.session_seq);
        let parsed_at_arc = Arc::clone(&self.session_ui.parsed_at);
        let zone_entry_xp_arc = Arc::clone(&self.session_ui.zone_entry_xp);
        let status_arc = Arc::clone(&self.session_ui.status_note);

        let spawn_res = std::thread::Builder::new()
            .name("poe2-session-refresh".into())
            .spawn(move || {
                let _guard = AtomicFlagGuard {
                    flag: refreshing_arc,
                    value_on_drop: false,
                };

                let client_txt = discover_client_txt();
                let mut snap = if let Some(ref log_path) = client_txt {
                    *status_arc.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    parse_client_log_session(
                        log_path,
                        DEFAULT_SESSION_TAIL_BYTES,
                        DEFAULT_SESSION_GAP_SECS,
                    )
                } else {
                    *status_arc.lock().unwrap_or_else(|e| e.into_inner()) = Some(
                        "PoE2 Client.txt not found yet — launch Path of Exile 2 or set POE2_CLIENT_TXT"
                            .to_string(),
                    );
                    SessionTrackerSnapshot::default()
                };
                let parsed_now = Utc::now();

                let jsonl_path = league_state_dir(&state_dir, &league).join("session_maps.jsonl");
                let persisted = load_map_history(&jsonl_path, 500);
                merge_client_log_with_persisted(&mut snap, &persisted);

                // Carry forward live in-memory OAuth XP samples across periodic Client.txt refreshes
                let prev_snap = snap_arc
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if snap.league.trim().is_empty() {
                    snap.league = league.clone();
                }
                if !prev_snap.xp_curve.is_empty() {
                    for pt in &prev_snap.xp_curve {
                        let dup = snap.xp_curve.iter().any(|existing| {
                            (existing.timestamp - pt.timestamp).num_seconds().abs() <= 5
                                && existing.total_xp == pt.total_xp
                        });
                        if !dup {
                            snap.xp_curve.push(pt.clone());
                        }
                    }
                    snap.xp_curve.sort_by_key(|p| p.timestamp);
                }
                if prev_snap.current_xp > snap.current_xp {
                    snap.current_xp = prev_snap.current_xp;
                    if prev_snap.level >= snap.level && prev_snap.level > 0 {
                        snap.level = prev_snap.level;
                        let (s_xp, n_xp) = poe2_level_xp_bounds(snap.level);
                        snap.level_start_xp = s_xp;
                        snap.next_level_xp = n_xp;
                    }
                    if snap.xp_per_hour.is_none() {
                        snap.xp_per_hour = prev_snap.xp_per_hour;
                        snap.next_level_eta_s = prev_snap.next_level_eta_s;
                    }
                }
                if snap.character_name.trim().is_empty() && !prev_snap.character_name.trim().is_empty()
                {
                    snap.character_name = prev_snap.character_name.clone();
                }
                if snap.character_class.trim().is_empty()
                    && !prev_snap.character_class.trim().is_empty()
                {
                    snap.character_class = prev_snap.character_class.clone();
                }

                // Fallback character metadata from loaded PoB2 build or OAuth character list
                if let Some((b_name, b_cls, b_lvl)) = build_meta {
                    if snap.character_name.trim().is_empty() && !b_name.trim().is_empty() {
                        snap.character_name = b_name;
                    }
                    if snap.character_class.trim().is_empty() && !b_cls.trim().is_empty() {
                        snap.character_class = b_cls;
                    }
                    if snap.level == 0 && b_lvl > 0 {
                        snap.level = b_lvl;
                        let (s_xp, n_xp) = poe2_level_xp_bounds(snap.level);
                        snap.level_start_xp = s_xp;
                        snap.next_level_xp = n_xp;
                        if snap.current_xp == 0 {
                            snap.current_xp = s_xp;
                        }
                    }
                }
                if let Some((o_name, o_cls, o_lvl, o_xp)) = oauth_char_meta {
                    if snap.character_name.trim().is_empty() && !o_name.trim().is_empty() {
                        snap.character_name = o_name;
                    }
                    if snap.character_class.trim().is_empty() && !o_cls.trim().is_empty() {
                        snap.character_class = o_cls;
                    }
                    if snap.level == 0 && o_lvl > 0 {
                        snap.level = o_lvl;
                        let (s_xp, n_xp) = poe2_level_xp_bounds(snap.level);
                        snap.level_start_xp = s_xp;
                        snap.next_level_xp = n_xp;
                    }
                    if let Some(exp) = o_xp
                        && exp > snap.current_xp
                    {
                        snap.current_xp = exp;
                    }
                }

                // Rate-guarded GGG OAuth character XP poll (>= 20s hard floor)
                let prev_total_xp = snap.current_xp;
                let token_path = state_dir.join("oauth_token.json");
                if let Some(token) = OAuthToken::load(&token_path)
                    && !token.is_expired()
                {
                    let mut lp = *last_xp_poll_arc.lock().unwrap_or_else(|e| e.into_inner());
                    let target_name = (!snap.character_name.trim().is_empty())
                        .then_some(snap.character_name.as_str());
                    let xp_res = fetch_character_xp_if_due(
                        &token.access_token,
                        target_name,
                        &mut lp,
                        MIN_XP_POLL_INTERVAL_SECS,
                    );
                    *last_xp_poll_arc.lock().unwrap_or_else(|e| e.into_inner()) = lp;

                    if let Ok(Some(xp)) = xp_res {
                        // Attach XP delta to the most recently completed map if it lacks XP yet
                        let zone_entry_baseline = zone_entry_xp_arc
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        if let Some(newest) = snap.map_history.first_mut()
                            && !newest.is_hideout
                            && newest.xp_total_after.is_none()
                            && (parsed_now - newest.ended_at).num_seconds().abs() <= 180
                        {
                            let base_xp = zone_entry_baseline
                                .as_ref()
                                .filter(|ze| {
                                    ze.area_code == newest.area_code
                                        && (ze.entered_at - newest.started_at).num_seconds().abs()
                                            <= 15
                                })
                                .map(|ze| ze.start_xp)
                                .or((prev_total_xp > 0).then_some(prev_total_xp));
                            if let Some(b_xp) = base_xp {
                                let delta = xp.experience as i64 - b_xp as i64;
                                newest.xp_gained = Some(delta);
                                newest.xp_total_after = Some(xp.experience);
                                newest.level_after = Some(xp.level);
                            }
                        }
                        apply_character_xp_snapshot(&mut snap, &xp);
                    }
                }

                // Track per-zone entry XP baseline so active map XP Gained updates smoothly
                if let Some(ref mut cz) = snap.current_zone
                    && snap.current_xp > 0
                {
                    let mut guard = zone_entry_xp_arc.lock().unwrap_or_else(|e| e.into_inner());
                    let same_zone = guard.as_ref().is_some_and(|ze| {
                        ze.area_code == cz.area_code
                            && (ze.entered_at - cz.entered_at).num_seconds().abs() <= 5
                    });
                    if !same_zone {
                        let start_xp = if prev_total_xp > 0 && prev_total_xp <= snap.current_xp {
                            prev_total_xp
                        } else {
                            snap.current_xp
                        };
                        *guard = Some(ZoneEntryXp {
                            area_code: cz.area_code.clone(),
                            entered_at: cz.entered_at,
                            start_xp,
                        });
                    }
                    if let Some(ref ze) = *guard {
                        let delta = snap.current_xp as i64 - ze.start_xp as i64;
                        if delta != 0 {
                            cz.xp_gained = Some(delta);
                        }
                    }
                }

                recompute_session_metrics(&mut snap);

                // Persist newly completed map runs (or runs that just acquired XP deltas)
                let mut to_persist: Vec<&MapHistoryEntry> = snap
                    .map_history
                    .iter()
                    .filter(|e| !e.is_hideout && e.duration_s > 0)
                    .take(80)
                    .filter(|entry| {
                        match persisted.iter().find(|p| history_entry_matches(entry, p)) {
                            None => true,
                            Some(old) => {
                                old.xp_total_after.is_none() && entry.xp_total_after.is_some()
                            }
                        }
                    })
                    .collect();
                to_persist.reverse();
                for entry in to_persist {
                    if let Err(e) = append_map_history_entry(&jsonl_path, entry) {
                        tracing::warn!(error = %e, "failed to persist session_maps.jsonl entry");
                        break;
                    }
                }

                *parsed_at_arc.lock().unwrap_or_else(|e| e.into_inner()) = Some(parsed_now);
                *snap_arc.lock().unwrap_or_else(|e| e.into_inner()) = snap;
                seq_arc.fetch_add(1, Ordering::Release);
            });

        if spawn_res.is_err() {
            self.session_ui.refreshing.store(false, Ordering::Release);
        }
    }

    // ------------------------------------------------------------------------- Top-Level Mapping Tab

    pub(crate) fn render_runs_tab(&mut self, cx: &mut Context<Self>) -> Div {
        if self.session_ui.last_refresh_at.is_none() {
            self.trigger_session_refresh();
        }

        let now = Utc::now();
        let snap = self.session_ui.snapshot_clone();
        let parsed_at = self.session_ui.snapshot_parsed_at();
        let view = build_effective_view(
            &snap,
            parsed_at,
            self.session_ui.reset_cutoff,
            &self.snap.league,
            now,
        );

        let header = self.render_session_header(&view, cx);
        let body = match self.session_ui.subtab {
            MappingSubTab::Overview => self.render_overview_subtab(&view, cx),
            MappingSubTab::Leveling => self.render_leveling_subtab(&view, now, cx),
            MappingSubTab::Mapping => self.render_mapping_subtab(&view),
            MappingSubTab::LootRuns => self.render_loot_runs_subtab(cx),
        };

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(header)
            .child(body)
            .child(shortcut_hint_strip(&[
                ("8", "Mapping tab"),
                ("R", "Refresh session & rates"),
                ("G", "Settings / GGG OAuth"),
            ]))
    }

    // ------------------------------------------------------------------------- Character Header Banner

    fn render_session_header(&self, view: &EffectiveSessionView, cx: &mut Context<Self>) -> Div {
        let refreshing = self.session_ui.is_refreshing();
        let char_title = if view.character_name.trim().is_empty() {
            "Mapping Session".to_string()
        } else {
            view.character_name.clone()
        };
        let zone_label = view
            .current_zone
            .as_ref()
            .map(|cz| cz.map_name.clone())
            .or_else(|| {
                self.snap
                    .current_zone
                    .as_deref()
                    .map(humanize_area_code)
            });
        let in_map = view.current_zone.as_ref().is_some_and(|cz| !cz.is_hideout);
        let xp_summary = if view.current_xp > 0 && view.next_level_xp > 0 {
            Some(format!(
                "{} / {}",
                fmt_xp_compact(view.current_xp as f64),
                fmt_xp_compact(view.next_level_xp as f64)
            ))
        } else {
            None
        };

        let mut meta_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .px(px(8.5))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(rgb(TILE_BG))
                    .border_1()
                    .border_color(rgba(0xc8aa6e38))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(GOLD_HI))
                    .child(view.league.clone()),
            );

        if !view.character_class.trim().is_empty() {
            meta_row = meta_row.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_SOFT))
                    .child(view.character_class.clone()),
            );
        }
        if view.level > 0 {
            meta_row = meta_row.child(
                div()
                    .px(px(7.5))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(rgb(GOLD_DARK))
                    .border_1()
                    .border_color(rgba(0xc8aa6e55))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(GOLD_HI))
                    .child(format!("Lv {}", view.level)),
            );
        }
        if let Some(xp_txt) = xp_summary {
            meta_row = meta_row
                .child(div().text_size(px(11.0)).text_color(rgb(DIM)).child("·"))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(MUTED))
                        .child(xp_txt),
                );
        }
        if let Some(zone_txt) = zone_label {
            meta_row = meta_row
                .child(div().text_size(px(11.0)).text_color(rgb(DIM)).child("·"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .size(px(6.5))
                                .rounded_full()
                                .bg(rgb(if in_map { GREEN } else { GOLD })),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(if in_map { TEXT } else { MUTED }))
                                .child(zone_txt),
                        ),
                );
        }

        // Sub-tab strip with antique-gold active underline
        let subtab_strip = div().flex().items_center().gap(px(4.0)).children(
            MappingSubTab::ALL.iter().enumerate().map(|(idx, &st)| {
                let active = self.session_ui.subtab == st;
                let badge_count = match st {
                    MappingSubTab::Mapping if view.maps_completed > 0 => Some(view.maps_completed as usize),
                    MappingSubTab::LootRuns if !self.snap.recent_runs.is_empty() => {
                        Some(self.snap.recent_runs.len())
                    }
                    _ => None,
                };
                div()
                    .id(("map-subtab", idx))
                    .relative()
                    .px(px(13.0))
                    .py(px(8.0))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(rgb(if active { GOLD_HI } else { MUTED }))
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.session_ui.subtab = st;
                        cx.notify();
                    }))
                    .child(SharedString::from(st.label()))
                    .when_some(badge_count, |d, cnt| {
                        d.child(
                            div()
                                .px(px(5.5))
                                .py(px(0.5))
                                .rounded_full()
                                .bg(if active {
                                    rgba(0xc8aa6e28)
                                } else {
                                    rgba(0xffffff0e)
                                })
                                .text_size(px(10.0))
                                .text_color(rgb(if active { GOLD_HI } else { MUTED }))
                                .child(cnt.to_string()),
                        )
                    })
                    .when(active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(6.0))
                                .right(px(6.0))
                                .bottom_0()
                                .h(px(2.0))
                                .rounded_full()
                                .bg(rgb(GOLD)),
                        )
                    })
            }),
        );

        let mut action_btns = div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .flex_shrink_0()
            .child(
                poe_btn("map-session-refresh")
                    .child(if refreshing { "Refreshing…" } else { "↻ Refresh" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.trigger_session_refresh();
                        this.show_toast("Refreshing Client.txt session…", GOLD);
                        cx.notify();
                    })),
            )
            .child(
                poe_btn("map-session-reset")
                    .child("Reset Session")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_ui.reset_cutoff = Some(Utc::now());
                        this.session_ui.xp_hover_idx = None;
                        this.show_toast("Session timer reset (history preserved)", GOLD);
                        cx.notify();
                    })),
            );

        if self.session_ui.reset_cutoff.is_some() {
            action_btns = action_btns.child(
                poe_btn("map-session-clear-reset")
                    .child("Full Session")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_ui.reset_cutoff = None;
                        this.show_toast("Showing full Client.txt session", GOLD);
                        cx.notify();
                    })),
            );
        }

        poe_surface()
            .p(px(0.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(16.0))
                    .pt(px(14.0))
                    .pb(px(12.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font_family(FONT_DISPLAY)
                                    .text_size(px(20.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child(char_title),
                            )
                            .child(meta_row),
                    )
                    .child(action_btns),
            )
            .child(row_divider())
            .child(div().px(px(10.0)).child(subtab_strip))
    }

    // ------------------------------------------------------------------------- Sub-tab 1: Overview

    fn render_overview_subtab(
        &self,
        view: &EffectiveSessionView,
        cx: &mut Context<Self>,
    ) -> Div {
        let current_zone_card = self.render_current_zone_card(view);
        let level_card = self.render_level_progress_card(view, cx);
        let summary_card = self.render_session_summary_card(view);

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(12.0))
                    .child(current_zone_card)
                    .child(level_card),
            )
            .child(summary_card)
    }

    fn render_current_zone_card(&self, view: &EffectiveSessionView) -> Div {
        let mut card = poe_surface().p(px(16.0)).flex().flex_col().gap(px(12.0));

        let Some(ref cz) = view.current_zone else {
            let note = self
                .session_ui
                .status_note()
                .unwrap_or_else(|| "Enter a hideout or map in PoE2 to begin live zone tracking.".into());
            return card
                .child(section_kicker("CURRENT ZONE"))
                .child(
                    div()
                        .py(px(18.0))
                        .px(px(14.0))
                        .rounded(px(5.0))
                        .bg(rgb(TILE_BG))
                        .text_size(px(12.5))
                        .text_color(rgb(MUTED))
                        .child(note),
                );
        };

        let zone_header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .child(
                        div()
                            .size(px(7.5))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(rgb(if cz.is_hideout { GOLD } else { GREEN })),
                    )
                    .child(
                        div()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(17.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(cz.map_name.clone()),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child(format!("Area level: {}", cz.area_level)),
            );

        let xp_val = cz
            .xp_gained
            .map(fmt_xp_signed)
            .unwrap_or_else(|| "—".to_string());
        let xp_col = match cz.xp_gained {
            Some(v) if v > 0 => GREEN,
            Some(v) if v < 0 => RED,
            _ => DIM,
        };

        let (third_label, third_val, third_col) = if let Some(gold) = cz.gold_gained {
            (
                "GOLD GAINED",
                fmt_xp_signed(gold),
                if gold >= 0 { GOLD_HI } else { RED },
            )
        } else {
            (
                "DEATHS",
                cz.deaths.to_string(),
                if cz.deaths > 0 { RED } else { TEXT },
            )
        };

        let tiles = div()
            .grid()
            .grid_cols(3)
            .gap(px(10.0))
            .child(recessed_stat_tile(
                "TIME SPENT",
                fmt_mm_ss(view.current_zone_elapsed_s),
                TEXT,
                if cz.is_hideout {
                    "Hideout / Hub"
                } else {
                    "Active map"
                },
            ))
            .child(recessed_stat_tile(
                "XP GAINED",
                xp_val,
                xp_col,
                if cz.xp_gained.is_some() {
                    "Current zone"
                } else {
                    "OAuth XP sample"
                },
            ))
            .child(recessed_stat_tile(
                third_label,
                third_val,
                third_col,
                if cz.gold_gained.is_some() {
                    "Zone delta"
                } else if cz.deaths == 0 {
                    "Clean run"
                } else {
                    "Slain in zone"
                },
            ));

        card = card.child(zone_header).child(tiles);
        card
    }

    fn render_level_progress_card(
        &self,
        view: &EffectiveSessionView,
        cx: &mut Context<Self>,
    ) -> Div {
        let level_span = view.next_level_xp.saturating_sub(view.level_start_xp);
        let gained_in_lvl = view.current_xp.saturating_sub(view.level_start_xp).min(level_span);
        let remaining_in_lvl = level_span.saturating_sub(gained_in_lvl);
        let progress_frac = if view.level >= 100 {
            1.0_f32
        } else if level_span > 0 {
            (gained_in_lvl as f64 / level_span as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0_f32
        };

        let headline_row = if let Some(rate) = view.xp_per_hour.filter(|&r| r > 0.0) {
            let eta_text = view
                .next_level_eta_s
                .map(|s| format!("next level in {}", fmt_eta_hms(s)))
                .unwrap_or_else(|| {
                    if view.level >= 100 {
                        "Max level".to_string()
                    } else {
                        "measuring ETA".to_string()
                    }
                });
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.0))
                        .child(
                            div()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(17.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(GOLD_HI))
                                .child(format!("{}/H", fmt_xp_compact(rate))),
                        )
                        .child(div().text_size(px(12.0)).text_color(rgb(DIM)).child("·"))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(rgb(TEXT_SOFT))
                                .child(eta_text),
                        ),
                )
                .when(view.level > 0, |d| {
                    d.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child(format!("Level {} · {:.1}%", view.level, progress_frac * 100.0)),
                    )
                })
        } else {
            let title = if view.level > 0 {
                format!("Level {}", view.level)
            } else {
                "Level-Up Progress".to_string()
            };
            let note = if self.snap.oauth_connected {
                "Complete a map to measure live XP/H & ETA"
            } else {
                "Connect GGG OAuth in Settings for live XP/H & ETA"
            };
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(10.0))
                        .child(
                            div()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(17.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(GOLD_HI))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(rgb(MUTED))
                                .child(note),
                        ),
                )
                .when(!self.snap.oauth_connected, |d| {
                    d.child(
                        div()
                            .id("lvl-open-settings")
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .bg(rgb(TILE_BG))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .text_size(px(11.0))
                            .text_color(rgb(GOLD_HI))
                            .hover(|s| s.border_color(rgb(GOLD)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.switch_to_tab(ActiveTab::Settings, cx);
                            }))
                            .child("Settings"),
                    )
                })
        };

        let left_bar_lbl = if level_span > 0 {
            fmt_xp_compact(gained_in_lvl as f64)
        } else {
            "—".to_string()
        };
        let right_bar_lbl = if level_span > 0 {
            fmt_xp_compact(remaining_in_lvl as f64)
        } else {
            "—".to_string()
        };
        let start_tick = if view.next_level_xp > 0 {
            fmt_xp_compact(view.level_start_xp as f64)
        } else {
            "0".to_string()
        };
        let next_tick = if view.next_level_xp > 0 {
            fmt_xp_compact(view.next_level_xp as f64)
        } else {
            "—".to_string()
        };

        let progress_bar = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(22.0))
                    .rounded(px(4.0))
                    .bg(rgb(BAR_TRACK_BG))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(relative(progress_frac))
                            .bg(rgb(BAR_WORLD_GOLD)),
                    )
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .px(px(9.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xf6f0e4))
                                    .child(left_bar_lbl),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(TEXT_SOFT))
                                    .child(right_bar_lbl),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.0))
                    .text_color(rgb(MUTED))
                    .child(start_tick)
                    .child(next_tick),
            );

        poe_surface()
            .p(px(16.0))
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(14.0))
            .child(headline_row)
            .child(progress_bar)
    }

    fn render_session_summary_card(&self, view: &EffectiveSessionView) -> Div {
        let total_s = view.world_s.saturating_add(view.hideout_s);
        let (world_frac, hideout_frac) = world_hideout_fractions(view.world_s, view.hideout_s);
        let world_pct = (world_frac * 100.0).round() as u32;
        let hideout_pct = if total_s > 0 {
            100u32.saturating_sub(world_pct)
        } else {
            0
        };

        let started_meta = view
            .session_start
            .map(|s| {
                format!(
                    "Started {} · {} maps",
                    s.with_timezone(&Local).format("%H:%M"),
                    view.maps_completed
                )
            })
            .unwrap_or_else(|| format!("{} maps completed", view.maps_completed));

        poe_surface()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(section_kicker("SESSION SUMMARY"))
                            .child(
                                div()
                                    .font_family(FONT_DISPLAY)
                                    .text_size(px(22.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(fmt_session_duration(total_s)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child(started_meta),
                    ),
            )
            // Full-width horizontal stacked bar (World gold | Hideout terracotta)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .w_full()
                            .h(px(24.0))
                            .rounded(px(4.0))
                            .bg(rgb(BAR_TRACK_BG))
                            .overflow_hidden()
                            .flex()
                            .flex_row()
                            .when(world_frac > 0.0, |d| {
                                d.child(
                                    div()
                                        .h_full()
                                        .w(relative(world_frac))
                                        .bg(rgb(BAR_WORLD_GOLD)),
                                )
                            })
                            .when(hideout_frac > 0.0, |d| {
                                d.child(
                                    div()
                                        .h_full()
                                        .w(relative(hideout_frac))
                                        .bg(rgb(BAR_HIDEOUT_COPPER)),
                                )
                            }),
                    )
                    // Bottom timeline ticks: 00:00 | split time | total time
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.0))
                            .text_color(rgb(MUTED))
                            .child("00:00")
                            .child(fmt_mm_ss(view.world_s))
                            .child(fmt_mm_ss(total_s)),
                    ),
            )
            // Centered diamond legend
            .child(
                div()
                    .pt(px(2.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(28.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(BAR_WORLD_GOLD))
                                    .child("◆"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(MUTED))
                                    .child("Time in World"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child(fmt_mm_ss(view.world_s)),
                            )
                            .when(total_s > 0, |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(DIM))
                                        .child(format!("({world_pct}%)")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(BAR_HIDEOUT_COPPER))
                                    .child("◆"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(MUTED))
                                    .child("Time in Hideout"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child(fmt_mm_ss(view.hideout_s)),
                            )
                            .when(total_s > 0, |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(DIM))
                                        .child(format!("({hideout_pct}%)")),
                                )
                            }),
                    ),
            )
    }

    // ------------------------------------------------------------------------- Sub-tab 2: Leveling

    fn render_leveling_subtab(
        &self,
        view: &EffectiveSessionView,
        now: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> Div {
        let level_card = self.render_level_progress_card(view, cx);

        // Build spline series for Experience Gain chart
        let curve = &view.xp_curve;
        let chart_body: Div = if curve.len() >= 2 {
            let max_rate = curve
                .iter()
                .map(|p| p.xp_per_hour)
                .fold(0.0_f64, f64::max);
            let (scale, unit_label) = if max_rate >= 1_000_000.0 {
                (1_000_000.0, "M XP/H")
            } else if max_rate >= 1_000.0 {
                (1_000.0, "K XP/H")
            } else {
                (1.0, "XP/H")
            };

            let t0 = curve.first().map(|p| p.timestamp.timestamp_millis()).unwrap_or(0);
            let t1 = curve.last().map(|p| p.timestamp.timestamp_millis()).unwrap_or(t0);
            let span_ms = (t1 - t0).max(1) as f64;

            let spline_pts: Vec<SplinePoint> = curve
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let x_norm = if t1 > t0 {
                        ((p.timestamp.timestamp_millis() - t0) as f64 / span_ms).clamp(0.0, 1.0)
                            as f32
                    } else {
                        i as f32 / (curve.len().saturating_sub(1).max(1) as f32)
                    };
                    SplinePoint {
                        x_norm,
                        value: (p.xp_per_hour / scale).max(0.0),
                        label: fmt_ago_short(p.timestamp, now),
                    }
                })
                .collect();

            let tick_count = 5usize.min(curve.len());
            let x_ticks: Vec<(f32, String)> = (0..tick_count)
                .map(|i| {
                    let frac = i as f32 / (tick_count.saturating_sub(1).max(1) as f32);
                    let ts_ms = t0 + ((t1 - t0) as f64 * frac as f64).round() as i64;
                    let lbl = DateTime::from_timestamp_millis(ts_ms)
                        .map(|dt| fmt_ago_short(dt, now))
                        .unwrap_or_default();
                    (frac, lbl)
                })
                .collect();

            let hovered = self.session_ui.xp_hover_idx.and_then(|i| curve.get(i));
            let active_sample = hovered.or_else(|| curve.last());
            let readout = active_sample
                .map(|p| {
                    format!(
                        "{} · {}/H",
                        fmt_ago_short(p.timestamp, now),
                        fmt_xp_compact(p.xp_per_hour)
                    )
                })
                .unwrap_or_default();

            let hover_pts = spline_pts.clone();
            let bounds_for_move = Rc::clone(&self.session_ui.xp_chart_bounds);

            poe_surface()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .font_family(FONT_DISPLAY)
                                        .text_size(px(15.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT))
                                        .child("Experience Gain"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(MUTED))
                                        .child(format!("({unit_label})")),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(GOLD_HI))
                                .child(readout),
                        ),
                )
                .child(
                    div()
                        .id("xp-curve-stage")
                        .w_full()
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            let idx = spline_hit_index(
                                ev.position.x,
                                bounds_for_move.get(),
                                &hover_pts,
                            );
                            if this.session_ui.xp_hover_idx != idx {
                                this.session_ui.xp_hover_idx = idx;
                                cx.notify();
                            }
                        }))
                        .child(render_spline_area_chart_with_height(
                            spline_pts,
                            x_ticks,
                            None,
                            Rc::clone(&self.session_ui.xp_chart_bounds),
                            220.0,
                        )),
                )
        } else {
            let explanation = if self.snap.oauth_connected {
                "XP samples accumulate automatically on map exits and periodic GGG OAuth polls (every 20s+)."
            } else {
                "Connect GGG OAuth in Settings to automatically sample character XP on map exits and plot live XP/H."
            };
            poe_surface()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child("Experience Gain"),
                )
                .child(
                    div()
                        .py(px(44.0))
                        .px(px(20.0))
                        .rounded(px(5.0))
                        .bg(rgb(TILE_BG))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(TEXT_SOFT))
                                .child(if curve.len() == 1 {
                                    "1 XP sample recorded — waiting for next map exit"
                                } else {
                                    "No XP velocity samples yet"
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(rgb(MUTED))
                                .child(explanation),
                        )
                        .when(!self.snap.oauth_connected, |d| {
                            d.child(
                                poe_btn("xp-empty-settings")
                                    .mt(px(4.0))
                                    .child("Open Settings → GGG OAuth")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.switch_to_tab(ActiveTab::Settings, cx);
                                    })),
                            )
                        }),
                )
        };

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(level_card)
            .child(chart_body)
    }

    // ------------------------------------------------------------------------- Sub-tab 3: Mapping

    fn render_mapping_subtab(&self, view: &EffectiveSessionView) -> Div {
        let avg_div_per_map = if !self.snap.recent_runs.is_empty() {
            let sum: f64 = self.snap.recent_runs.iter().map(|r| r.net_div).sum();
            Some(sum / self.snap.recent_runs.len() as f64)
        } else {
            None
        };

        let avg_xp_str = view
            .avg_xp_per_map
            .map(|v| fmt_xp_signed(v.round() as i64))
            .unwrap_or_else(|| "—".to_string());
        let avg_xp_col = match view.avg_xp_per_map {
            Some(v) if v > 0.0 => GREEN,
            Some(v) if v < 0.0 => RED,
            _ => DIM,
        };

        let (fifth_label, fifth_val, fifth_col, fifth_sub) = if view.session_deaths > 0 {
            (
                "DEATHS",
                view.session_deaths.to_string(),
                RED,
                avg_div_per_map
                    .map(|d| format!("Avg {} d/map", fmt_div_signed(d)))
                    .unwrap_or_else(|| "This session".into()),
            )
        } else if let Some(avg_d) = avg_div_per_map {
            (
                "AVG DIV PER MAP",
                format!("{} d", fmt_div_signed(avg_d)),
                if avg_d >= 0.0 { GOLD_HI } else { RED },
                "0 deaths this session".to_string(),
            )
        } else {
            ("DEATHS", "0".to_string(), TEXT, "Clean session".to_string())
        };

        let summary_strip = poe_surface()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_kicker("MAPPING SUMMARY"))
            .child(
                div()
                    .grid()
                    .grid_cols(5)
                    .gap(px(10.0))
                    .child(recessed_stat_tile(
                        "MAPS COMPLETED",
                        view.maps_completed.to_string(),
                        TEXT,
                        "Active session",
                    ))
                    .child(recessed_stat_tile(
                        "MAPS PER HOUR",
                        if view.maps_per_hour > 0.0 {
                            format!("{:.1}", view.maps_per_hour)
                        } else {
                            "—".to_string()
                        },
                        GOLD_HI,
                        "World + hideout pace",
                    ))
                    .child(recessed_stat_tile(
                        "AVERAGE MAP TIME",
                        if view.avg_map_s > 0.0 {
                            fmt_mm_ss(view.avg_map_s.round() as u64)
                        } else {
                            "—".to_string()
                        },
                        TEXT,
                        "Completed maps",
                    ))
                    .child(recessed_stat_tile(
                        "AVERAGE XP PER MAP",
                        avg_xp_str,
                        avg_xp_col,
                        if view.avg_xp_per_map.is_some() {
                            "Per completed map"
                        } else {
                            "Needs OAuth XP"
                        },
                    ))
                    .child(recessed_stat_tile(
                        fifth_label,
                        fifth_val,
                        fifth_col,
                        &fifth_sub,
                    )),
            );

        // Map History table (borderless matte obsidian + row_divider hairlines)
        let table_header = div()
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .font_family(FONT_UI)
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(MUTED))
            .child(div().flex_1().min_w(px(180.0)).child("Map name"))
            .child(
                div()
                    .w(px(HIST_LVL_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Area level"),
            )
            .child(
                div()
                    .w(px(HIST_TIME_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Time spent"),
            )
            .child(
                div()
                    .w(px(HIST_DEATH_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Deaths"),
            )
            .child(
                div()
                    .w(px(HIST_XP_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("XP gained"),
            )
            .child(
                div()
                    .w(px(HIST_LOOT_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Gold / Loot"),
            );

        let visible_rows: Vec<&MapHistoryEntry> = view
            .map_history
            .iter()
            .filter(|e| !e.is_hideout)
            .take(100)
            .collect();

        let rows_elem = if visible_rows.is_empty() {
            div()
                .py(px(36.0))
                .flex()
                .justify_center()
                .text_size(px(13.0))
                .text_color(rgb(MUTED))
                .child(
                    self.session_ui
                        .status_note()
                        .unwrap_or_else(|| {
                            "No completed maps recorded yet. Enter a map and return to Hideout."
                                .to_string()
                        }),
                )
        } else {
            let mut list = div().flex().flex_col();
            for (idx, entry) in visible_rows.iter().enumerate() {
                if idx > 0 {
                    list = list.child(row_divider());
                }
                let ended_local = entry
                    .ended_at
                    .with_timezone(&Local)
                    .format("%H:%M")
                    .to_string();

                // Cross-reference runs.jsonl loot net_div if a matching map run exists within ±90s
                let matched_div = self
                    .snap
                    .recent_runs
                    .iter()
                    .find(|r| {
                        (r.ended_at - entry.ended_at).num_seconds().abs() <= 90
                            && (r.area.eq_ignore_ascii_case(&entry.area_code)
                                || r.area.eq_ignore_ascii_case(&entry.map_name))
                    })
                    .map(|r| r.net_div);

                let xp_cell: AnyElement = match entry.xp_gained {
                    Some(xp) if xp > 0 => positive_emerald_pill(fmt_xp_signed(xp)).into_any_element(),
                    Some(xp) if xp < 0 => div()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(rgba(0xe868681e))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(RED))
                        .child(fmt_xp_signed(xp))
                        .into_any_element(),
                    Some(_) => div()
                        .text_size(px(12.0))
                        .text_color(rgb(DIM))
                        .child("0")
                        .into_any_element(),
                    None => div()
                        .text_size(px(12.0))
                        .text_color(rgb(DIM))
                        .child("—")
                        .into_any_element(),
                };

                let loot_cell: AnyElement = if let Some(net_d) = matched_div {
                    if net_d > 0.005 {
                        positive_emerald_pill(format!("{} d", fmt_div_signed(net_d)))
                            .into_any_element()
                    } else if net_d < -0.005 {
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(RED))
                            .child(format!("{} d", fmt_div_signed(net_d)))
                            .into_any_element()
                    } else {
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(DIM))
                            .child("0.00 d")
                            .into_any_element()
                    }
                } else if let Some(gold) = entry.gold_gained {
                    if gold > 0 {
                        positive_emerald_pill(format!("{}g", fmt_xp_signed(gold)))
                            .into_any_element()
                    } else {
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(DIM))
                            .child(format!("{gold}g"))
                            .into_any_element()
                    }
                } else {
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(DIM))
                        .child("—")
                        .into_any_element()
                };

                let deaths_cell: AnyElement = if entry.deaths > 0 {
                    div()
                        .px(px(7.0))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(rgba(0xe8686820))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(RED))
                        .child(entry.deaths.to_string())
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(DIM))
                        .child("0")
                        .into_any_element()
                };

                list = list.child(
                    div()
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .hover(|s| s.bg(rgba(0xc8aa6e0c)))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(180.0))
                                .flex()
                                .items_baseline()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(TEXT))
                                        .truncate()
                                        .child(entry.map_name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(DIM))
                                        .child(ended_local),
                                ),
                        )
                        .child(
                            div()
                                .w(px(HIST_LVL_W))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .text_size(px(12.0))
                                .text_color(rgb(TEXT_SOFT))
                                .child(entry.area_level.to_string()),
                        )
                        .child(
                            div()
                                .w(px(HIST_TIME_W))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .text_size(px(12.0))
                                .text_color(rgb(TEXT_SOFT))
                                .child(fmt_mm_ss(entry.duration_s)),
                        )
                        .child(
                            div()
                                .w(px(HIST_DEATH_W))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .child(deaths_cell),
                        )
                        .child(
                            div()
                                .w(px(HIST_XP_W))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .child(xp_cell),
                        )
                        .child(
                            div()
                                .w(px(HIST_LOOT_W))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .child(loot_cell),
                        ),
                );
            }
            list
        };

        let history_card = poe_surface()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .px(px(2.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("Map History"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child(format!("{} runs shown", visible_rows.len())),
                    ),
            )
            .child(table_header)
            .child(row_divider())
            .child(rows_elem);

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(summary_strip)
            .child(history_card)
    }

    // ------------------------------------------------------------------------- Sub-tab 4: Loot Runs

    fn render_loot_runs_subtab(&self, cx: &mut Context<Self>) -> Div {
        let runs = &self.snap.recent_runs;
        let tiers = self.snap.theme.effective_tiers();
        let total_net: f64 = runs.iter().map(|r| r.net_div).sum();
        let total_gross: f64 = runs.iter().map(|r| r.gross_div).sum();
        let total_cost: f64 = runs.iter().map(|r| r.cost_div).sum();
        let profitable = runs.iter().filter(|r| r.net_div > 0.0).count();
        let total_active_s: f64 = runs.iter().map(|r| r.active_s).sum();
        let avg_active_m = if runs.is_empty() {
            0.0
        } else {
            (total_active_s / runs.len() as f64) / 60.0
        };
        let pace = self.snap.session_div_per_hr;

        let kpis = poe_surface()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_kicker("LOOT RUN LEDGER"))
            .child(
                div()
                    .grid()
                    .grid_cols(4)
                    .gap(px(10.0))
                    .child(recessed_stat_tile(
                        "SESSION PACE",
                        format!("{} d/hr", fmt_div(pace)),
                        if pace < 0.0 { RED } else { GOLD_HI },
                        "Active map time only",
                    ))
                    .child(recessed_stat_tile(
                        "TOTAL NET",
                        format!("{} d", fmt_div_signed(total_net)),
                        if total_net >= 0.0 { GREEN } else { RED },
                        &format!(
                            "Gross {}d · Cost {}d",
                            fmt_div(total_gross),
                            fmt_div(total_cost)
                        ),
                    ))
                    .child(recessed_stat_tile(
                        "MAPS RECORDED",
                        runs.len().to_string(),
                        TEXT,
                        &if runs.is_empty() {
                            "No loot runs yet".into()
                        } else {
                            format!(
                                "Profitable: {}/{} ({:.0}%)",
                                profitable,
                                runs.len(),
                                (profitable as f64 / runs.len() as f64) * 100.0
                            )
                        },
                    ))
                    .child(recessed_stat_tile(
                        "AVG ACTIVE TIME",
                        format!("{:.1}m", avg_active_m),
                        GOLD_HI,
                        &format!("Total active: {:.1}m", total_active_s / 60.0),
                    )),
            );

        // Aligned 8-column Loot Runs table (borderless matte obsidian + row_divider)
        let run_header = div()
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .font_family(FONT_UI)
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(MUTED))
            .child(div().w(px(RUN_CHEV_W)).flex_shrink_0())
            .child(div().flex_1().min_w(px(160.0)).child("Area"))
            .child(div().w(px(RUN_TIER_W)).flex_shrink_0().child("Waystone"))
            .child(
                div()
                    .w(px(RUN_TIME_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Active"),
            )
            .child(
                div()
                    .w(px(RUN_GROSS_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Gross"),
            )
            .child(
                div()
                    .w(px(RUN_COST_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Cost"),
            )
            .child(
                div()
                    .w(px(RUN_NET_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Net"),
            )
            .child(
                div()
                    .w(px(RUN_PACE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Pace"),
            );

        let table_card = poe_surface()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .px(px(2.0))
                    .font_family(FONT_DISPLAY)
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT))
                    .child("Recent Map Profit Runs"),
            )
            .child(run_header)
            .child(row_divider())
            .child(if runs.is_empty() {
                div()
                    .py(px(36.0))
                    .flex()
                    .justify_center()
                    .text_size(px(13.0))
                    .text_color(rgb(MUTED))
                    .child("Complete a map and scan your inventory in Hideout to record your first loot run.")
            } else {
                div().flex().flex_col().children(
                    runs.iter().rev().take(60).enumerate().map(|(i, run)| {
                        let expanded =
                            self.expanded_run_id.as_deref() == Some(run.run_id.as_str());
                        let run_id = run.run_id.clone();
                        let total_s = run.active_s.round().max(0.0) as u64;
                        let net_col = if run.net_div < 0.0 {
                            RED
                        } else {
                            parse_hex_u32(
                                &tiers[resolve_tier_index(&tiers, run.net_div)].color,
                            )
                        };
                        let ws_label = run
                            .waystone
                            .as_ref()
                            .and_then(|w| {
                                w.tier.map(|t| format!("T{t} · {}m", w.mods.len()))
                            })
                            .unwrap_or_else(|| "—".into());
                        let corrupted =
                            run.waystone.as_ref().is_some_and(|w| w.corrupted);
                        let ended_local = run
                            .ended_at
                            .with_timezone(&Local)
                            .format("%H:%M")
                            .to_string();
                        let area_display = humanize_area_code(&run.area);

                        div()
                            .flex()
                            .flex_col()
                            .when(i > 0, |d| d.child(row_divider()))
                            .child(
                                div()
                                    .id(("mrun", i))
                                    .w_full()
                                    .px(px(12.0))
                                    .py(px(9.0))
                                    .cursor_pointer()
                                    .bg(if expanded {
                                        rgb(CARD_2)
                                    } else {
                                        rgba(0x00000000)
                                    })
                                    .hover(|s| s.bg(rgba(0xc8aa6e0e)))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.expanded_run_id =
                                            if this.expanded_run_id.as_deref()
                                                == Some(run_id.as_str())
                                            {
                                                None
                                            } else {
                                                Some(run_id.clone())
                                            };
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .w(px(RUN_CHEV_W))
                                            .flex_shrink_0()
                                            .text_size(px(12.0))
                                            .text_color(rgb(GOLD))
                                            .child(if expanded { "▾" } else { "▸" }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(160.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(7.0))
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(TEXT))
                                                    .truncate()
                                                    .child(area_display),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(rgb(DIM))
                                                    .child(format!(
                                                        "L{} · {}",
                                                        run.area_level, ended_local
                                                    )),
                                            )
                                            .when(corrupted, |d| {
                                                d.child(status_pill(
                                                    "Corrupted",
                                                    None,
                                                    RED,
                                                    0x261212,
                                                    0x692929,
                                                ))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .w(px(RUN_TIER_W))
                                            .flex_shrink_0()
                                            .text_size(px(12.0))
                                            .text_color(rgb(GOLD_HI))
                                            .child(ws_label),
                                    )
                                    .child(
                                        div()
                                            .w(px(RUN_TIME_W))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .text_size(px(12.0))
                                            .text_color(rgb(TEXT_SOFT))
                                            .child(fmt_mm_ss(total_s)),
                                    )
                                    .child(
                                        div()
                                            .w(px(RUN_GROSS_W))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .text_size(px(12.0))
                                            .text_color(rgb(MUTED))
                                            .child(format!("{}d", fmt_div(run.gross_div))),
                                    )
                                    .child(
                                        div()
                                            .w(px(RUN_COST_W))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .text_size(px(12.0))
                                            .text_color(rgb(DIM))
                                            .child(format!("{}d", fmt_div(run.cost_div))),
                                    )
                                    .child(
                                        div()
                                            .w(px(RUN_NET_W))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .gap(px(3.0))
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(net_col))
                                                    .child(fmt_div_signed(run.net_div)),
                                            )
                                            .child(self.div_icon(14.0)),
                                    )
                                    .child(
                                        div()
                                            .w(px(RUN_PACE_W))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(GOLD_HI))
                                            .child(format!("{} d/hr", fmt_div(run.div_per_hr))),
                                    ),
                            )
                            .when(expanded, |d| d.child(self.render_run_drawer(run)))
                    }),
                )
            });

        div().flex().flex_col().gap(px(14.0)).child(kpis).child(table_card)
    }

    fn render_run_drawer(&self, run: &poe2_core::state::MapRunRecord) -> Div {
        let mut ws_pills: Vec<AnyElement> = Vec::new();
        let mut ws_mods: Vec<String> = Vec::new();
        for biome in &run.biomes {
            ws_pills.push(
                status_pill(biome, None, GREEN, 0x101c15, 0x264834).into_any_element(),
            );
        }
        if let Some(ref ov) = run.map_overlay {
            if let Some(r) = ov.rarity_inc_pct {
                ws_pills.push(
                    status_pill(&format!("+{r}% inc IIR"), None, BLUE, 0x131b24, 0x2c4257)
                        .into_any_element(),
                );
            }
            if let Some(r) = ov.rarity_more_pct {
                ws_pills.push(
                    status_pill(&format!("+{r}% more IIR"), None, BLUE, 0x131b24, 0x2c4257)
                        .into_any_element(),
                );
            }
            if let Some(p) = ov.pack_size_inc_pct {
                ws_pills.push(
                    status_pill(&format!("+{p}% Pack"), None, TEXT_SOFT, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            if let Some(m) = ov.rare_monsters_inc_pct {
                ws_pills.push(
                    status_pill(&format!("+{m}% Rares"), None, GOLD_HI, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            for mech in &ov.mechanics {
                ws_pills.push(
                    status_pill(mech, None, GOLD_HI, GOLD_DARK, GOLD).into_any_element(),
                );
            }
            let summary = ov.mods_summary();
            if !summary.is_empty() && ws_mods.is_empty() {
                for part in summary.split("; ") {
                    ws_mods.push(part.to_string());
                }
            }
        }
        if let Some(ref ws) = run.waystone {
            if let Some(t) = ws.tier {
                ws_pills.push(
                    status_pill(&format!("Tier {t}"), None, GOLD_HI, GOLD_DARK, GOLD)
                        .into_any_element(),
                );
            }
            if let Some(r) = ws.item_rarity {
                ws_pills.push(
                    status_pill(&format!("+{r}% IIR"), None, BLUE, 0x131b24, 0x2c4257)
                        .into_any_element(),
                );
            }
            if let Some(p) = ws.pack_size {
                ws_pills.push(
                    status_pill(&format!("+{p}% Pack"), None, TEXT_SOFT, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            if let Some(m) = ws.monster_rarity {
                ws_pills.push(
                    status_pill(&format!("+{m}% Rares"), None, GOLD_HI, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            if let Some(rev) = ws.revives {
                ws_pills.push(
                    status_pill(&format!("{rev} Revives"), None, MUTED, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            for m in &ws.mods {
                ws_mods.push(m.text.clone());
            }
        }

        let has_pills = !ws_pills.is_empty();
        div()
            .p(px(14.0))
            .bg(rgb(RECESS_BG))
            .rounded(px(5.0))
            .mb(px(6.0))
            .grid()
            .grid_cols(2)
            .gap(px(16.0))
            // Left: Waystone & Tablets
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(GOLD_HI))
                            .child("Waystone & Tablets"),
                    )
                    .when(has_pills, |d| {
                        d.child(div().flex().flex_wrap().gap(px(5.0)).children(ws_pills))
                    })
                    .when(ws_mods.is_empty() && !has_pills && run.tablets.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(DIM))
                                .child("No staged waystone or tablet mods captured for this run."),
                        )
                    })
                    .children(ws_mods.into_iter().take(10).map(|m| {
                        div()
                            .pl(px(8.0))
                            .border_l_2()
                            .border_color(rgb(GOLD_DIM))
                            .text_size(px(11.5))
                            .text_color(rgb(TEXT_SOFT))
                            .child(m)
                    }))
                    .children(run.tablets.iter().map(|tab| {
                        let title = tab.kind.as_deref().unwrap_or("Tablet");
                        let uses = tab
                            .uses_remaining
                            .map(|u| format!(" ({u} uses)"))
                            .unwrap_or_default();
                        div()
                            .mt(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(GOLD))
                                    .child(format!("{title}{uses}")),
                            )
                            .children(tab.mods.iter().take(4).map(|m| {
                                div()
                                    .pl(px(8.0))
                                    .border_l_2()
                                    .border_color(rgb(BORDER_HI))
                                    .text_size(px(11.0))
                                    .text_color(rgb(MUTED))
                                    .child(m.text.clone())
                            }))
                    })),
            )
            // Right: Itemized Loot Delta
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(format!("Itemized Loot Delta ({})", run.loot_delta.len())),
                    )
                    .when(run.loot_delta.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(DIM))
                                .child("No inventory bag delta recorded for this map."),
                        )
                    })
                    .children(run.loot_delta.iter().take(16).map(|ld| {
                        let gain = ld.value_div >= 0.0;
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(rgb(0x15120f))
                            .border_l_2()
                            .border_color(rgb(if gain { GREEN } else { RED }))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(self.icon_framed(&ld.name, 26.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(rgb(TEXT))
                                            .truncate()
                                            .child(ld.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(MUTED))
                                            .child(format!("{:+}", ld.count_delta)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.0))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(if gain { GREEN } else { RED }))
                                                    .child(fmt_div_signed(ld.value_div)),
                                            )
                                            .child(self.div_icon(13.0)),
                                    ),
                            )
                    })),
            )
    }
}

// ----------------------------------------------------------------------------- Local UI Helpers

fn recessed_stat_tile(label: &str, value: String, value_color: u32, subtitle: &str) -> Div {
    div()
        .p(px(12.0))
        .rounded(px(5.0))
        .bg(rgb(TILE_BG))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .font_family(FONT_UI)
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family(FONT_UI)
                .text_size(px(20.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(value_color))
                .child(value),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(DIM))
                .child(subtitle.to_string()),
        )
}

fn positive_emerald_pill(text: String) -> Div {
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(rgba(0x4df2731a))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(GREEN))
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpui_app::ActiveTab;
    use chrono::TimeZone;

    #[test]
    fn duration_and_eta_formatters_match_overlay_conventions() {
        assert_eq!(fmt_mm_ss(0), "00:00");
        assert_eq!(fmt_mm_ss(135), "02:15");
        assert_eq!(fmt_mm_ss(834), "13:54");
        assert_eq!(fmt_mm_ss(3661), "1:01:01");

        assert_eq!(fmt_session_duration(0), "0 sec");
        assert_eq!(fmt_session_duration(49), "49 sec");
        assert_eq!(fmt_session_duration(22 * 60 + 49), "22 min, 49 sec");
        assert_eq!(fmt_session_duration(3600 + 12 * 60 + 5), "1 hr, 12 min, 5 sec");
        assert_eq!(fmt_session_duration(7200 + 30 * 60), "2 hr, 30 min");

        assert_eq!(fmt_eta_hms(0), "00:00:00");
        assert_eq!(fmt_eta_hms(21 * 3600 + 33 * 60 + 26), "21:33:26");
    }

    #[test]
    fn xp_compact_and_signed_formatters_cover_all_scales() {
        assert_eq!(fmt_xp_compact(3_400_000_000.0), "3.4B");
        assert_eq!(fmt_xp_compact(3_638_186_694.0), "3.6B");
        assert_eq!(fmt_xp_compact(25_800_000.0), "25.8M");
        assert_eq!(fmt_xp_compact(247_500_000.0), "247.5M");
        assert_eq!(fmt_xp_compact(11_500_000.0), "11.5M");
        assert_eq!(fmt_xp_compact(2_370_000.0), "2.37M");
        assert_eq!(fmt_xp_compact(518_000.0), "518K");
        assert_eq!(fmt_xp_compact(4_500.0), "4.5K");
        assert_eq!(fmt_xp_compact(850.0), "850");
        assert_eq!(fmt_xp_compact(f64::NAN), "0");

        assert_eq!(fmt_xp_signed(518_000), "+518K");
        assert_eq!(fmt_xp_signed(2_370_000), "+2.37M");
        assert_eq!(fmt_xp_signed(-12_500_000), "-12.5M");
        assert_eq!(fmt_xp_signed(0), "0");
    }

    #[test]
    fn mapping_tab_slugs_and_primary_promotion_work() {
        assert_eq!(ActiveTab::from_slug("mapping"), Some(ActiveTab::Runs));
        assert_eq!(ActiveTab::from_slug("session"), Some(ActiveTab::Runs));
        assert_eq!(ActiveTab::from_slug("maps"), Some(ActiveTab::Runs));
        assert_eq!(ActiveTab::from_slug("runs"), Some(ActiveTab::Runs));
        assert_eq!(ActiveTab::Runs.label(), "Mapping");
        assert_eq!(ActiveTab::PRIMARY.len(), 8);
        assert_eq!(ActiveTab::PRIMARY[7], ActiveTab::Runs);
    }

    #[test]
    fn world_hideout_bar_fractions_clamp_and_sum_cleanly() {
        assert_eq!(world_hideout_fractions(0, 0), (0.0, 0.0));
        assert_eq!(world_hideout_fractions(100, 0), (1.0, 0.0));
        assert_eq!(world_hideout_fractions(0, 100), (0.0, 1.0));
        let (w, h) = world_hideout_fractions(13 * 60 + 54, 8 * 60 + 55);
        assert!((0.0..=1.0).contains(&w));
        assert!((0.0..=1.0).contains(&h));
        assert!(((w + h) - 1.0).abs() < 1e-6);
        assert!((w - 0.6092).abs() < 0.002);
    }

    #[test]
    fn readable_zone_prefers_scene_name_and_humanizes_raw_fallback() {
        let ts = Utc.with_ymd_and_hms(2026, 12, 31, 18, 0, 0).unwrap();
        let cz = CurrentZoneSnapshot {
            map_name: "Plateau of the Gods Hideout".into(),
            area_code: "HideoutSummit".into(),
            area_level: 65,
            entered_at: ts,
            is_hideout: true,
            deaths: 0,
            xp_gained: None,
            gold_gained: None,
        };
        assert_eq!(
            resolve_readable_zone(Some("HideoutSummit"), Some(&cz)).as_deref(),
            Some("Plateau of the Gods Hideout")
        );
        assert_eq!(
            resolve_readable_zone(Some("MapBluff"), Some(&cz)).as_deref(),
            Some("Bluff")
        );
        assert_eq!(
            resolve_readable_zone(Some("HideoutSummit"), None).as_deref(),
            Some("Summit Hideout")
        );
        assert_eq!(resolve_readable_zone(None, None), None);
    }
}
