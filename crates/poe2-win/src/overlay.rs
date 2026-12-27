//! The overlay drawn over the game: price labels, craft and upgrade cards, unveil and expedition
//! prices, and item filter badges.
//!
//! `scene` and the card modules decide what goes where and only produce a list of drawing steps
//! (`canvas`), so they need no window and are covered by tests. `painter` carries the steps out
//! with Direct2D, and `win` owns the window.

mod canvas;
mod craft_card;
mod craft_geometry;
mod craft_text;
mod expedition_card;
mod fonts;
#[cfg(windows)]
mod painter;
mod scene;
mod unveil_card;
mod upgrade_card;
#[cfg(windows)]
pub mod win;

pub use craft_text::{format_hud_market_badge, is_hud_market_live_fresh};
pub use unveil_card::compute_unveil_card_rect;

#[cfg(test)]
mod tests;
