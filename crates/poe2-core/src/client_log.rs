//! PoE2 `Client.txt` tailer for map/hideout/AFK tracking and Expedition/Logbook boundaries.

use crate::trades::{
    ParsedTradeWhisper, is_trade_accepted_line, parse_client_log_timestamp,
    parse_trade_whisper_line,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AreaEvent {
    pub timestamp: DateTime<Utc>,
    pub area_level: u32,
    pub area_name: String,
    pub seed: u64,
    pub is_haven: bool,
    pub is_logbook: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LogEvent {
    Area(AreaEvent),
    GameVersion(String),
    AfkChanged(bool),
    TradeWhisper(ParsedTradeWhisper),
    TradeAccepted {
        timestamp: DateTime<Utc>,
        raw_line: String,
    },
}

pub struct ClientLogTailer {
    path: PathBuf,
    offset: u64,
    skip_leading_partial: bool,
    pub current_area: Option<AreaEvent>,
    pub game_version: Option<String>,
    pub is_afk: bool,
}

impl ClientLogTailer {
    const INITIAL_TAIL_BYTES: u64 = 2 * 1024 * 1024;

    pub fn new(path: impl AsRef<Path>) -> Self {
        let p = path.as_ref().to_path_buf();
        let file_len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        let initial_offset = file_len.saturating_sub(Self::INITIAL_TAIL_BYTES);
        let mut tailer = Self {
            path: p,
            offset: initial_offset,
            skip_leading_partial: initial_offset > 0,
            current_area: None,
            game_version: None,
            is_afk: false,
        };
        // Bootstrap current_area / game_version silently to EOF without emitting historical
        // transitions into MapRunTracker (so old Client.txt entries never create fake runs).
        let _ = tailer.poll();
        tailer
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn poll(&mut self) -> Vec<LogEvent> {
        let Ok(mut file) = File::open(&self.path) else {
            return Vec::new();
        };
        let Ok(meta) = file.metadata() else {
            return Vec::new();
        };
        if meta.len() < self.offset {
            // Log rotated/truncated
            self.offset = 0;
            self.skip_leading_partial = false;
        }
        if meta.len() == self.offset {
            return Vec::new();
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return Vec::new();
        }
        let mut raw = Vec::new();
        if file.read_to_end(&mut raw).is_err() {
            return Vec::new();
        }
        let Some(last_nl) = raw.iter().rposition(|&b| b == b'\n') else {
            // No complete newline-terminated line yet; keep offset unchanged until flushed.
            return Vec::new();
        };
        let complete = &raw[..=last_nl];
        self.offset += complete.len() as u64;

        let slice = if self.skip_leading_partial {
            self.skip_leading_partial = false;
            if let Some(first_nl) = complete.iter().position(|&b| b == b'\n') {
                &complete[first_nl + 1..]
            } else {
                &[]
            }
        } else {
            complete
        };

        let text = String::from_utf8_lossy(slice);
        let mut events = Vec::new();
        for line in text.lines() {
            if let Some(ev) = parse_client_line(line) {
                match &ev {
                    LogEvent::Area(a) => self.current_area = Some(a.clone()),
                    LogEvent::GameVersion(v) => self.game_version = Some(v.clone()),
                    LogEvent::AfkChanged(afk) => self.is_afk = *afk,
                    LogEvent::TradeWhisper(_) | LogEvent::TradeAccepted { .. } => {}
                }
                events.push(ev);
            }
        }
        events
    }
}

pub fn parse_client_line(line: &str) -> Option<LogEvent> {
    if let Some(idx) = line.find("poe2_production/tags/") {
        let rest = &line[idx + "poe2_production/tags/".len()..];
        let tag = rest.split_whitespace().next().unwrap_or("");
        if !tag.is_empty() {
            return Some(LogEvent::GameVersion(tag.to_string()));
        }
    }
    if line.contains("AFK mode is now ON") {
        return Some(LogEvent::AfkChanged(true));
    }
    if line.contains("AFK mode is now OFF") {
        return Some(LogEvent::AfkChanged(false));
    }
    if let Some(whisper) = parse_trade_whisper_line(line) {
        return Some(LogEvent::TradeWhisper(whisper));
    }
    if is_trade_accepted_line(line) {
        let timestamp = parse_client_log_timestamp(line).unwrap_or_else(Utc::now);
        return Some(LogEvent::TradeAccepted {
            timestamp,
            raw_line: line.trim().to_string(),
        });
    }
    // `Generating level 82 area "MapMire" with seed 123456789`
    let g_idx = line.find("Generating level ")?;
    let rest = &line[g_idx + "Generating level ".len()..];
    let space = rest.find(' ')?;
    let level: u32 = rest[..space].parse().ok()?;
    let after_area = rest[space..].strip_prefix(" area \"")?;
    let end_quote = after_area.find('"')?;
    let area_name = &after_area[..end_quote];
    let after_seed = after_area[end_quote + 1..].strip_prefix(" with seed ")?;
    let seed_str = after_seed.split_whitespace().next()?;
    let seed: u64 = seed_str.parse().ok()?;

    let is_haven = is_haven_area(area_name);
    let is_logbook = area_name.starts_with("ExpeditionLogBook_")
        || area_name.starts_with("ExpeditionSubArea_");

    Some(LogEvent::Area(AreaEvent {
        timestamp: Utc::now(),
        area_level: level,
        area_name: area_name.to_string(),
        seed,
        is_haven,
        is_logbook,
    }))
}

/// Classify whether a PoE2 `WorldAreas.Id` is a safe town/hideout/stash hub rather than a combat
/// map or encounter arena. Verified against PoE2 1.0 `WorldAreas.datc64`.
pub fn is_haven_area(area_name: &str) -> bool {
    // Combat maps & arenas whose internal IDs contain "Hideout", "Town", "Caravan", or "Ziggurat"
    if area_name.starts_with("MapHideout")
        || area_name.starts_with("Conquerors_")
        || area_name.starts_with("Delirium_")
    {
        return false;
    }
    let low = area_name.to_ascii_lowercase();
    area_name.contains("Hideout")
        || low.ends_with("_town")
        || low.contains("_town_")
        || area_name == "Abyss_Hub"
        || area_name == "Kingsmarch"
        || area_name == "CurrentTown"
        || area_name.contains("Encampment")
        || area_name.contains("Caravan")
        || area_name.contains("Refuge")
        || area_name.contains("Ziggurat")
        || area_name.starts_with("G1_town")
        || area_name.starts_with("G2_town")
        || area_name.starts_with("G3_town")
        || area_name.starts_with("G4_town")
        || area_name.starts_with("G5_town")
        || area_name.starts_with("G6_town")
}
