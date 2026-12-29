//! Native GPUI (`gpui 0.2.2`) Craft Sim tab for `PoE2 Crafting Bench`.
//!
//! Powered by `poe2_craft_sim` (exact single-step & 2-draw Greater Exaltation odds,
//! 63/80/90% confidence intervals, `ilvl` sweetspot dilution-trap analyzer, and
//! deterministic seeded Monte Carlo profit-craft funnel).
//!
//! Lazy-loads `poe2db_1_0.json` via an mtime cache ONLY when this tab is viewed
//! (zero startup cost, zero idle disk I/O).

#![cfg(windows)]

use crate::craft_lab_worker::solver_prices_from_book_with_fallback;
use crate::gpui_app::{
    AMBER, BLUE, BORDER, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, LedgerApp, MUTED, RECESS_BG,
    RED, TEXT, TEXT_SOFT, card_heading, kpi_rich_card, mini_btn, poe_btn, poe_card, poe_seg,
    seg_btn, status_pill, tier_filter_pill,
};
use crate::gpui_craft_lab::{fmt_craft_delta, fmt_craft_value};
use chrono::{DateTime, Utc};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, rgb, rgba};
use poe2_core::market::NinjaClient;
use poe2_craft_sim::{
    AffixSide, CraftMechanic, CurrencyGrade, DEFAULT_BATCH_SIZE, DEFAULT_SEED,
    DEFAULT_SWEETSPOT_MAX_ILVL, DEFAULT_TRIALS, FunnelRecipe, FunnelReport, FunnelStep,
    OddsReport, OddsRequest, Poe2Db, SolverPrices, SweetspotReport, SweetspotRequest,
    analyze_sweetspot, compute_odds_with_prices, simulate_funnel,
};
use poe2_merchant::paths::{league_dir_under, resolve_league_dir};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const MTIME_POLL_COOLDOWN: Duration = Duration::from_secs(2);

