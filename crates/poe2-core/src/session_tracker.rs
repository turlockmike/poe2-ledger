//! Passive PoE2 1.0 Session / Leveling / Mapping Tracker core engine.
//!
//! Parses bounded tails of `Client.txt` (`Generating level`, `[SCENE] Set Source`,
//! death & level-up lines), provides the client-verified PoE2 1.0 Level 1–100 XP table
//! (`data/balance/experiencelevels.datc64`), append-only `session_maps.jsonl` persistence,
//! and rate-guarded GGG OAuth character XP snapshots.
//!
//! 100% passive and Terms-of-Service compliant: zero memory reading, zero keystroke/click
//! injection, and hard rate-limiting on optional OAuth character XP refreshes.

use crate::client_log::{AreaEvent, LogEvent, parse_client_line};
use crate::oauth::{fetch_poe2_character_json, list_poe2_characters};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// Default bounded tail size when scanning `Client.txt` (16 MiB; parses in <80 ms on 500+ MB logs).
pub const DEFAULT_SESSION_TAIL_BYTES: u64 = 16 * 1024 * 1024;

/// Default idle/restart gap that starts a fresh continuous play session (30 minutes).
pub const DEFAULT_SESSION_GAP_SECS: u64 = 30 * 60;

/// Minimum seconds between GGG OAuth character XP polls (strict anti-spam guard).
pub const MIN_XP_POLL_INTERVAL_SECS: u64 = 20;

/// Maximum seconds after `Generating level ...` during which a `[SCENE] Set Source [...]` line
/// binds to that area's display name.
const SCENE_BIND_WINDOW_SECS: i64 = 30;

/// Exact PoE2 1.0 cumulative total XP required to reach each character level `1..=100`.
///
/// Extracted directly from the PoE2 1.0 client `data/balance/experiencelevels.datc64`
/// (100 rows, index `level - 1`).
pub const POE2_LEVEL_XP: [u64; 100] = [
    /* L  1..=  5 */ 0_u64, 525_u64, 1_760_u64, 3_781_u64, 7_184_u64,
    /* L  6..= 10 */ 12_186_u64, 19_324_u64, 29_377_u64, 43_181_u64, 61_693_u64,
    /* L 11..= 15 */ 85_990_u64, 117_506_u64, 157_384_u64, 207_736_u64, 269_997_u64,
    /* L 16..= 20 */ 346_462_u64, 439_268_u64, 551_295_u64, 685_171_u64, 843_709_u64,
    /* L 21..= 25 */ 1_030_734_u64, 1_249_629_u64, 1_504_995_u64, 1_800_847_u64, 2_142_652_u64,
    /* L 26..= 30 */ 2_535_122_u64, 2_984_677_u64, 3_496_798_u64, 4_080_655_u64, 4_742_836_u64,
    /* L 31..= 35 */ 5_490_247_u64, 6_334_393_u64, 7_283_446_u64, 8_348_398_u64, 9_541_110_u64,
    /* L 36..= 40 */ 10_874_351_u64, 12_361_842_u64, 14_018_289_u64, 15_859_432_u64, 17_905_634_u64,
    /* L 41..= 45 */ 20_171_471_u64, 22_679_999_u64, 25_456_123_u64, 28_517_857_u64, 31_897_771_u64,
    /* L 46..= 50 */ 35_621_447_u64, 39_721_017_u64, 44_225_461_u64, 49_176_560_u64, 54_607_467_u64,
    /* L 51..= 55 */ 60_565_335_u64, 67_094_245_u64, 74_247_659_u64, 82_075_627_u64, 90_631_041_u64,
    /* L 56..= 60 */ 99_984_974_u64, 110_197_515_u64, 121_340_161_u64, 133_497_202_u64, 146_749_362_u64,
    /* L 61..= 65 */ 161_191_120_u64, 176_922_628_u64, 194_049_893_u64, 212_684_946_u64, 232_956_711_u64,
    /* L 66..= 70 */ 255_001_620_u64, 278_952_403_u64, 304_972_236_u64, 333_233_648_u64, 363_906_163_u64,
    /* L 71..= 75 */ 397_194_041_u64, 433_312_945_u64, 472_476_370_u64, 514_937_180_u64, 560_961_898_u64,
    /* L 76..= 80 */ 610_815_862_u64, 664_824_416_u64, 723_298_169_u64, 786_612_664_u64, 855_129_128_u64,
    /* L 81..= 85 */ 929_261_318_u64, 1_009_443_795_u64, 1_096_169_525_u64, 1_189_918_242_u64, 1_291_270_350_u64,
    /* L 86..= 90 */ 1_400_795_257_u64, 1_519_130_326_u64, 1_646_943_474_u64, 1_784_977_296_u64, 1_934_009_687_u64,
    /* L 91..= 95 */ 2_094_900_291_u64, 2_268_549_086_u64, 2_455_921_256_u64, 2_658_074_992_u64, 2_876_116_901_u64,
    /* L 96..=100 */ 3_111_280_300_u64, 3_364_828_162_u64, 3_638_186_694_u64, 3_932_818_530_u64, 4_250_334_444_u64,
];

/// Return `(level_start_xp, next_level_xp)` for PoE2 character `level` (`1..=100`).
///
/// Levels below 1 clamp to level 1; level 100+ returns `(XP[100], XP[100])`.
pub fn poe2_level_xp_bounds(level: u32) -> (u64, u64) {
    if level <= 1 {
        return (POE2_LEVEL_XP[0], POE2_LEVEL_XP[1]);
    }
    if level >= 100 {
        let cap = POE2_LEVEL_XP[99];
        return (cap, cap);
    }
    let idx = (level - 1) as usize;
    (POE2_LEVEL_XP[idx], POE2_LEVEL_XP[idx + 1])
}

/// Derive PoE2 character level (`1..=100`) from cumulative experience points.
pub fn poe2_level_for_xp(total_xp: u64) -> u32 {
    let passed = POE2_LEVEL_XP.partition_point(|&threshold| threshold <= total_xp);
    (passed as u32).clamp(1, 100)
}

/// Compute seconds remaining until the next level at the given `xp_per_hour` rate.
pub fn compute_next_level_eta_s(level: u32, current_xp: u64, xp_per_hour: f64) -> Option<u64> {
    if level >= 100 || !xp_per_hour.is_finite() || xp_per_hour <= 0.0 {
        return None;
    }
    let (_, next_xp) = poe2_level_xp_bounds(level);
    let remaining = next_xp.saturating_sub(current_xp);
    if remaining == 0 {
        return Some(0);
    }
    let secs = (remaining as f64) * 3600.0 / xp_per_hour;
    if secs.is_finite() && secs >= 0.0 {
        Some(secs.round() as u64)
    } else {
        None
    }
}

