//! Core vision, market, stash, inventory, rare pricing, and run-ledger logic for PoE2 Crafting Bench (pure Rust).
#![forbid(unsafe_code)]
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

pub mod client_log;
pub mod craft_stash;
pub mod engine;
pub mod expedition;
pub mod favours;
pub mod icons;
pub mod item_filter;
pub mod loot_filter;
pub mod market;
pub mod market_browser;
pub mod models;
pub mod oauth;
pub mod occluder;
pub mod pob2_bridge;
pub mod rare;
pub mod reprice;
pub mod rumours;
pub mod runes;
pub mod session_tracker;
pub mod stack_digits;
pub mod stash;
pub mod state;
pub mod trades;
pub mod waystones;