const CURATED_SLOTS: &[&str] = &[
    // Boots (6)
    "Boots (INT)",
    "Boots (DEX/INT)",
    "Boots (STR/INT)",
    "Boots (DEX)",
    "Boots (STR)",
    "Boots (STR/DEX)",
    // Helmets (6)
    "Helmet (INT)",
    "Helmet (DEX/INT)",
    "Helmet (STR/INT)",
    "Helmet (DEX)",
    "Helmet (STR)",
    "Helmet (STR/DEX)",
    // Gloves (6)
    "Gloves (INT)",
    "Gloves (DEX/INT)",
    "Gloves (STR/INT)",
    "Gloves (DEX)",
    "Gloves (STR)",
    "Gloves (STR/DEX)",
    // Body Armour (7)
    "Body Armour (INT)",
    "Body Armour (DEX/INT)",
    "Body Armour (STR/INT)",
    "Body Armour (DEX)",
    "Body Armour (STR)",
    "Body Armour (STR/DEX)",
    "Body Armour (STR/DEX/INT)",
    // Off-hands (6)
    "Focus",
    "Quiver",
    "Buckler",
    "Tower Shield",
    "Crest Shield",
    "Targe",
    // Jewellery (3)
    "Ring",
    "Amulet",
    "Belt",
    // Weapons (17)
    "Wand",
    "Sceptre",
    "Staff",
    "Bow",
    "Crossbow",
    "Quarterstaff",
    "Spear",
    "One-Hand Sword",
    "Two-Hand Sword",
    "One-Hand Mace",
    "Two-Hand Mace",
    "One-Hand Axe",
    "Two-Hand Axe",
    "Dagger",
    "Claw",
    "Flail",
    "Talisman",
    // Jewels (3)
    "Sapphire Jewel",
    "Ruby Jewel",
    "Emerald Jewel",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SimMechanicMode {
    #[default]
    Exalt,
    Desecrate,
    Forgemark,
    Essence,
}

#[derive(Debug, Clone)]
struct FamilyOption {
    family: String,
    sample_text: String,
    total_weight: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct SimEvalKey {
    db_gen: u64,
    slot: String,
    side: AffixSide,
    target_family: String,
    max_tier: Option<u8>,
    ilvl: u8,
    grade: CurrencyGrade,
    mechanic: SimMechanicMode,
    two_draw: bool,
    abyssal_echoes: bool,
    blocked: Vec<String>,
    base_cost_bits: u64,
    hit_resale_bits: u64,
    salvage_resale_bits: u64,
    batch_size: usize,
    prices_gen: u64,
    cpd_bits: u64,
    epd_bits: u64,
}

#[derive(Debug)]
struct CachedSimOutputs {
    key: SimEvalKey,
    odds: OddsReport,
    sweetspot: SweetspotReport,
    funnel: FunnelReport,
}

type PricesCacheKey = (String, Option<DateTime<Utc>>, usize, u64, u64);

#[derive(Debug)]
pub struct CraftSimUiState {
    pub slot_key: String,
    pub side: AffixSide,
    pub target_family: String,
    pub max_tier: Option<u8>,
    pub ilvl: u8,
    pub grade: CurrencyGrade,
    pub mechanic: SimMechanicMode,
    pub two_draw: bool,
    pub abyssal_echoes: bool,
    pub blocked_groups: Vec<String>,
    pub base_cost_div: f64,
    pub hit_resale_div: f64,
    pub salvage_resale_div: f64,
    pub batch_size: usize,

    cached_league: String,
    last_stat_check: Option<Instant>,
    db_cache_key: Option<(PathBuf, Option<SystemTime>)>,
    db_gen: u64,
    db_path_label: String,
    db: Option<Poe2Db>,
    cached_families_key: Option<(u64, String, AffixSide)>,
    cached_families: Vec<FamilyOption>,
    prices_cache_key: Option<PricesCacheKey>,
    prices_gen: u64,
    cached_prices: SolverPrices,
    cached_outputs: Option<CachedSimOutputs>,
}

impl Default for CraftSimUiState {
    fn default() -> Self {
        Self {
            slot_key: "Boots (INT)".to_string(),
            side: AffixSide::Prefix,
            target_family: "MovementVelocity".to_string(),
            max_tier: Some(1),
            ilvl: 82,
            grade: CurrencyGrade::Greater,
            mechanic: SimMechanicMode::Exalt,
            two_draw: false,
            abyssal_echoes: false,
            blocked_groups: Vec::new(),
            base_cost_div: 1.0,
            hit_resale_div: 15.0,
            salvage_resale_div: 0.5,
            batch_size: DEFAULT_BATCH_SIZE,
            cached_league: String::new(),
            last_stat_check: None,
            db_cache_key: None,
            db_gen: 0,
            db_path_label: String::new(),
            db: None,
            cached_families_key: None,
            cached_families: Vec::new(),
            prices_cache_key: None,
            prices_gen: 0,
            cached_prices: SolverPrices::default(),
            cached_outputs: None,
        }
    }
}

impl CraftSimUiState {
    fn resolve_poe2db_path(state_dir: &Path, data_dir: Option<&Path>, league: &str) -> PathBuf {
        let mut candidates = vec![
            league_dir_under(state_dir, league).join("poe2db_1_0.json"),
            state_dir.join("poe2db_1_0.json"),
        ];
        if let Some(dd) = data_dir {
            candidates.push(dd.join("poe2db_1_0.json"));
        }
        candidates.push(resolve_league_dir(league).join("poe2db_1_0.json"));
        for p in &candidates {
            if p.is_file() {
                return p.clone();
            }
        }
        candidates[0].clone()
    }

    /// Lazy mtime-cached loader for `poe2db_1_0.json` — zero startup cost and zero idle disk I/O.
    pub fn ensure_loaded(
        &mut self,
        state_dir: &Path,
        data_dir: Option<&Path>,
        league: &str,
        force: bool,
    ) {
        let league_changed = self.cached_league != league;
        if !force
            && !league_changed
            && self
                .last_stat_check
                .is_some_and(|t| t.elapsed() < MTIME_POLL_COOLDOWN)
        {
            return;
        }
        self.cached_league = league.to_string();
        self.last_stat_check = Some(Instant::now());

        let path = Self::resolve_poe2db_path(state_dir, data_dir, league);
        let mtime = std::fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok());
        let key = (path.clone(), mtime);
        if force || self.db_cache_key.as_ref() != Some(&key) {
            self.db_cache_key = Some(key);
            self.db_path_label = path.display().to_string();
            self.db = if mtime.is_some() {
                Poe2Db::load_from_file(&path).ok()
            } else {
                None
            };
            self.db_gen = self.db_gen.wrapping_add(1);
            self.cached_families_key = None;
            self.cached_outputs = None;
        }
    }

    /// Borrow the mtime-cached `Poe2Db` once loaded.
    pub(crate) fn db(&self) -> Option<&Poe2Db> {
        self.db.as_ref()
    }

    fn refresh_families(&mut self) {
        let Some(ref db) = self.db else {
            self.cached_families.clear();
            return;
        };
        let fkey = (self.db_gen, self.slot_key.clone(), self.side);
        if self.cached_families_key.as_ref() == Some(&fkey) {
            return;
        }
        self.cached_families_key = Some(fkey);

        let empty = HashSet::new();
        let mut sides: Vec<&str> = Vec::new();
        match self.side {
            AffixSide::Prefix => sides.push("prefix"),
            AffixSide::Suffix => sides.push("suffix"),
            AffixSide::Both => {
                sides.push("prefix");
                sides.push("suffix");
            }
        }

        let mut map: BTreeMap<String, (String, usize, u64)> = BTreeMap::new();
        for s in sides {
            let (pool, _) = db.build_mod_pool(&self.slot_key, s, 0, DEFAULT_SWEETSPOT_MAX_ILVL, &empty);
            for pt in pool {
                let entry = map
                    .entry(pt.family.clone())
                    .or_insert_with(|| (pt.text.clone(), 0, 0));
                if pt.tier == 1 && !pt.text.is_empty() {
                    entry.0 = pt.text.clone();
                }
                entry.1 += 1;
                entry.2 += u64::from(pt.weight);
            }
        }

        let mut opts: Vec<FamilyOption> = map
            .into_iter()
            .map(|(family, (sample_text, _tiers, total_weight))| FamilyOption {
                family,
                sample_text,
                total_weight,
            })
            .collect();
        opts.sort_by(|a, b| {
            b.total_weight
                .cmp(&a.total_weight)
                .then_with(|| a.family.cmp(&b.family))
        });

        // Keep current target if it exists in this slot+side, otherwise pick first available
        if !opts.iter().any(|o| o.family == self.target_family) {
            self.target_family = opts
                .first()
                .map(|o| o.family.clone())
                .unwrap_or_default();
        }
        // Drop any blocked groups no longer in this slot+side or equal to target
        self.blocked_groups
            .retain(|b| b != &self.target_family && opts.iter().any(|o| &o.family == b));

        self.cached_families = opts;
    }

    fn build_mechanic(&self) -> CraftMechanic {
        match self.mechanic {
            SimMechanicMode::Exalt => CraftMechanic::Exalt {
                grade: self.grade,
                greater_exalt_omen: self.two_draw,
            },
            SimMechanicMode::Desecrate => CraftMechanic::Desecrate {
                ancient_bone: matches!(
                    self.grade,
                    CurrencyGrade::AncientBone | CurrencyGrade::Perfect
                ),
                echoes: if self.abyssal_echoes { 1 } else { 0 },
                choices: 3,
            },
            SimMechanicMode::Forgemark => CraftMechanic::Forgemark { grade: self.grade },
            SimMechanicMode::Essence => CraftMechanic::Essence {
                guaranteed_family: self.target_family.clone(),
            },
        }
    }

    /// Lazy-load live `poe.ninja` `PriceBook` from `state_dir/ninja` and resolve all 55 crafting
    /// currencies via `SolverPrices::from_lookup` (cached per league / snapshot timestamp).
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_prices_loaded(
        &mut self,
        state_dir: &Path,
        league: &str,
        prices_updated_at: Option<DateTime<Utc>>,
        price_items: usize,
        chaos_per_div: f64,
        ex_per_div: f64,
        force: bool,
    ) {
        let key = (
            league.to_string(),
            prices_updated_at,
            price_items,
            chaos_per_div.to_bits(),
            ex_per_div.to_bits(),
        );
        if !force && self.prices_cache_key.as_ref() == Some(&key) {
            return;
        }
        self.prices_cache_key = Some(key);
        let ninja = NinjaClient::new(state_dir.join("ninja"));
        let book = ninja.load_cached_book(league);
        self.cached_prices = solver_prices_from_book_with_fallback(&book, chaos_per_div, ex_per_div);
        self.prices_gen = self.prices_gen.wrapping_add(1);
        self.cached_outputs = None;
    }

    fn ensure_evaluated(&mut self, chaos_per_div: f64, ex_per_div: f64) {
        self.refresh_families();
        let Some(ref db) = self.db else {
            self.cached_outputs = None;
            return;
        };
        if self.target_family.is_empty() {
            self.cached_outputs = None;
            return;
        }

        let prices = if self.prices_cache_key.is_some() {
            self.cached_prices.clone()
        } else {
            SolverPrices::empty(chaos_per_div, ex_per_div)
        };
        let cpd = prices.cpd;
        let epd = prices.ex_per_div;

        let key = SimEvalKey {
            db_gen: self.db_gen,
            slot: self.slot_key.clone(),
            side: self.side,
            target_family: self.target_family.clone(),
            max_tier: self.max_tier,
            ilvl: self.ilvl,
            grade: self.grade,
            mechanic: self.mechanic,
            two_draw: self.two_draw,
            abyssal_echoes: self.abyssal_echoes,
            blocked: self.blocked_groups.clone(),
            base_cost_bits: self.base_cost_div.to_bits(),
            hit_resale_bits: self.hit_resale_div.to_bits(),
            salvage_resale_bits: self.salvage_resale_div.to_bits(),
            batch_size: self.batch_size,
            prices_gen: self.prices_gen,
            cpd_bits: cpd.to_bits(),
            epd_bits: epd.to_bits(),
        };

        if self
            .cached_outputs
            .as_ref()
            .is_some_and(|c| c.key == key)
        {
            return;
        }

        let mechanic = self.build_mechanic();
        let odds_req = OddsRequest {
            slot_key: self.slot_key.clone(),
            ilvl: self.ilvl,
            side: self.side,
            target_families: vec![self.target_family.clone()],
            target_text_contains: Vec::new(),
            max_tier: self.max_tier,
            blocked_groups: self.blocked_groups.clone(),
            mechanic,
            open_prefixes: None,
            open_suffixes: None,
            side_split: false,
            attempt_cost_div: None,
        };
        let odds = compute_odds_with_prices(db, &odds_req, &prices);

        let sweet_req = SweetspotRequest {
            slot_key: self.slot_key.clone(),
            target_families: vec![self.target_family.clone()],
            target_text_contains: Vec::new(),
            max_tier: self.max_tier,
            side: self.side,
            grade: self.grade,
            min_ilvl: 1,
            max_ilvl: DEFAULT_SWEETSPOT_MAX_ILVL,
            blocked_groups: self.blocked_groups.clone(),
            side_split: false,
            greater_exalt_omen: self.mechanic == SimMechanicMode::Exalt && self.two_draw,
            attempt_cost_div: Some(odds.attempt_cost_div),
        };
        let sweetspot = analyze_sweetspot(db, &sweet_req);

        let step = FunnelStep::from_odds(
            format!("{} ({})", self.target_family, self.slot_key),
            &odds,
            self.salvage_resale_div.max(0.0),
        );
        let recipe = FunnelRecipe::new(
            format!("{} → {}", self.slot_key, self.target_family),
            self.base_cost_div.max(0.0),
            self.hit_resale_div.max(0.0),
            vec![step],
        );
        let funnel = simulate_funnel(
            &recipe,
            DEFAULT_TRIALS,
            self.batch_size.clamp(5, 100),
            DEFAULT_SEED,
        );

        self.cached_outputs = Some(CachedSimOutputs {
            key,
            odds,
            sweetspot,
            funnel,
        });
    }
}

pub(crate) fn render_craft_sim_tab(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let state_dir = app.state_dir.clone();
    let data_dir = app.data_dir.clone();
    let league = app.snap.league.clone();
    let cpd = if app.snap.chaos_per_div > 0.0 {
        app.snap.chaos_per_div
    } else {
        22.5
    };
    let epd = if app.snap.ex_per_div > 0.0 {
        app.snap.ex_per_div
    } else {
        150.0
    };

    app.sim_ui
        .ensure_loaded(&state_dir, data_dir.as_deref(), &league, false);
    app.sim_ui.ensure_prices_loaded(
        &state_dir,
        &league,
        app.snap.prices_updated_at,
        app.snap.price_items,
        cpd,
        epd,
        false,
    );
    app.sim_ui.ensure_evaluated(cpd, epd);

    let db_loaded = app.sim_ui.db.is_some();
    let slot_count = app.sim_ui.db.as_ref().map(Poe2Db::slot_count).unwrap_or(0);

    // Top Status Strip
    let top_bar = poe_card()
        .py(px(12.0))
        .px(px(16.0))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(card_heading("PoE2 1.0 Exact Odds, Sweetspot & Funnel Simulator"))
                .child(if db_loaded {
                    status_pill(
                        &format!("poe2db_1_0.json loaded · {slot_count} slots"),
                        Some(GREEN),
                        TEXT_SOFT,
                        0x141b14,
                        0x2a4a2e,
                    )
                } else {
                    status_pill(
                        "poe2db_1_0.json not found in league dir",
                        Some(AMBER),
                        AMBER,
                        0x1d1810,
                        0x544222,
                    )
                }),
        )
        .child(
            poe_btn("sim-reload-db")
                .child("Reload poe2db")
                .on_click(cx.listener(|this, _, _, cx| {
                    let sd = this.state_dir.clone();
                    let dd = this.data_dir.clone();
                    let lg = this.snap.league.clone();
                    let cpd_now = this.snap.chaos_per_div;
                    let epd_now = this.snap.ex_per_div;
                    let upd = this.snap.prices_updated_at;
                    let n_items = this.snap.price_items;
                    this.sim_ui.ensure_loaded(&sd, dd.as_deref(), &lg, true);
                    this.sim_ui
                        .ensure_prices_loaded(&sd, &lg, upd, n_items, cpd_now, epd_now, true);
                    this.show_toast("Reloaded poe2db_1_0.json & live prices", GOLD);
                    cx.notify();
                })),
        );

    if !db_loaded {
        return div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(top_bar)
            .child(
                poe_card()
                    .py(px(34.0))
                    .px(px(28.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .font_family("Georgia")
                            .text_size(px(18.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(GOLD_HI))
                            .child("Place poe2db_1_0.json in Your Active League Directory"),
                    )
                    .child(
                        div()
                            .max_w(px(640.0))
                            .text_size(px(12.5))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "Expected: {}. Once present, Craft Sim computes exact single-step & 2-draw Exalt/Desecrate/Forgemark/Essence odds, ilvl dilution sweetspots, and 10,000-trial Monte Carlo profit funnels instantaneously.",
                                app.sim_ui.db_path_label
                            )),
                    ),
            );
    }

    let controls_card = render_sim_controls(app, cx);

    let mut root = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(top_bar)
        .child(controls_card);

    if let Some(ref out) = app.sim_ui.cached_outputs {
        root = root
            .child(render_odds_card(&out.odds, cpd))
            .child(render_sweetspot_card(&out.sweetspot, app.sim_ui.ilvl))
            .child(render_funnel_card(
                &out.funnel,
                app.sim_ui.base_cost_div,
                app.sim_ui.hit_resale_div,
                app.sim_ui.salvage_resale_div,
                app.sim_ui.batch_size,
                cpd,
                cx,
            ));
    }

    root
}