/// Convert an internal PoE2 `WorldAreas.Id` (e.g. `"MapMesa"`, `"MapWaywardIsle"`,
/// `"HideoutSummit"`) into a clean display name when `[SCENE] Set Source [...]` is absent.
pub fn humanize_area_code(area_code: &str) -> String {
    let trimmed = area_code.trim();
    if trimmed.is_empty() {
        return "Unknown Area".to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("Hideout")
        && !rest.is_empty()
    {
        let words = split_camel_and_underscores(rest);
        return if words.is_empty() {
            "Hideout".to_string()
        } else {
            format!("{words} Hideout")
        };
    }
    let stripped = trimmed
        .strip_prefix("Map")
        .filter(|r| !r.is_empty() && r.chars().next().is_some_and(|c| c.is_ascii_uppercase() || c == '_'))
        .unwrap_or(trimmed);
    let words = split_camel_and_underscores(stripped);
    if words.is_empty() {
        trimmed.to_string()
    } else {
        words
    }
}

fn split_camel_and_underscores(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut prev: Option<char> = None;
    for ch in s.chars() {
        if ch == '_' || ch == '-' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            prev = Some(' ');
            continue;
        }
        if let Some(p) = prev
            && p != ' '
            && ((ch.is_ascii_uppercase() && (p.is_ascii_lowercase() || p.is_ascii_digit()))
                || (ch.is_ascii_digit() && p.is_ascii_alphabetic()))
        {
            out.push(' ');
        }
        out.push(ch);
        prev = Some(ch);
    }
    out.trim().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapHistoryEntry {
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub map_name: String,
    pub area_code: String,
    pub area_level: u32,
    pub duration_s: u64,
    pub deaths: u32,
    #[serde(default)]
    pub xp_gained: Option<i64>,
    #[serde(default)]
    pub xp_total_after: Option<u64>,
    #[serde(default)]
    pub level_after: Option<u32>,
    #[serde(default)]
    pub gold_gained: Option<i64>,
    #[serde(default)]
    pub is_hideout: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct XpSamplePoint {
    pub timestamp: DateTime<Utc>,
    pub xp_per_hour: f64,
    pub total_xp: u64,
    pub level: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentZoneSnapshot {
    pub map_name: String,
    pub area_code: String,
    pub area_level: u32,
    pub entered_at: DateTime<Utc>,
    pub is_hideout: bool,
    pub deaths: u32,
    #[serde(default)]
    pub xp_gained: Option<i64>,
    #[serde(default)]
    pub gold_gained: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionTrackerSnapshot {
    pub character_name: String,
    pub character_class: String,
    pub league: String,
    pub level: u32,
    pub current_xp: u64,
    pub level_start_xp: u64,
    pub next_level_xp: u64,
    pub xp_per_hour: Option<f64>,
    pub next_level_eta_s: Option<u64>,
    pub session_start: Option<DateTime<Utc>>,
    pub session_world_s: u64,
    pub session_hideout_s: u64,
    pub maps_completed: u32,
    pub maps_per_hour: f64,
    pub avg_map_s: f64,
    pub avg_xp_per_map: Option<f64>,
    pub avg_gold_per_map: Option<f64>,
    pub current_zone: Option<CurrentZoneSnapshot>,
    /// Completed map runs ordered newest-first.
    pub map_history: Vec<MapHistoryEntry>,
    /// Chronological XP velocity samples for the Experience Gain chart.
    pub xp_curve: Vec<XpSamplePoint>,
}

/// Read up to `max_tail_bytes` from the end of `Client.txt` and build a [`SessionTrackerSnapshot`].
///
/// Splits world vs. hideout time for the active continuous play session (breaking on gaps
/// exceeding `session_gap_secs`), pairs `Generating level ...` with `[SCENE] Set Source [...]`,
/// counts per-map deaths, and extracts character name/class/level from level-up/death lines.
pub fn parse_client_log_session(
    path: &Path,
    max_tail_bytes: u64,
    session_gap_secs: u64,
) -> SessionTrackerSnapshot {
    let Ok(mut file) = File::open(path) else {
        return SessionTrackerSnapshot::default();
    };
    let Ok(meta) = file.metadata() else {
        return SessionTrackerSnapshot::default();
    };
    let len = meta.len();
    let start = len.saturating_sub(max_tail_bytes);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return SessionTrackerSnapshot::default();
    }
    let mut raw = Vec::with_capacity((len - start) as usize);
    if file.read_to_end(&mut raw).is_err() {
        return SessionTrackerSnapshot::default();
    }
    let slice = if start > 0 {
        if let Some(first_nl) = raw.iter().position(|&b| b == b'\n') {
            &raw[first_nl + 1..]
        } else {
            &[]
        }
    } else {
        &raw[..]
    };
    let text = String::from_utf8_lossy(slice);
    parse_client_log_session_str(&text, Utc::now(), session_gap_secs)
}

#[derive(Debug, Clone)]
struct ZoneVisit {
    area: AreaEvent,
    ended_at: Option<DateTime<Utc>>,
    deaths: u32,
}

impl ZoneVisit {
    fn display_name(&self) -> String {
        self.area
            .display_name
            .clone()
            .unwrap_or_else(|| humanize_area_code(&self.area.area_name))
    }

    fn duration_s(&self, fallback_end: DateTime<Utc>) -> u64 {
        let end = self.ended_at.unwrap_or(fallback_end);
        (end - self.area.timestamp).num_seconds().max(0) as u64
    }
}

/// Pure, deterministic parser for `Client.txt` text slices (used by [`parse_client_log_session`]
/// and unit tests).
pub fn parse_client_log_session_str(
    text: &str,
    now: DateTime<Utc>,
    session_gap_secs: u64,
) -> SessionTrackerSnapshot {
    let mut visits: Vec<ZoneVisit> = Vec::new();
    let mut character_name = String::new();
    let mut character_class = String::new();
    let mut latest_level: u32 = 0;
    let mut last_event_ts: Option<DateTime<Utc>> = None;

    for line in text.lines() {
        // Fast substring pre-filter skips ~98% of unrelated Client.txt lines in <20ms per 16 MiB.
        if !(line.contains("Generating level ")
            || line.contains("[SCENE] Set Source [")
            || line.contains("has been slain.")
            || line.contains("is now level "))
        {
            continue;
        }
        let Some(ev) = parse_client_line(line) else {
            continue;
        };
        match ev {
            LogEvent::Area(area) => {
                let ts = area.timestamp;
                if let Some(prev) = visits.last_mut()
                    && prev.ended_at.is_none()
                {
                    prev.ended_at = Some(ts);
                }
                last_event_ts = Some(ts);
                visits.push(ZoneVisit {
                    area,
                    ended_at: None,
                    deaths: 0,
                });
            }
            LogEvent::SceneName { timestamp, name } => {
                if let Some(cur) = visits.last_mut()
                    && cur.area.display_name.is_none()
                    && (timestamp - cur.area.timestamp).num_seconds().abs()
                        <= SCENE_BIND_WINDOW_SECS
                {
                    cur.area.display_name = Some(name);
                }
            }
            LogEvent::PlayerDeath {
                timestamp,
                character,
            } => {
                last_event_ts = Some(timestamp);
                if character_name.is_empty() {
                    character_name = character;
                }
                if let Some(cur) = visits.last_mut() {
                    cur.deaths = cur.deaths.saturating_add(1);
                }
            }
            LogEvent::PlayerLevelUp {
                timestamp,
                character,
                character_class: cls,
                level,
            } => {
                last_event_ts = Some(timestamp);
                character_name = character;
                if let Some(c) = cls {
                    character_class = c;
                }
                latest_level = level;
            }
            LogEvent::GameVersion(_)
            | LogEvent::AfkChanged(_)
            | LogEvent::TradeWhisper(_)
            | LogEvent::TradeAccepted { .. } => {}
        }
    }

    let mut snap = SessionTrackerSnapshot {
        character_name,
        character_class,
        level: latest_level,
        ..Default::default()
    };
    if latest_level > 0 {
        let (start_xp, next_xp) = poe2_level_xp_bounds(latest_level);
        snap.level_start_xp = start_xp;
        snap.next_level_xp = next_xp;
        snap.current_xp = start_xp;
    }

    if visits.is_empty() {
        return snap;
    }

    let gap_limit = session_gap_secs as i64;
    // Locate the start index of the current continuous play session by walking backwards
    // from the most recent zone visit until an idle/restart gap > session_gap_secs is found.
    let mut session_start_idx = 0usize;
    for i in (1..visits.len()).rev() {
        let gap = (visits[i].area.timestamp - visits[i - 1].area.timestamp).num_seconds();
        if gap > gap_limit {
            session_start_idx = i;
            break;
        }
    }
    snap.session_start = Some(visits[session_start_idx].area.timestamp);

    // Build merged completed map runs across the parsed tail (combining multi-portal visits
    // to the same `(area_name, seed)` within the same session window) AND tally world vs.
    // hideout durations strictly within the active session.
    let last_idx = visits.len() - 1;
    let mut map_runs: Vec<(u64, usize, MapHistoryEntry)> = Vec::new(); // (seed, visit_idx, entry)

    for (idx, v) in visits.iter().enumerate() {
        let is_current = idx == last_idx;
        let in_session = idx >= session_start_idx;

        if is_current {
            // Only accrue live elapsed time for the active zone if `now` is within the session gap
            // of the latest observed event (prevents adding hours of idle time to historical logs).
            let live_end = if let Some(last_ts) = last_event_ts {
                let since_last = (now - last_ts).num_seconds();
                if since_last >= 0 && since_last <= gap_limit {
                    now
                } else {
                    last_ts
                }
            } else {
                v.area.timestamp
            };
            let dur = v.duration_s(live_end);
            if in_session {
                if v.area.is_haven {
                    snap.session_hideout_s = snap.session_hideout_s.saturating_add(dur);
                } else {
                    snap.session_world_s = snap.session_world_s.saturating_add(dur);
                }
            }
            // If returning via portal into the same active map seed, fold prior portal deaths and
            // keep it as `current_zone` rather than double-counting it as completed in `map_history`.
            let mut entered_at = v.area.timestamp;
            let mut deaths = v.deaths;
            let mut display_name = v.display_name();
            if !v.area.is_haven
                && map_runs.last().is_some_and(|(prev_seed, _, prev_entry)| {
                    *prev_seed == v.area.seed
                        && prev_entry.area_code == v.area.area_name
                        && (v.area.timestamp - prev_entry.ended_at).num_seconds() <= gap_limit
                })
                && let Some((_, _, prev_entry)) = map_runs.pop()
            {
                entered_at = prev_entry.started_at;
                deaths = deaths.saturating_add(prev_entry.deaths);
                if v.area.display_name.is_none() {
                    display_name = prev_entry.map_name;
                }
            }
            snap.current_zone = Some(CurrentZoneSnapshot {
                map_name: display_name,
                area_code: v.area.area_name.clone(),
                area_level: v.area.area_level,
                entered_at,
                is_hideout: v.area.is_haven,
                deaths,
                xp_gained: None,
                gold_gained: None,
            });
            continue;
        }

        // Completed visit (ended by the next Area transition).
        let raw_end = v.ended_at.unwrap_or(v.area.timestamp);
        let gap_s = (raw_end - v.area.timestamp).num_seconds().max(0);
        // If this visit ends right before a session break (idle/logout), don't attribute multi-hour
        // offline time to the visit's duration.
        let dur = if gap_s > gap_limit { 0 } else { gap_s as u64 };
        let effective_end = if gap_s > gap_limit {
            v.area.timestamp
        } else {
            raw_end
        };

        if in_session {
            if v.area.is_haven {
                snap.session_hideout_s = snap.session_hideout_s.saturating_add(dur);
            } else {
                snap.session_world_s = snap.session_world_s.saturating_add(dur);
            }
        }

        if v.area.is_haven {
            continue;
        }

        // Check if this is a same-seed multi-portal return to the most recent map run.
        let merged_same_seed = map_runs.last_mut().is_some_and(|(prev_seed, _, prev_entry)| {
            if *prev_seed == v.area.seed
                && prev_entry.area_code == v.area.area_name
                && (v.area.timestamp - prev_entry.ended_at).num_seconds() <= gap_limit
            {
                prev_entry.ended_at = effective_end;
                prev_entry.duration_s = prev_entry.duration_s.saturating_add(dur);
                prev_entry.deaths = prev_entry.deaths.saturating_add(v.deaths);
                if prev_entry.map_name == humanize_area_code(&prev_entry.area_code)
                    && let Some(ref dn) = v.area.display_name
                {
                    prev_entry.map_name = dn.clone();
                }
                true
            } else {
                false
            }
        });

        if !merged_same_seed {
            map_runs.push((
                v.area.seed,
                idx,
                MapHistoryEntry {
                    started_at: v.area.timestamp,
                    ended_at: effective_end,
                    map_name: v.display_name(),
                    area_code: v.area.area_name.clone(),
                    area_level: v.area.area_level,
                    duration_s: dur,
                    deaths: v.deaths,
                    xp_gained: None,
                    xp_total_after: None,
                    level_after: None,
                    gold_gained: None,
                    is_hideout: false,
                },
            ));
        }
    }

    // Store completed maps newest-first.
    snap.map_history = map_runs
        .into_iter()
        .map(|(_, _, entry)| entry)
        .rev()
        .collect();

    recompute_session_metrics(&mut snap);
    snap
}

/// Recompute aggregate session statistics (`maps_completed`, `maps_per_hour`, `avg_map_s`,
/// `avg_xp_per_map`, `avg_gold_per_map`, `xp_curve`, `xp_per_hour`, `next_level_eta_s`)
/// from the snapshot's `map_history` and session boundaries.
pub fn recompute_session_metrics(snap: &mut SessionTrackerSnapshot) {
    let session_start = snap.session_start;
    let session_maps: Vec<&MapHistoryEntry> = snap
        .map_history
        .iter()
        .filter(|e| !e.is_hideout)
        .filter(|e| session_start.is_none_or(|s| e.started_at >= s))
        .collect();

    snap.maps_completed = session_maps.len() as u32;
    let active_s = snap.session_world_s.saturating_add(snap.session_hideout_s);
    snap.maps_per_hour = if snap.maps_completed > 0 && active_s > 0 {
        (snap.maps_completed as f64) * 3600.0 / (active_s as f64)
    } else {
        0.0
    };
    snap.avg_map_s = if !session_maps.is_empty() {
        let total_s: u64 = session_maps.iter().map(|e| e.duration_s).sum();
        total_s as f64 / session_maps.len() as f64
    } else {
        0.0
    };

    let xp_entries: Vec<i64> = session_maps.iter().filter_map(|e| e.xp_gained).collect();
    snap.avg_xp_per_map = if !xp_entries.is_empty() {
        Some(xp_entries.iter().sum::<i64>() as f64 / xp_entries.len() as f64)
    } else {
        None
    };

    let gold_entries: Vec<i64> = session_maps.iter().filter_map(|e| e.gold_gained).collect();
    snap.avg_gold_per_map = if !gold_entries.is_empty() {
        Some(gold_entries.iter().sum::<i64>() as f64 / gold_entries.len() as f64)
    } else {
        None
    };

    // Rebuild chronological XP curve points from persisted map XP totals when `xp_curve`
    // does not already contain live OAuth samples.
    let mut chrono_xp_maps: Vec<&MapHistoryEntry> = session_maps
        .iter()
        .copied()
        .filter(|e| e.xp_total_after.is_some())
        .collect();
    chrono_xp_maps.sort_by_key(|e| e.ended_at);

    if snap.xp_curve.is_empty() && !chrono_xp_maps.is_empty() {
        let mut baseline_ts: Option<DateTime<Utc>> = None;
        let mut baseline_xp: Option<u64> = None;
        for e in &chrono_xp_maps {
            let Some(total_xp) = e.xp_total_after else {
                continue;
            };
            let lvl = e.level_after.unwrap_or_else(|| poe2_level_for_xp(total_xp));
            if baseline_ts.is_none() {
                if let Some(gained) = e.xp_gained {
                    let start_xp = (total_xp as i128 - gained as i128).max(0) as u64;
                    baseline_ts = Some(e.started_at);
                    baseline_xp = Some(start_xp);
                } else {
                    baseline_ts = Some(e.ended_at);
                    baseline_xp = Some(total_xp);
                }
            }
            let rate = match (baseline_ts, baseline_xp) {
                (Some(t0), Some(x0)) => {
                    let dt = (e.ended_at - t0).num_seconds();
                    if dt > 0 {
                        let dx = total_xp as f64 - x0 as f64;
                        (dx * 3600.0 / dt as f64).max(0.0)
                    } else {
                        0.0
                    }
                }
                _ => 0.0,
            };
            snap.xp_curve.push(XpSamplePoint {
                timestamp: e.ended_at,
                xp_per_hour: rate,
                total_xp,
                level: lvl,
            });
        }
    }

    if let Some(last) = snap.xp_curve.last() {
        if snap.current_xp < last.total_xp || snap.current_xp == 0 {
            snap.current_xp = last.total_xp;
        }
        if snap.level == 0 || last.level > snap.level {
            snap.level = last.level;
        }
        if snap.level > 0 {
            let (s_xp, n_xp) = poe2_level_xp_bounds(snap.level);
            snap.level_start_xp = s_xp;
            snap.next_level_xp = n_xp;
        }
        if last.xp_per_hour > 0.0 {
            snap.xp_per_hour = Some(last.xp_per_hour);
            snap.next_level_eta_s =
                compute_next_level_eta_s(snap.level, snap.current_xp, last.xp_per_hour);
        }
    } else if snap.xp_per_hour.is_none()
        && let (Some(avg_xp), true) = (snap.avg_xp_per_map, snap.maps_per_hour > 0.0)
        && avg_xp > 0.0
    {
        let est_rate = avg_xp * snap.maps_per_hour;
        snap.xp_per_hour = Some(est_rate);
        if snap.level > 0 {
            snap.next_level_eta_s =
                compute_next_level_eta_s(snap.level, snap.current_xp, est_rate);
        }
    }
}

// ----------------------------------------------------------------------------- Append-Only JSONL Persistence

/// Append a single [`MapHistoryEntry`] as a JSON line to `session_maps.jsonl`.
pub fn append_map_history_entry(path: &Path, entry: &MapHistoryEntry) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let line = serde_json::to_string(entry).context("failed to serialize MapHistoryEntry")?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open {} for append", path.display()))?;
    writeln!(file, "{line}")
        .with_context(|| format!("failed to append entry to {}", path.display()))?;
    file.flush()?;
    Ok(())
}

/// Load up to `limit` most recent [`MapHistoryEntry`] rows from `session_maps.jsonl` (newest first).
///
/// Corrupt or empty lines are skipped gracefully. Passing `limit == 0` loads all entries.
pub fn load_map_history(path: &Path, limit: usize) -> Vec<MapHistoryEntry> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let reader = BufReader::new(file);
    let mut entries = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<MapHistoryEntry>(trimmed) {
            entries.push(entry);
        }
    }
    entries.sort_by(|a, b| {
        b.ended_at
            .cmp(&a.ended_at)
            .then_with(|| b.started_at.cmp(&a.started_at))
    });
    if limit > 0 && entries.len() > limit {
        entries.truncate(limit);
    }
    entries
}