fn render_sim_controls(app: &LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let ui = &app.sim_ui;
    let ilvl_presets: &[u8] = &[65, 75, 78, 80, 81, 82, 84];

    // Slot picker pills
    let slot_pills = div().flex().flex_wrap().gap(px(5.0)).children(
        CURATED_SLOTS.iter().enumerate().map(|(i, &slot)| {
            let active = ui.slot_key == slot;
            let s_owned = slot.to_string();
            tier_filter_pill(("sim-slot", i), slot, GOLD_HI, active).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.sim_ui.slot_key = s_owned.clone();
                    this.sim_ui.blocked_groups.clear();
                    cx.notify();
                },
            ))
        }),
    );

    // Side + Max Tier + Grade + Mechanic row
    let side_seg = poe_seg()
        .child(
            seg_btn("sim-side-p", "Prefix", ui.side == AffixSide::Prefix).on_click(cx.listener(
                |this, _, _, cx| {
                    this.sim_ui.side = AffixSide::Prefix;
                    cx.notify();
                },
            )),
        )
        .child(
            seg_btn("sim-side-s", "Suffix", ui.side == AffixSide::Suffix).on_click(cx.listener(
                |this, _, _, cx| {
                    this.sim_ui.side = AffixSide::Suffix;
                    cx.notify();
                },
            )),
        )
        .child(
            seg_btn("sim-side-b", "Both", ui.side == AffixSide::Both).on_click(cx.listener(
                |this, _, _, cx| {
                    this.sim_ui.side = AffixSide::Both;
                    cx.notify();
                },
            )),
        );

    let tier_seg = poe_seg()
        .child(
            seg_btn("sim-t-1", "T1 Only", ui.max_tier == Some(1)).on_click(cx.listener(
                |this, _, _, cx| {
                    this.sim_ui.max_tier = Some(1);
                    cx.notify();
                },
            )),
        )
        .child(
            seg_btn("sim-t-2", "T1–T2", ui.max_tier == Some(2)).on_click(cx.listener(
                |this, _, _, cx| {
                    this.sim_ui.max_tier = Some(2);
                    cx.notify();
                },
            )),
        )
        .child(
            seg_btn("sim-t-3", "T1–T3", ui.max_tier == Some(3)).on_click(cx.listener(
                |this, _, _, cx| {
                    this.sim_ui.max_tier = Some(3);
                    cx.notify();
                },
            )),
        )
        .child(
            seg_btn("sim-t-any", "Any Tier", ui.max_tier.is_none()).on_click(cx.listener(
                |this, _, _, cx| {
                    this.sim_ui.max_tier = None;
                    cx.notify();
                },
            )),
        );

    let grade_seg = poe_seg()
        .child(
            seg_btn("sim-g-norm", "Normal (0)", ui.grade == CurrencyGrade::Normal).on_click(
                cx.listener(|this, _, _, cx| {
                    this.sim_ui.grade = CurrencyGrade::Normal;
                    cx.notify();
                }),
            ),
        )
        .child(
            seg_btn("sim-g-grt", "Greater (35)", ui.grade == CurrencyGrade::Greater).on_click(
                cx.listener(|this, _, _, cx| {
                    this.sim_ui.grade = CurrencyGrade::Greater;
                    cx.notify();
                }),
            ),
        )
        .child(
            seg_btn("sim-g-anc", "Ancient (40)", ui.grade == CurrencyGrade::AncientBone).on_click(
                cx.listener(|this, _, _, cx| {
                    this.sim_ui.grade = CurrencyGrade::AncientBone;
                    cx.notify();
                }),
            ),
        )
        .child(
            seg_btn("sim-g-perf", "Perfect (50)", ui.grade == CurrencyGrade::Perfect).on_click(
                cx.listener(|this, _, _, cx| {
                    this.sim_ui.grade = CurrencyGrade::Perfect;
                    cx.notify();
                }),
            ),
        );

    let mech_seg = poe_seg()
        .child(
            seg_btn("sim-m-ex", "Exalt", ui.mechanic == SimMechanicMode::Exalt).on_click(
                cx.listener(|this, _, _, cx| {
                    this.sim_ui.mechanic = SimMechanicMode::Exalt;
                    cx.notify();
                }),
            ),
        )
        .child(
            seg_btn(
                "sim-m-desec",
                "Desecrate (3-Pick)",
                ui.mechanic == SimMechanicMode::Desecrate,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.sim_ui.mechanic = SimMechanicMode::Desecrate;
                cx.notify();
            })),
        )
        .child(
            seg_btn(
                "sim-m-fm",
                "Forgemark",
                ui.mechanic == SimMechanicMode::Forgemark,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.sim_ui.mechanic = SimMechanicMode::Forgemark;
                cx.notify();
            })),
        )
        .child(
            seg_btn("sim-m-ess", "Essence", ui.mechanic == SimMechanicMode::Essence).on_click(
                cx.listener(|this, _, _, cx| {
                    this.sim_ui.mechanic = SimMechanicMode::Essence;
                    cx.notify();
                }),
            ),
        );

    // ilvl selector + 2-Draw / Echoes toggle
    let ilvl_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("ilvl:"))
                .child(mini_btn("sim-ilvl-dec", "−").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.ilvl = this.sim_ui.ilvl.saturating_sub(1).max(1);
                    cx.notify();
                })))
                .child(
                    div()
                        .w(px(30.0))
                        .flex()
                        .justify_center()
                        .font_family("Consolas")
                        .text_size(px(12.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(GOLD_HI))
                        .child(ui.ilvl.to_string()),
                )
                .child(mini_btn("sim-ilvl-inc", "+").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.ilvl = (this.sim_ui.ilvl + 1).min(DEFAULT_SWEETSPOT_MAX_ILVL);
                    cx.notify();
                }))),
        )
        .children(ilvl_presets.iter().enumerate().map(|(i, &lvl)| {
            tier_filter_pill(("sim-ilvl-p", i), &format!("i{lvl}"), GOLD, ui.ilvl == lvl)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sim_ui.ilvl = lvl;
                    cx.notify();
                }))
        }))
        .when(ui.mechanic == SimMechanicMode::Exalt, |d| {
            d.child(
                tier_filter_pill(
                    "sim-two-draw",
                    if ui.two_draw {
                        "✓ Omen of Greater Exaltation (2-Draw)"
                    } else {
                        "Omen of Greater Exaltation (2-Draw)"
                    },
                    BLUE,
                    ui.two_draw,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.two_draw = !this.sim_ui.two_draw;
                    cx.notify();
                })),
            )
        })
        .when(ui.mechanic == SimMechanicMode::Desecrate, |d| {
            d.child(
                tier_filter_pill(
                    "sim-echoes",
                    if ui.abyssal_echoes {
                        "✓ Omen of Abyssal Echoes (2× Roll)"
                    } else {
                        "Omen of Abyssal Echoes (2× Roll)"
                    },
                    BLUE,
                    ui.abyssal_echoes,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.abyssal_echoes = !this.sim_ui.abyssal_echoes;
                    cx.notify();
                })),
            )
        });

    // Target Mod family selector (top 24 weighted families in selected slot+side)
    let fam_pills = div().flex().flex_wrap().gap(px(5.0)).children(
        ui.cached_families.iter().take(24).enumerate().map(|(i, opt)| {
            let active = ui.target_family == opt.family;
            let fam_owned = opt.family.clone();
            let short_sample: String = opt.sample_text.chars().take(34).collect();
            let lbl = if short_sample.is_empty() {
                opt.family.clone()
            } else {
                format!("{} · {short_sample}", opt.family)
            };
            tier_filter_pill(("sim-fam", i), &lbl, GOLD_HI, active).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.sim_ui.target_family = fam_owned.clone();
                    this.sim_ui.blocked_groups.retain(|b| b != &fam_owned);
                    cx.notify();
                },
            ))
        }),
    );

    // Optional Mod Blocking pills (top 10 non-target families)
    let block_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(MUTED))
                .child("Block existing mods:"),
        )
        .children(
            ui.cached_families
                .iter()
                .filter(|o| o.family != ui.target_family)
                .take(10)
                .enumerate()
                .map(|(i, opt)| {
            let is_blk = ui.blocked_groups.iter().any(|b| b == &opt.family);
            let fam_owned = opt.family.clone();
            tier_filter_pill(("sim-blk", i), &opt.family, AMBER, is_blk).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(pos) = this
                        .sim_ui
                        .blocked_groups
                        .iter()
                        .position(|b| b == &fam_owned)
                    {
                        this.sim_ui.blocked_groups.remove(pos);
                    } else {
                        this.sim_ui.blocked_groups.push(fam_owned.clone());
                    }
                    cx.notify();
                },
            ))
        }))
        .when(!ui.blocked_groups.is_empty(), |d| {
            d.child(poe_btn("sim-blk-clear").child("Clear Blocks").on_click(
                cx.listener(|this, _, _, cx| {
                    this.sim_ui.blocked_groups.clear();
                    cx.notify();
                }),
            ))
        });

    poe_card()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Item Slot:"))
                .child(slot_pills),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(side_seg)
                .child(tier_seg)
                .child(grade_seg)
                .child(mech_seg),
        )
        .child(ilvl_row)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "Target Mod Family ({} families in {} {:?}):",
                            ui.cached_families.len(),
                            ui.slot_key,
                            ui.side
                        )),
                )
                .child(fam_pills),
        )
        .child(block_row)
}