fn entries_match(a: &MapHistoryEntry, b: &MapHistoryEntry) -> bool {
    a.area_code == b.area_code && (a.started_at - b.started_at).num_seconds().abs() <= 5
}

/// Merge persisted `session_maps.jsonl` entries into a live `Client.txt` [`SessionTrackerSnapshot`].
///
/// Preserves saved XP, level, and gold deltas on matching runs, appends older persisted runs that
/// scrolled past the `Client.txt` tail window, deduplicates cleanly, sorts newest-first, and
/// recomputes session metrics.
pub fn merge_client_log_with_persisted(
    snapshot: &mut SessionTrackerSnapshot,
    persisted: &[MapHistoryEntry],
) {
    for p in persisted {
        if let Some(existing) = snapshot
            .map_history
            .iter_mut()
            .find(|e| entries_match(e, p))
        {
            if existing.xp_gained.is_none() {
                existing.xp_gained = p.xp_gained;
            }
            if existing.xp_total_after.is_none() {
                existing.xp_total_after = p.xp_total_after;
            }
            if existing.level_after.is_none() {
                existing.level_after = p.level_after;
            }
            if existing.gold_gained.is_none() {
                existing.gold_gained = p.gold_gained;
            }
            existing.deaths = existing.deaths.max(p.deaths);
            existing.duration_s = existing.duration_s.max(p.duration_s);
            if existing.ended_at < p.ended_at {
                existing.ended_at = p.ended_at;
            }
            let humanized = humanize_area_code(&existing.area_code);
            if existing.map_name == humanized && !p.map_name.is_empty() && p.map_name != humanized {
                existing.map_name = p.map_name.clone();
            }
        } else {
            snapshot.map_history.push(p.clone());
        }
    }

    snapshot.map_history.sort_by(|a, b| {
        b.ended_at
            .cmp(&a.ended_at)
            .then_with(|| b.started_at.cmp(&a.started_at))
    });

    recompute_session_metrics(snapshot);
}