fn render_odds_card(odds: &OddsReport, cpd: f64) -> Div {
    let pct_str = format!("{:.2}%", odds.hit_prob * 100.0);
    let avg_str = odds
        .expected_attempts
        .map(|a| format!("1 in {:.2}", a))
        .unwrap_or_else(|| "Impossible".to_string());
    let ci_str = match (odds.ci_63, odds.ci_80, odds.ci_90) {
        (Some(c63), Some(c80), Some(c90)) => format!("{c63} / {c80} / {c90}"),
        _ => "—".to_string(),
    };
    let exp_cost_str = odds
        .expected_cost_div
        .map(|c| fmt_craft_value(c, cpd))
        .unwrap_or_else(|| "—".to_string());
    let per_try_str = format!("{} / try", fmt_craft_value(odds.attempt_cost_div, cpd));
    let ci90_cost_str = odds
        .ci_90_cost_div
        .map(|c| format!("90% CI: {}", fmt_craft_value(c, cpd)))
        .unwrap_or_else(|| "—".to_string());

    let kpis = div()
        .grid()
        .grid_cols(4)
        .gap(px(12.0))
        .child(kpi_rich_card(
            if odds.estimates.is_empty() { "EXACT HIT PROBABILITY" } else { "ESTIMATED HIT PROBABILITY" },
            pct_str,
            if odds.hit_prob >= 0.15 {
                GREEN
            } else if odds.hit_prob > 0.0 {
                GOLD_HI
            } else {
                RED
            },
            avg_str,
        ))
        .child(kpi_rich_card(
            "63% / 80% / 90% CI TRIES",
            ci_str,
            BLUE,
            "Exact geometric tries".into(),
        ))
        .child(kpi_rich_card(
            "EXPECTED CRAFT COST",
            exp_cost_str,
            GOLD_HI,
            format!("{per_try_str} · {ci90_cost_str}"),
        ))
        .child(kpi_rich_card(
            "TARGET / POOL WEIGHT",
            format!("{:.0} / {:.0}", odds.target_weight, odds.total_weight),
            TEXT,
            format!("{} matched tiers", odds.matched_mods.len()),
        ));

    let mut card = poe_card()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(card_heading(if odds.estimates.is_empty() {
                    "Exact Crafting Odds & Confidence Intervals"
                } else {
                    "Estimated Crafting Odds & Confidence Intervals"
                }))
                .when_some(odds.draw2_conditional_prob, |d, p2| {
                    d.child(status_pill(
                        &format!(
                            "2-Draw Exact: Draw 1 {:.2}% · Cond Draw 2 {:.2}% · Combined {:.2}%",
                            odds.draw1_prob * 100.0,
                            p2 * 100.0,
                            odds.hit_prob * 100.0
                        ),
                        Some(BLUE),
                        TEXT_SOFT,
                        0x131b24,
                        0x2c4257,
                    ))
                }),
        )
        .child(kpis)
        .children(estimate_lines(&odds.estimates));

    if let Some(ref bi) = odds.block_impact {
        card = card.child(
            div()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(4.0))
                .bg(rgba(0xf0b94a16))
                .border_1()
                .border_color(rgba(0xf0b94a55))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(AMBER))
                        .child(format!(
                            "Mod Block Impact ({}): {:.2}% → {:.2}% ({:+.1}% relative gain)",
                            bi.blocked_groups.join(", "),
                            bi.unblocked_prob * 100.0,
                            bi.blocked_prob * 100.0,
                            bi.gain_pct
                        )),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(format!("Removed {:.0} weight", bi.weight_removed)),
                ),
        );
    }

    if !odds.matched_mods.is_empty() {
        let mut rows = div()
            .w_full()
            .rounded(px(5.0))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(rgb(0x262018))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(rgb(0x171410))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child(div().w(px(46.0)).child("Tier"))
                    .child(div().w(px(52.0)).child("ilvl"))
                    .child(div().w(px(68.0)).child("Weight"))
                    .child(div().w(px(68.0)).child(if matches!(odds.mechanic, CraftMechanic::Desecrate { .. }) {
                        "Offered"
                    } else {
                        "Prob"
                    }))
                    .child(div().flex_1().child("Modifier")),
            );

        for m in odds.matched_mods.iter().take(12) {
            rows = rows.child(
                div()
                    .px(px(10.0))
                    .py(px(5.0))
                    .border_b_1()
                    .border_color(rgba(0xfff0d20a))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(11.5))
                    .child(
                        div()
                            .w(px(46.0))
                            .font_family("Consolas")
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(format!("T{}", m.tier)),
                    )
                    .child(
                        div()
                            .w(px(52.0))
                            .font_family("Consolas")
                            .text_color(rgb(TEXT_SOFT))
                            .child(format!("i{}", m.ilvl)),
                    )
                    .child(
                        div()
                            .w(px(68.0))
                            .font_family("Consolas")
                            .text_color(rgb(MUTED))
                            .child(format!("{:.0}", m.weight)),
                    )
                    .child(
                        div()
                            .w(px(68.0))
                            .font_family("Consolas")
                            .text_color(rgb(GREEN))
                            .child(format!("{:.2}%", m.prob * 100.0)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(if m.text.is_empty() {
                                m.name.clone()
                            } else {
                                m.text.clone()
                            }),
                    ),
            );
        }
        card = card.child(rows);
    }

    card
}

/// What the odds assume because the game data does not have it, one line each.
fn estimate_lines(estimates: &[String]) -> impl Iterator<Item = Div> {
    estimates.iter().map(|e| div().text_size(px(11.5)).text_color(rgb(AMBER)).child(e.clone()))
}

fn render_sweetspot_card(sw: &SweetspotReport, current_ilvl: u8) -> Div {
    let opt_label = sw
        .optimal_ilvl
        .map(|l| format!("Optimal Base: ilvl {l} ({:.2}%)", sw.optimal_hit_prob * 100.0))
        .unwrap_or_else(|| "Target not rollable in ilvl 1..=84".to_string());

    let mut card = poe_card()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(card_heading("ilvl Sweetspot & Dilution-Trap Table"))
                .child(status_pill(
                    &opt_label,
                    Some(GREEN),
                    GOLD_HI,
                    0x1a1711,
                    0x5c4a2e,
                )),
        )
        .child(
            div()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(4.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(BORDER))
                .text_size(px(12.0))
                .text_color(rgb(TEXT_SOFT))
                .child(sw.recommendation.clone()),
        )
        .children(estimate_lines(&sw.estimates));

    if let Some(ref cliff) = sw.worst_dilution_cliff {
        card = card.child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(4.0))
                .bg(rgba(0xe868681a))
                .border_1()
                .border_color(rgba(0xe8686855))
                .text_size(px(11.5))
                .text_color(rgb(RED))
                .child(format!(
                    "Worst Dilution Cliff: i{} → i{} ({:.2}% → {:.2}%, -{:.1}% rel · +{:.0} wt: {})",
                    cliff.from_ilvl,
                    cliff.to_ilvl,
                    cliff.prob_before * 100.0,
                    cliff.prob_after * 100.0,
                    cliff.relative_drop_pct,
                    cliff.added_weight,
                    cliff.added_families.join(", ")
                )),
        );
    }

    if !sw.breakpoints.is_empty() {
        let mut tbl = div()
            .w_full()
            .rounded(px(5.0))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(rgb(0x262018))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(rgb(0x171410))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child(div().w(px(56.0)).child("ilvl"))
                    .child(div().w(px(74.0)).child("Hit %"))
                    .child(div().w(px(74.0)).child("Avg Tries"))
                    .child(div().w(px(64.0)).child("80% CI"))
                    .child(div().w(px(78.0)).child("Δ Prob"))
                    .child(div().flex_1().child("Newly Unlocked Dilution")),
            );

        for row in sw.breakpoints.iter().filter(|r| r.hit_prob > 0.0).take(16) {
            let is_opt = sw.optimal_ilvl == Some(row.ilvl);
            let is_cur = row.ilvl == current_ilvl;
            let row_bg = if is_opt {
                rgba(0x4df27314)
            } else if is_cur {
                rgb(GOLD_DARK)
            } else {
                rgba(0x00000000)
            };
            let delta_col = if row.prob_delta_from_prev > 1e-6 {
                GREEN
            } else if row.prob_delta_from_prev < -1e-6 {
                RED
            } else {
                DIM
            };
            let unlocked = if row.newly_unlocked_families.is_empty() {
                "—".to_string()
            } else {
                format!(
                    "+{:.0} wt ({})",
                    row.newly_unlocked_dilution_weight,
                    row.newly_unlocked_families.join(", ")
                )
            };

            tbl = tbl.child(
                div()
                    .px(px(10.0))
                    .py(px(5.0))
                    .bg(row_bg)
                    .border_b_1()
                    .border_color(rgba(0xfff0d20a))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(11.5))
                    .child(
                        div()
                            .w(px(56.0))
                            .font_family("Consolas")
                            .font_weight(if is_opt {
                                FontWeight::BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if is_opt { GREEN } else { GOLD_HI }))
                            .child(if is_opt {
                                format!("i{} ★", row.ilvl)
                            } else {
                                format!("i{}", row.ilvl)
                            }),
                    )
                    .child(
                        div()
                            .w(px(74.0))
                            .font_family("Consolas")
                            .text_color(rgb(TEXT))
                            .child(format!("{:.2}%", row.hit_prob * 100.0)),
                    )
                    .child(
                        div()
                            .w(px(74.0))
                            .font_family("Consolas")
                            .text_color(rgb(TEXT_SOFT))
                            .child(
                                row.expected_attempts
                                    .map(|a| format!("{a:.2}"))
                                    .unwrap_or_else(|| "—".into()),
                            ),
                    )
                    .child(
                        div()
                            .w(px(64.0))
                            .font_family("Consolas")
                            .text_color(rgb(MUTED))
                            .child(
                                row.ci_80
                                    .map(|c| c.to_string())
                                    .unwrap_or_else(|| "—".into()),
                            ),
                    )
                    .child(
                        div()
                            .w(px(78.0))
                            .font_family("Consolas")
                            .text_color(rgb(delta_col))
                            .child(format!("{:+.2}%", row.prob_delta_from_prev * 100.0)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(MUTED))
                            .truncate()
                            .child(unlocked),
                    ),
            );
        }
        card = card.child(tbl);
    }

    card
}