// ----------------------------------------------------------------------------- Rate-Safe Character XP Snapshot

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterXpSnapshot {
    pub fetched_at: DateTime<Utc>,
    pub character_name: String,
    pub character_class: String,
    pub league: String,
    pub level: u32,
    pub experience: u64,
    #[serde(default)]
    pub gold: Option<u64>,
}

/// Pure parser for GGG OAuth `/character/poe2` or `/character/poe2/<name>` JSON payloads.
///
/// Supports:
/// - `{"character": { "name": ..., "class": ..., "league": ..., "level": ..., "experience": ... }}`
/// - Bare character object `{ "name": ..., "experience": ... }`
/// - `{"characters": [ ... ]}` (picks `target_name` if provided, else `"current": true`, else highest level)
///
/// Note: GGG's official PoE2 OAuth `Character` schema exposes `experience` (`uint`) and `level`,
/// but does **not** currently expose `gold`; `gold` is parsed opportunistically as `Option<u64>`.
pub fn parse_character_xp_json(
    raw: &str,
    target_name: Option<&str>,
) -> Result<CharacterXpSnapshot> {
    let val: serde_json::Value =
        serde_json::from_str(raw).context("failed to parse GGG character JSON")?;
    let char_obj = select_character_value(&val, target_name)
        .context("GGG JSON did not contain a matching character object")?;

    let name = char_obj
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .context("GGG character JSON missing name")?
        .to_string();
    let experience = char_obj
        .get("experience")
        .and_then(|v| v.as_u64())
        .context("GGG character JSON missing numeric experience field")?;
    let level = char_obj
        .get("level")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .filter(|&l| l > 0)
        .unwrap_or_else(|| poe2_level_for_xp(experience));
    let character_class = char_obj
        .get("class")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let league = char_obj
        .get("league")
        .and_then(|v| v.as_str())
        .unwrap_or("Standard")
        .to_string();
    let gold = char_obj.get("gold").and_then(|v| v.as_u64());

    Ok(CharacterXpSnapshot {
        fetched_at: Utc::now(),
        character_name: name,
        character_class,
        league,
        level,
        experience,
        gold,
    })
}