fn render_funnel_card(
    funnel: &FunnelReport,
    base_cost_div: f64,
    hit_resale_div: f64,
    salvage_resale_div: f64,
    batch_size: usize,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let ev_col = if funnel.net_ev_div > 0.05 {
        GREEN
    } else if funnel.net_ev_div < -0.05 {
        RED
    } else {
        AMBER
    };
    let ruin_col = if funnel.prob_net_loss_batch <= 0.10 {
        GREEN
    } else if funnel.prob_net_loss_batch <= 0.30 {
        AMBER
    } else {
        RED
    };

    let param_strip = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(14.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(4.0))
        .bg(rgb(RECESS_BG))
        .border_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Base Cost:"))
                .child(mini_btn("sim-bc-dec", "−").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.base_cost_div = (this.sim_ui.base_cost_div - 0.5).max(0.0);
                    cx.notify();
                })))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT))
                        .child(format!("{base_cost_div:.1}d")),
                )
                .child(mini_btn("sim-bc-inc", "+").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.base_cost_div = (this.sim_ui.base_cost_div + 0.5).min(200.0);
                    cx.notify();
                }))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Hit Resale:"))
                .child(mini_btn("sim-hr-dec", "−").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.hit_resale_div = (this.sim_ui.hit_resale_div - 2.0).max(0.5);
                    cx.notify();
                })))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(12.0))
                        .text_color(rgb(GREEN))
                        .child(format!("{hit_resale_div:.1}d")),
                )
                .child(mini_btn("sim-hr-inc", "+").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.hit_resale_div = (this.sim_ui.hit_resale_div + 2.0).min(500.0);
                    cx.notify();
                }))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Salvage:"))
                .child(mini_btn("sim-sr-dec", "−").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.salvage_resale_div =
                        (this.sim_ui.salvage_resale_div - 0.25).max(0.0);
                    cx.notify();
                })))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_SOFT))
                        .child(format!("{salvage_resale_div:.2}d")),
                )
                .child(mini_btn("sim-sr-inc", "+").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.salvage_resale_div =
                        (this.sim_ui.salvage_resale_div + 0.25).min(100.0);
                    cx.notify();
                }))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Batch:"))
                .child(mini_btn("sim-bs-dec", "−").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.batch_size = this.sim_ui.batch_size.saturating_sub(5).max(5);
                    cx.notify();
                })))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(12.0))
                        .text_color(rgb(GOLD_HI))
                        .child(format!("{batch_size} crafts")),
                )
                .child(mini_btn("sim-bs-inc", "+").on_click(cx.listener(|this, _, _, cx| {
                    this.sim_ui.batch_size = (this.sim_ui.batch_size + 5).min(100);
                    cx.notify();
                }))),
        );

    let kpis = div()
        .grid()
        .grid_cols(4)
        .gap(px(12.0))
        .child(kpi_rich_card(
            "NET EV / CRAFT",
            fmt_craft_delta(funnel.net_ev_div, cpd),
            ev_col,
            format!("ROI {:+.1}% · Hit {:.1}%", funnel.roi_pct, funnel.hit_rate * 100.0),
        ))
        .child(kpi_rich_card(
            "MEAN COST → REV",
            format!(
                "{} → {}",
                fmt_craft_value(funnel.mean_cost_div, cpd),
                fmt_craft_value(funnel.mean_revenue_div, cpd)
            ),
            GOLD_HI,
            format!("{} seeded trials", funnel.trials),
        ))
        .child(kpi_rich_card(
            "SINGLE p10 / p50 / p90",
            format!(
                "{} / {} / {}",
                fmt_craft_delta(funnel.p10_profit_div, cpd),
                fmt_craft_delta(funnel.p50_profit_div, cpd),
                fmt_craft_delta(funnel.p90_profit_div, cpd)
            ),
            TEXT,
            format!("Profitable: {:.1}%", funnel.prob_profit_single * 100.0),
        ))
        .child(kpi_rich_card(
            &format!("{batch_size}-CRAFT BATCH RUIN RISK"),
            format!("{:.1}%", funnel.prob_net_loss_batch * 100.0),
            ruin_col,
            format!(
                "Bankroll p90: {} · Med Net: {}",
                fmt_craft_value(funnel.batch_bankroll_p90_div, cpd),
                fmt_craft_delta(funnel.batch_profit_p50_div, cpd)
            ),
        ));

    poe_card()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(card_heading("Quick Monte Carlo Profit Funnel"))
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(2.5))
                        .rounded(px(4.0))
                        .bg(rgb(CARD_2))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .text_size(px(11.0))
                        .text_color(rgb(MUTED))
                        .child(format!("Deterministic seed {} · {} trials", funnel.seed, funnel.trials)),
                ),
        )
        .child(param_strip)
        .child(kpis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_slots_cover_poe2_1_0_hybrids_swords_and_jewels_without_duplicates() {
        let mut seen = HashSet::new();
        for &slot in CURATED_SLOTS {
            assert!(seen.insert(slot), "duplicate slot in CURATED_SLOTS: {slot}");
        }
        for required in [
            "Boots (DEX/INT)",
            "Gloves (STR)",
            "Gloves (STR/DEX)",
            "Gloves (STR/INT)",
            "Gloves (DEX/INT)",
            "Two-Hand Sword",
            "Ruby Jewel",
            "Emerald Jewel",
            "Sapphire Jewel",
            "Buckler",
            "Crest Shield",
            "Targe",
            "Talisman",
        ] {
            assert!(
                seen.contains(required),
                "CURATED_SLOTS missing PoE2 1.0 slot: {required}"
            );
        }
    }

    #[test]
    fn resolve_poe2db_path_falls_back_to_data_dir() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2_sim_resolve_db_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let state_dir = tmp.join("state");
        let data_dir = tmp.join("data");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let expected = data_dir.join("poe2db_1_0.json");
        std::fs::write(&expected, "{}").unwrap();

        let got = CraftSimUiState::resolve_poe2db_path(
            &state_dir,
            Some(&data_dir),
            "IsolatedSimTestLeague",
        );
        assert_eq!(got, expected);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