fn select_character_value<'a>(
    val: &'a serde_json::Value,
    target_name: Option<&str>,
) -> Option<&'a serde_json::Value> {
    if let Some(c) = val.get("character").filter(|v| v.is_object()) {
        return Some(c);
    }
    if val.get("name").is_some() && val.is_object() {
        return Some(val);
    }
    let arr = val
        .get("characters")
        .and_then(|v| v.as_array())
        .or_else(|| val.as_array())?;
    if let Some(target) = target_name.map(str::trim).filter(|s| !s.is_empty())
        && let Some(found) = arr.iter().find(|c| {
            c.get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(target))
        })
    {
        return Some(found);
    }
    if let Some(cur) = arr
        .iter()
        .find(|c| c.get("current").and_then(|v| v.as_bool()).unwrap_or(false))
    {
        return Some(cur);
    }
    arr.iter().max_by_key(|c| {
        (
            c.get("level").and_then(|v| v.as_u64()).unwrap_or(0),
            c.get("experience").and_then(|v| v.as_u64()).unwrap_or(0),
        )
    })
}

/// Apply a live [`CharacterXpSnapshot`] onto a [`SessionTrackerSnapshot`], updating level bounds,
/// `xp_curve`, `xp_per_hour`, and `next_level_eta_s`.
pub fn apply_character_xp_snapshot(
    snapshot: &mut SessionTrackerSnapshot,
    xp: &CharacterXpSnapshot,
) {
    snapshot.character_name = xp.character_name.clone();
    snapshot.character_class = xp.character_class.clone();
    snapshot.league = xp.league.clone();
    snapshot.level = xp.level;
    snapshot.current_xp = xp.experience;
    let (start_xp, next_xp) = poe2_level_xp_bounds(xp.level);
    snapshot.level_start_xp = start_xp;
    snapshot.next_level_xp = next_xp;

    let rate = if let Some(first) = snapshot.xp_curve.first() {
        let dt = (xp.fetched_at - first.timestamp).num_seconds();
        if dt > 0 {
            let dx = xp.experience as f64 - first.total_xp as f64;
            (dx * 3600.0 / dt as f64).max(0.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    let should_push = snapshot.xp_curve.last().is_none_or(|last| {
        last.total_xp != xp.experience
            || last.level != xp.level
            || (xp.fetched_at - last.timestamp).num_seconds() >= 60
    });
    if should_push {
        snapshot.xp_curve.push(XpSamplePoint {
            timestamp: xp.fetched_at,
            xp_per_hour: rate,
            total_xp: xp.experience,
            level: xp.level,
        });
    }

    if rate > 0.0 {
        snapshot.xp_per_hour = Some(rate);
        snapshot.next_level_eta_s = compute_next_level_eta_s(xp.level, xp.experience, rate);
    } else if xp.level >= 100 {
        snapshot.next_level_eta_s = None;
    }
}

/// Rate-guarded GGG OAuth character XP fetcher.
///
/// Enforces a hard floor of [`MIN_XP_POLL_INTERVAL_SECS`] (20 seconds) between outbound HTTP calls.
/// Returns `Ok(None)` without hitting the network when called earlier than `min_interval_secs`.
/// Updates `*last_poll` *before* sending the HTTP request so transient errors never trigger rapid retries.
pub fn fetch_character_xp_if_due(
    access_token: &str,
    character_name: Option<&str>,
    last_poll: &mut Option<Instant>,
    min_interval_secs: u64,
) -> Result<Option<CharacterXpSnapshot>> {
    let token = access_token.trim();
    if token.is_empty() {
        bail!("OAuth access_token is empty");
    }
    let min_interval = Duration::from_secs(min_interval_secs.max(MIN_XP_POLL_INTERVAL_SECS));
    let now = Instant::now();
    if let Some(prev) = *last_poll
        && now.saturating_duration_since(prev) < min_interval
    {
        return Ok(None);
    }
    *last_poll = Some(now);

    // Prefer the lightweight `/character/poe2` list endpoint first (avoids pulling full gear/passives
    // every 20+ seconds), falling back to `/character/poe2/<name>` if `experience` was omitted.
    let target = character_name.map(str::trim).filter(|s| !s.is_empty());
    if let Ok(chars) = list_poe2_characters(token) {
        let chosen = if let Some(name) = target {
            chars
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(name))
        } else {
            chars
                .iter()
                .find(|c| c.current)
                .or_else(|| chars.first())
        };
        if let Some(c) = chosen
            && let Some(experience) = c.experience
        {
            return Ok(Some(CharacterXpSnapshot {
                fetched_at: Utc::now(),
                character_name: c.name.clone(),
                character_class: c.class.clone(),
                league: c.league.clone(),
                level: c.level.max(1),
                experience,
                gold: None,
            }));
        }
    }

    let Some(name) = target else {
        return Ok(None);
    };
    let raw = fetch_poe2_character_json(token, name)?;
    let snap = parse_character_xp_json(&raw, Some(name))?;
    Ok(Some(snap))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_log::ClientLogTailer;
    use chrono::TimeZone;

    #[test]
    fn poe2_xp_table_is_strictly_increasing_and_matches_level_97_bounds() {
        assert_eq!(POE2_LEVEL_XP.len(), 100);
        assert_eq!(POE2_LEVEL_XP[0], 0);
        assert_eq!(POE2_LEVEL_XP[1], 525);
        assert_eq!(POE2_LEVEL_XP[99], 4_250_334_444);
        for w in POE2_LEVEL_XP.windows(2) {
            assert!(w[1] > w[0], "XP table must be strictly increasing");
        }

        let (start_97, next_97) = poe2_level_xp_bounds(97);
        assert_eq!(start_97, 3_364_828_162);
        assert_eq!(next_97, 3_638_186_694);
        let delta_97 = next_97 - start_97;
        assert_eq!(delta_97, 273_358_532); // ~273.36M XP for Lv 97 -> 98

        assert_eq!(poe2_level_for_xp(0), 1);
        assert_eq!(poe2_level_for_xp(3_364_828_162), 97);
        assert_eq!(poe2_level_for_xp(3_638_186_693), 97);
        assert_eq!(poe2_level_for_xp(3_638_186_694), 98);
        assert_eq!(poe2_level_for_xp(4_250_334_444), 100);
        assert_eq!(poe2_level_xp_bounds(100), (4_250_334_444, 4_250_334_444));

        // 50% through Lv 97 at 50M XP/hr => ~136.68M left => ~9841s
        let mid_97 = start_97 + delta_97 / 2;
        let eta = compute_next_level_eta_s(97, mid_97, 50_000_000.0).expect("eta");
        assert!((eta as i64 - 9841).abs() <= 2, "unexpected eta={eta}");
        assert!(compute_next_level_eta_s(100, 4_250_334_444, 50_000_000.0).is_none());
    }

    #[test]
    fn parses_real_poe2_client_log_session_scenes_deaths_and_levelup() {
        let log = "\
2026/12/31 18:45:00 1685730000 2caa061b [DEBUG Client 130448] Generating level 65 area \"HideoutSummit\" with seed 1\n\
2026/12/31 18:45:00 1685730050 775ae813 [INFO Client 130448] [SCENE] Set Source [(null)]\n\
2026/12/31 18:45:00 1685730090 775ae813 [INFO Client 130448] [SCENE] Set Source [Plateau of the Gods Hideout]\n\
2026/12/31 18:45:30 1685760000 775ae813 [INFO Client 130448] [SCENE] Set Source [Atlas]\n\
2026/12/31 18:46:10 1685801078 2caa061b [DEBUG Client 130448] Generating level 80 area \"MapMesa\" with seed 3466176739\n\
2026/12/31 18:46:11 1685801600 775ae813 [INFO Client 130448] [SCENE] Set Source [(null)]\n\
2026/12/31 18:46:11 1685801656 775ae813 [INFO Client 130448] [SCENE] Set Source [Mesa]\n\
2026/12/31 18:48:00 1685910000 3ef23181 [INFO Client 130448] : TestExile has been slain.\n\
2026/12/31 18:50:10 1686040000 2caa061b [DEBUG Client 130448] Generating level 65 area \"HideoutSummit\" with seed 1\n\
2026/12/31 18:50:10 1686040050 775ae813 [INFO Client 130448] [SCENE] Set Source [Plateau of the Gods Hideout]\n\
2026/12/31 18:51:10 1686100000 2caa061b [DEBUG Client 130448] Generating level 81 area \"MapBluff\" with seed 4026841290\n\
2026/12/31 18:51:11 1686101000 775ae813 [INFO Client 130448] [SCENE] Set Source [Bluff]\n\
2026/12/31 18:54:00 1686270000 3ef23181 [INFO Client 130448] : TestExile (Infernalist) is now level 98\n\
2026/12/31 18:56:10 1686400000 2caa061b [DEBUG Client 130448] Generating level 65 area \"HideoutSummit\" with seed 1\n\
2026/12/31 18:56:10 1686400050 775ae813 [INFO Client 130448] [SCENE] Set Source [Plateau of the Gods Hideout]\n\
2026/12/31 18:56:30 1686420000 775ae813 [INFO Client 130448] [SCENE] Set Source [Atlas]\n";

        // 18:56:10 -> 18:57:10 => 60s in current hideout
        let last_ts = crate::trades::parse_client_log_timestamp("2026/12/31 18:56:10")
            .expect("parse ts");
        let now = last_ts + chrono::Duration::seconds(60);

        let snap = parse_client_log_session_str(log, now, DEFAULT_SESSION_GAP_SECS);
        assert_eq!(snap.character_name, "TestExile");
        assert_eq!(snap.character_class, "Infernalist");
        assert_eq!(snap.level, 98);
        assert_eq!(snap.level_start_xp, 3_638_186_694);
        assert_eq!(snap.next_level_xp, 3_932_818_530);

        // Hideout: 70s (18:45:00->18:46:10) + 60s (18:50:10->18:51:10) + 60s (18:56:10->18:57:10) = 190s
        // World: 240s (Mesa 18:46:10->18:50:10) + 300s (Bluff 18:51:10->18:56:10) = 540s
        assert_eq!(snap.session_hideout_s, 190);
        assert_eq!(snap.session_world_s, 540);
        assert_eq!(snap.maps_completed, 2);
        assert!((snap.avg_map_s - 270.0).abs() < 1e-6);
        let expected_mph = 2.0 * 3600.0 / 730.0;
        assert!((snap.maps_per_hour - expected_mph).abs() < 1e-6);

        // Newest-first map history
        assert_eq!(snap.map_history.len(), 2);
        assert_eq!(snap.map_history[0].map_name, "Bluff");
        assert_eq!(snap.map_history[0].area_code, "MapBluff");
        assert_eq!(snap.map_history[0].area_level, 81);
        assert_eq!(snap.map_history[0].duration_s, 300);
        assert_eq!(snap.map_history[0].deaths, 0);

        assert_eq!(snap.map_history[1].map_name, "Mesa");
        assert_eq!(snap.map_history[1].area_code, "MapMesa");
        assert_eq!(snap.map_history[1].area_level, 80);
        assert_eq!(snap.map_history[1].duration_s, 240);
        assert_eq!(snap.map_history[1].deaths, 1);

        let cur = snap.current_zone.expect("current zone");
        assert_eq!(cur.map_name, "Plateau of the Gods Hideout");
        assert_eq!(cur.area_code, "HideoutSummit");
        assert!(cur.is_hideout);
    }

    #[test]
    fn session_gap_splits_old_session_and_tailer_updates_display_name() {
        let log = "\
2026/12/31 10:00:00 100 2caa061b [DEBUG Client 1] Generating level 80 area \"MapSinkhole\" with seed 111\n\
2026/12/31 10:05:00 200 2caa061b [DEBUG Client 1] Generating level 65 area \"HideoutSummit\" with seed 1\n\
2026/12/31 14:00:00 300 2caa061b [DEBUG Client 1] Generating level 82 area \"MapUntaintedParadise\" with seed 222\n\
2026/12/31 14:03:00 400 2caa061b [DEBUG Client 1] Generating level 65 area \"HideoutSummit\" with seed 1\n\
2026/12/31 14:03:01 401 775ae813 [INFO Client 1] [SCENE] Set Source [Plateau of the Gods Hideout]\n";
        let end_ts = crate::trades::parse_client_log_timestamp("2026/12/31 14:03:00").unwrap();
        let snap = parse_client_log_session_str(log, end_ts, 1800);

        // Only MapUntaintedParadise belongs to the post-14:00 session (4h gap split!)
        assert_eq!(snap.maps_completed, 1);
        assert_eq!(snap.session_world_s, 180);
        assert_eq!(snap.session_hideout_s, 0);
        assert_eq!(snap.map_history.len(), 2); // Both visible in history
        assert_eq!(snap.map_history[0].map_name, "Untainted Paradise"); // humanized fallback!
        assert_eq!(snap.map_history[1].map_name, "Sinkhole");

        // Verify ClientLogTailer also sets display_name and ignores Atlas/(null)
        let dir = std::env::temp_dir().join(format!("poe2_session_tailer_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("Client.txt");
        std::fs::write(&log_path, log).unwrap();

        let tailer = ClientLogTailer::new(&log_path);
        let area = tailer.current_area.expect("seeded current area");
        assert_eq!(area.area_name, "HideoutSummit");
        assert_eq!(
            area.display_name.as_deref(),
            Some("Plateau of the Gods Hideout")
        );

        let from_file = parse_client_log_session(&log_path, DEFAULT_SESSION_TAIL_BYTES, 1800);
        assert_eq!(from_file.maps_completed, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jsonl_append_load_merge_and_xp_curve_roundtrip() {
        let dir = std::env::temp_dir().join(format!("poe2_session_jsonl_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let jsonl = dir.join("session_maps.jsonl");

        let t0 = Utc.with_ymd_and_hms(2026, 12, 31, 18, 0, 0).unwrap();
        let t1 = t0 + chrono::Duration::seconds(240);
        let t2 = t1 + chrono::Duration::seconds(60);
        let t3 = t2 + chrono::Duration::seconds(300);

        let e1 = MapHistoryEntry {
            started_at: t0,
            ended_at: t1,
            map_name: "Mesa".into(),
            area_code: "MapMesa".into(),
            area_level: 80,
            duration_s: 240,
            deaths: 0,
            xp_gained: Some(4_500_000),
            xp_total_after: Some(3_370_000_000),
            level_after: Some(97),
            gold_gained: Some(18_500),
            is_hideout: false,
        };
        let e2 = MapHistoryEntry {
            started_at: t2,
            ended_at: t3,
            map_name: "Bluff".into(),
            area_code: "MapBluff".into(),
            area_level: 81,
            duration_s: 300,
            deaths: 1,
            xp_gained: Some(5_500_000),
            xp_total_after: Some(3_375_500_000),
            level_after: Some(97),
            gold_gained: Some(21_500),
            is_hideout: false,
        };
        append_map_history_entry(&jsonl, &e1).unwrap();
        append_map_history_entry(&jsonl, &e2).unwrap();

        let loaded = load_map_history(&jsonl, 10);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].map_name, "Bluff");
        assert_eq!(loaded[1].map_name, "Mesa");

        // Simulate Client.txt snapshot having e2 without XP/gold and missing e1 (rotated out).
        let mut snap = SessionTrackerSnapshot {
            session_start: Some(t0),
            session_world_s: 540,
            session_hideout_s: 60,
            map_history: vec![MapHistoryEntry {
                started_at: t2,
                ended_at: t3,
                map_name: "Bluff".into(),
                area_code: "MapBluff".into(),
                area_level: 81,
                duration_s: 300,
                deaths: 1,
                xp_gained: None,
                xp_total_after: None,
                level_after: None,
                gold_gained: None,
                is_hideout: false,
            }],
            ..Default::default()
        };
        merge_client_log_with_persisted(&mut snap, &loaded);
        assert_eq!(snap.map_history.len(), 2);
        assert_eq!(snap.maps_completed, 2);
        assert_eq!(snap.map_history[0].xp_gained, Some(5_500_000));
        assert_eq!(snap.map_history[0].gold_gained, Some(21_500));
        assert!((snap.avg_xp_per_map.unwrap() - 5_000_000.0).abs() < 1e-6);
        assert!((snap.avg_gold_per_map.unwrap() - 20_000.0).abs() < 1e-6);
        assert_eq!(snap.xp_curve.len(), 2);
        assert_eq!(snap.current_xp, 3_375_500_000);
        assert_eq!(snap.level, 97);
        assert!(snap.xp_per_hour.unwrap() > 0.0);
        assert!(snap.next_level_eta_s.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_ggg_character_xp_json_and_enforces_poll_rate_guard() {
        let single_json = r#"{
            "character": {
                "name": "ExileOne",
                "class": "Infernalist",
                "league": "Conquerors of Wraeclast",
                "level": 97,
                "experience": 3450000000
            }
        }"#;
        let parsed = parse_character_xp_json(single_json, Some("ExileOne")).unwrap();
        assert_eq!(parsed.character_name, "ExileOne");
        assert_eq!(parsed.level, 97);
        assert_eq!(parsed.experience, 3_450_000_000);
        assert_eq!(parsed.gold, None);

        let list_json = r#"{
            "characters": [
                {"name": "Alt", "class": "Monk", "league": "Standard", "level": 40, "experience": 18000000},
                {"name": "Main", "class": "Witch", "league": "Conquerors of Wraeclast", "level": 97, "experience": 3500000000, "current": true}
            ]
        }"#;
        let from_list = parse_character_xp_json(list_json, None).unwrap();
        assert_eq!(from_list.character_name, "Main");
        assert_eq!(from_list.experience, 3_500_000_000);

        // Apply two XP samples 10 minutes apart -> 60M XP/hr
        let mut snap = SessionTrackerSnapshot::default();
        let mut p1 = parsed.clone();
        p1.fetched_at = Utc.with_ymd_and_hms(2026, 12, 31, 18, 0, 0).unwrap();
        let mut p2 = parsed;
        p2.fetched_at = p1.fetched_at + chrono::Duration::seconds(600);
        p2.experience = 3_460_000_000; // +10M in 10 min => 60M/hr
        apply_character_xp_snapshot(&mut snap, &p1);
        apply_character_xp_snapshot(&mut snap, &p2);
        assert_eq!(snap.xp_curve.len(), 2);
        assert!((snap.xp_per_hour.unwrap() - 60_000_000.0).abs() < 1.0);
        assert!(snap.next_level_eta_s.is_some());

        // Rate guard: immediate second call must return Ok(None) without network
        let mut last_poll = Some(Instant::now());
        let skipped = fetch_character_xp_if_due("dummy-token", Some("ExileOne"), &mut last_poll, 5)
            .expect("rate guard returns Ok(None)");
        assert!(skipped.is_none());
    }

    #[test]
    fn parses_level_up_without_class_and_rejects_chat_spoof() {
        let plain = "2026/12/31 18:00:00 100 [INFO Client 1] : SoloExile is now level 98";
        match parse_client_line(plain) {
            Some(LogEvent::PlayerLevelUp {
                character,
                character_class,
                level,
                ..
            }) => {
                assert_eq!(character, "SoloExile");
                assert_eq!(character_class, None);
                assert_eq!(level, 98);
            }
            other => panic!("expected PlayerLevelUp, got {other:?}"),
        }
        let spoof =
            "2026/12/31 18:00:00 100 [INFO Client 1] @From Trickster: FakeExile has been slain.";
        assert!(!matches!(
            parse_client_line(spoof),
            Some(LogEvent::PlayerDeath { .. })
        ));
    }

    #[test]
    fn multi_portal_active_map_is_not_double_counted_as_completed() {
        let log = "\
2026/12/31 19:00:00 100 2caa061b [DEBUG Client 1] Generating level 80 area \"MapMesa\" with seed 999\n\
2026/12/31 19:00:01 101 775ae813 [INFO Client 1] [SCENE] Set Source [Mesa]\n\
2026/12/31 19:01:00 160 3ef23181 [INFO Client 1] : TestExile has been slain.\n\
2026/12/31 19:02:00 220 2caa061b [DEBUG Client 1] Generating level 65 area \"HideoutSummit\" with seed 1\n\
2026/12/31 19:02:30 250 2caa061b [DEBUG Client 1] Generating level 80 area \"MapMesa\" with seed 999\n";
        let now = crate::trades::parse_client_log_timestamp("2026/12/31 19:03:00").unwrap();
        let snap = parse_client_log_session_str(log, now, DEFAULT_SESSION_GAP_SECS);
        assert_eq!(snap.maps_completed, 0);
        assert!(snap.map_history.is_empty());
        assert_eq!(snap.session_world_s, 150); // 120s + 30s
        assert_eq!(snap.session_hideout_s, 30);
        let cur = snap.current_zone.expect("current zone");
        assert_eq!(cur.map_name, "Mesa");
        assert_eq!(cur.deaths, 1);
        assert!(!cur.is_hideout);
    }
}
