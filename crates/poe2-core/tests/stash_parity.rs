#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use poe2_core::models::Catalog;
use poe2_core::occluder::{InventoryPanel, NumberGlyphs, OccluderDetector};
use poe2_core::stash::StashTabReader;
use poe2_cv::imread_bgr;
use std::path::Path;
use std::time::Instant;

fn repo_data_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("data")
}

#[test]
fn load_all_shipped_data_assets() {
    let data = repo_data_dir();
    let ui = data.join("ui");
    let cat_dir = data.join("catalog");

    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog.json");
    assert!(catalog.items.len() > 1000, "expected >1000 catalog items");

    let stash = StashTabReader::load(&ui).expect("load stash-tabs.json + templates");
    assert_eq!(stash.tab_kinds().len(), 13);

    let _inv = InventoryPanel::load(&ui).expect("load inventory panel templates");
    let occ = OccluderDetector::load(&ui).expect("load occluder templates");
    assert_eq!(occ.header_count(), 7, "expected all 7 tooltip header templates loaded");
    let _glyphs = NumberGlyphs::load(&ui).expect("load number glyph templates");
}

#[test]
fn all_catalog_webp_images_exist() {
    let cat_dir = repo_data_dir().join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog.json");
    for item in &catalog.items {
        let p = cat_dir.join(&item.image);
        assert!(p.is_file(), "missing catalog image {}", p.display());
    }
}

#[test]
fn poe2_1_0_catalog_and_stash_layout_parity() {
    let data = repo_data_dir();
    let catalog = Catalog::load(data.join("catalog/catalog.json")).expect("load catalog.json");
    let names: std::collections::HashSet<&str> =
        catalog.items.iter().map(|i| i.name_en.as_str()).collect();
    for required in [
        "Auric Gold",
        "Crimson Iron",
        "Bloodvial of Sevira",
        "Sanguar Oil",
        "Sanguar Resin",
        "Sanguar Thread",
        "Silas' Hunger",
        "Pale Sovereign's Demand",
        "Rune of Liberation",
        "Ancient Rune of Blades",
        "Ancient Rune of Extraction",
        "Ancient Rune of Mechanism",
        "Sevira's First Signet",
    ] {
        assert!(
            names.contains(required),
            "PoE2 1.0 catalog missing {required}"
        );
    }

    let stash = StashTabReader::load(data.join("ui")).expect("load StashTabReader");
    assert!(
        stash.categories_of("Orbs").contains(&"Forgemarks".to_string()),
        "Orbs wildcard slots must include Forgemarks category"
    );

    let raw = std::fs::read_to_string(data.join("ui/stash-tabs.json")).expect("read stash-tabs");
    assert!(raw.contains("\"The Triskelion Reforged\""));
    assert!(!raw.contains("\"Triskelion Reforged\""));
    assert!(raw.contains("\"Rune of Liberation\""));
    assert!(!raw.contains("\"Rune of Acrobatics\""));
    assert!(raw.contains("\"Ancient Rune of Blades\""));
    assert!(raw.contains("\"Soul Core of Vizoma\""));
}

#[test]
fn free_slot_identifier_recognizes_sanguar_forgemarks_and_perfect_runes_amidst_crowded_pool() {
    use poe2_core::models::PixelBox;
    use poe2_core::stash::{StashIdentifier, StashSlot};
    use poe2_cv::{ImageBgr, imread_bgra, resize_bgra_area};

    let data = repo_data_dir();
    let cat_dir = data.join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog.json");
    let mut id = StashIdentifier::new(&catalog, &cat_dir);

    // Full currency pool (~640+ items, including all 14 Perfect Runes, 14 Greater Runes,
    // all Forgemarks, and multi-level Thaumaturgic Flux sharing artwork).
    let pool: Vec<String> = catalog
        .items
        .iter()
        .filter(|i| i.kind == "currency")
        .map(|i| i.name_en.clone())
        .collect();

    for (slot_idx, target) in [
        "Bloodvial of Sevira",
        "Bloodvial of Eldra",
        "Bloodvial of Komaki",
        "Vermilion Gold",
        "Raw Bloodstone",
        "Scarlet Hide",
        "Sanguar Oil",
        "Sanguar Resin",
        "Sanguar Thread",
        "Sanguine Iron",
        "Perfect Iron Rune",
        "Undying Hide",
    ]
    .into_iter()
    .enumerate()
    {
        let item = catalog
            .items
            .iter()
            .find(|i| i.name_en == target)
            .unwrap_or_else(|| panic!("missing catalog item {target}"));
        let (bgra, _) = imread_bgra(cat_dir.join(&item.image)).expect("load item webp");
        let art_sz = 62usize;
        let resized = resize_bgra_area(&bgra, art_sz, art_sz);
        let comp = resized.composite_over([55, 14, 14]);

        // Place onto a synthetic 70x70 Orbs free slot background ([55,14,14] blue ground).
        let mut frame = ImageBgr::new(90, 90, [55, 14, 14]);
        let ox = 10 + (70 - art_sz) / 2;
        let oy = 10 + (70 - art_sz) / 2;
        for y in 0..art_sz {
            for x in 0..art_sz {
                frame.set(ox + x, oy + y, comp.get(x, y));
            }
        }

        let slot = StashSlot {
            index: 37 + slot_idx,
            name: None,
            bounds: PixelBox::new(10, 10, 70, 70),
            present: true,
            blue: 0.5,
            bright: 200,
            free: true,
            named_by: None,
            alternatives: None,
            covered: false,
            stack_count: Some(1),
        };
        let got = id.verify_or_identify(&frame, "Orbs", &slot, &pool);
        assert_eq!(
            got.as_deref(),
            Some(target),
            "expected free-slot StashIdentifier to identify {target} at slot {}, got {got:?}",
            37 + slot_idx
        );
    }
}

#[test]
fn verify_captured_diag_stash_scans_when_env_set() {
    let Ok(dir_env) = std::env::var("POE2_DIAG_SCANS_DIR") else {
        return;
    };
    let dir = Path::new(dir_env.trim());
    if !dir.is_dir() {
        return;
    }
    let data = repo_data_dir();
    let reader = StashTabReader::load(data.join("ui")).expect("load reader");
    let catalog = Catalog::load(data.join("catalog/catalog.json")).expect("load catalog");
    let mut id = poe2_core::stash::StashIdentifier::new(&catalog, data.join("catalog"));
    let pool: Vec<String> = catalog
        .items
        .iter()
        .filter(|i| i.kind == "currency")
        .map(|i| i.name_en.clone())
        .collect();

    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("png") {
            continue;
        }
        let img = imread_bgr(&path).expect("read png");
        let win = reader.locate(&img).unwrap_or_else(|| panic!("failed to locate {:?}", path));
        let mut slots = reader.read(&img, &win);
        let mut unid = 0usize;
        for s in &mut slots {
            if !s.present {
                continue;
            }
            if s.name.is_none() || s.alternatives.is_some() {
                s.name = id.verify_or_identify(&img, &win.kind, s, &pool);
                if s.name.is_none() {
                    unid += 1;
                    // Print top-5 single-item scores for debugging any unidentified free slot
                    let mut top: Vec<(String, f64)> = [
                        "Sanguine Iron",
                        "Sovereign Iron",
                        "Crimson Iron",
                        "Sanguar Resin",
                        "Sanguar Oil",
                        "Sanguar Thread",
                        "Raw Bloodstone",
                        "Incurable Hide",
                        "Undying Hide",
                        "Ulaman's Gaze",
                    ]
                    .iter()
                    .map(|&n| (n.to_string(), id.score(&img, s.bounds, n)))
                    .collect();
                    top.sort_by(|a, b| b.1.total_cmp(&a.1));
                    println!(
                        "  UNID slot {} in {} (blue={:.3} bright={}): top={:?}",
                        s.index,
                        win.kind,
                        s.blue,
                        s.bright,
                        &top[..5]
                    );
                }
            }
        }
        let present = slots.iter().filter(|s| s.present).count();
        println!(
            "{:26} | present={:2} unid={}",
            win.kind, present, unid
        );
        if win.kind == "Orbs" {
            let gb = &slots[27];
            println!("  Orbs Glassblower's Bauble: present={} count={:?}", gb.present, gb.stack_count);
            let s44 = &slots[44];
            println!("  Orbs slot[44]: present={} name={:?} count={:?}", s44.present, s44.name, s44.stack_count);
        }
        if win.kind == "Expedition" {
            for (i, s) in slots.iter().enumerate().take(5) {
                println!("  Expedition top[{}]: present={} name={:?} count={:?}", i, s.present, s.name, s.stack_count);
            }
        }
        if win.kind == "Abyss" {
            for i in [5, 6, 9] {
                let s = &slots[i];
                println!("  Abyss slot[{}]: present={} name={:?} count={:?}", i, s.present, s.name, s.stack_count);
            }
        }
        if win.kind == "Socketable Idole" {
            for i in [4, 8] {
                let s = &slots[i];
                println!("  Idole slot[{}]: present={} name={:?} count={:?}", i, s.present, s.name, s.stack_count);
            }
        }
        if win.kind == "Essence" {
            for i in [15, 19, 47, 51, 59, 63, 67, 75] {
                let s = &slots[i];
                println!("  Essence slot[{}]: {} count={:?}", i, s.name.as_deref().unwrap_or("?"), s.stack_count);
            }
        }
    }
}

#[test]
fn real_1440p_stash_screenshots_detect_tabs_and_stack_counts() {
    let Ok(samples_env) = std::env::var("POE2_STASH_SAMPLES_DIR") else {
        return;
    };
    let samples = Path::new(samples_env.trim());
    if !samples.is_dir() {
        return;
    }
    let ui = repo_data_dir().join("ui");
    let reader = StashTabReader::load(&ui).expect("load StashTabReader");
    let inv = InventoryPanel::load(&ui).expect("load InventoryPanel");

    let cases = [
        "currency_2560x1440.png",
        "essence_2560x1440.png",
        "delirium_2560x1440.png",
        "breach_2560x1440.png",
        "ritual_2560x1440.png",
        "abyss_2560x1440.png",
        "expedition_2560x1440.png",
        "fragments_2560x1440.png",
        "socketables_runes_2560x1440.png",
        "socketables_soulcores_2560x1440.png",
        "socketables_idols_2560x1440.png",
        "socketables_augments_2560x1440.png",
        "socketables_kalguuran_2560x1440.png",
    ];

    let mut matched_tabs = 0usize;
    let mut inv_found = 0usize;
    for fname in cases {
        let p = samples.join(fname);
        if !p.exists() {
            continue;
        }
        let img = imread_bgr(&p).expect("read sample screenshot");
        let t0 = Instant::now();
        let win = reader.locate(&img);
        let locate_ms = t0.elapsed().as_secs_f64() * 1000.0;

        if let Some(w) = win {
            matched_tabs += 1;
            let t1 = Instant::now();
            let slots = reader.read(&img, &w);
            let read_ms = t1.elapsed().as_secs_f64() * 1000.0;
            let present: Vec<_> = slots.iter().filter(|s| s.present).collect();
            let total_stacks: u64 = present
                .iter()
                .map(|s| s.stack_count.unwrap_or(0) as u64)
                .sum();
            let multi_stack = present
                .iter()
                .filter(|s| s.stack_count.unwrap_or(0) > 1)
                .count();
            println!(
                "{fname:38} -> kind={:22} score={:.3} present={:3} multi_stack={:3} sum={:6} (locate={:.1}ms read={:.1}ms)",
                w.kind,
                w.anchor_score,
                present.len(),
                multi_stack,
                total_stacks,
                locate_ms,
                read_ms
            );
        } else {
            println!("{fname:38} -> NOT DETECTED (locate={locate_ms:.1}ms)");
        }

        if inv.locate(&img).is_some() {
            inv_found += 1;
        }
    }

    println!("Summary: matched_tabs={matched_tabs}/13, inv_found={inv_found}/13");
    assert!(
        matched_tabs >= 10,
        "expected most real stash tabs to match, got {matched_tabs}/13"
    );
}

#[test]
fn detect_tier_roman_badge_handles_top_and_bottom_serif_bars() {
    use poe2_core::stash::detect_tier_roman_badge;
    use poe2_cv::ImageBgr;

    let make_serifed_slot = |bars: usize| -> ImageBgr {
        let w = 70usize;
        let h = 70usize;
        let mut img = ImageBgr::new(w, h, [16, 14, 20]);
        let xs: &[usize] = match bars {
            2 => &[52, 58],
            3 => &[46, 52, 58],
            _ => &[],
        };
        if let (Some(&first_x), Some(&last_x)) = (xs.first(), xs.last()) {
            // Full-width top and bottom serif bars spanning across all stems (which previously
            // bridged adjacent strokes into one wide bar when scanning the entire badge height).
            for y in [48usize, 49, 61, 62] {
                for x in first_x.saturating_sub(1)..=(last_x + 2) {
                    img.set(x, y, [245, 245, 245]);
                }
            }
            for &bx in xs {
                for y in 48..=62 {
                    for dx in 0..2 {
                        img.set(bx + dx, y, [245, 245, 245]);
                    }
                }
            }
        }
        img
    };

    assert_eq!(detect_tier_roman_badge(&make_serifed_slot(0)), 1);
    assert_eq!(detect_tier_roman_badge(&make_serifed_slot(2)), 2);
    assert_eq!(detect_tier_roman_badge(&make_serifed_slot(3)), 3);
}

fn build_synthetic_orbs_frame(ui_dir: &Path) -> poe2_cv::ImageBgr {
    use poe2_cv::{ImageBgr, imread_gray};

    let tmpl = imread_gray(ui_dir.join("stash-orbs.png")).expect("load stash-orbs.png");
    let mut frame = ImageBgr::new(2560, 1440, [8, 8, 10]);
    // templateArea in stash-tabs.json is (40, 240, 820, 750)
    for y in 0..tmpl.height {
        for x in 0..tmpl.width {
            let v = tmpl.get(x, y);
            frame.set(40 + x, 240 + y, [v, v, v]);
        }
    }
    frame
}

fn stamp_catalog_item_into_slot(
    frame: &mut poe2_cv::ImageBgr,
    catalog: &Catalog,
    cat_dir: &Path,
    item_name: &str,
    center_x: f64,
    center_y: f64,
    ground_bgr: [u8; 3],
) {
    use poe2_cv::{imread_bgra, resize_bgra_area};

    let item = catalog
        .items
        .iter()
        .find(|i| i.name_en == item_name)
        .unwrap_or_else(|| panic!("missing catalog item {item_name}"));
    let (bgra, _) = imread_bgra(cat_dir.join(&item.image)).expect("load item webp");
    let bx = center_x.round() as usize - 35;
    let by = center_y.round() as usize - 35;
    for y in by..(by + 70) {
        for x in bx..(bx + 70) {
            frame.set(x, y, ground_bgr);
        }
    }
    let art_sz = 62usize;
    let resized = resize_bgra_area(&bgra, art_sz, art_sz);
    let comp = resized.composite_over(ground_bgr);
    let ox = bx + (70 - art_sz) / 2;
    let oy = by + (70 - art_sz) / 2;
    for y in 0..art_sz {
        for x in 0..art_sz {
            frame.set(ox + x, oy + y, comp.get(x, y));
        }
    }
}

fn stamp_digits_into_slot(
    frame: &mut poe2_cv::ImageBgr,
    ui_dir: &Path,
    center_x: f64,
    center_y: f64,
    text: &str,
    bgr: [u8; 3],
) {
    use poe2_cv::{Interpolation, imread_gray, resize_gray};

    let bx = center_x.round() as usize - 35;
    let by = center_y.round() as usize - 35;
    let mut cur_x = bx + 6;
    let y0 = by + 6;
    for ch in text.chars() {
        let tmpl = imread_gray(ui_dir.join("stack-digits").join(format!("{ch}.png")))
            .expect("load digit template");
        let w = if ch == '1' { 6 } else { 9 };
        let h = 15usize;
        let scaled = resize_gray(&tmpl, w, h, Interpolation::Area);
        // Paint PoE2's 1px dark outline behind the glyph first so bright item art doesn't fuse
        for y in 0..h {
            for x in 0..w {
                if scaled.get(x, y) >= 120 {
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            let px = (cur_x + x) as i32 + dx;
                            let py = (y0 + y) as i32 + dy;
                            if px >= 0 && py >= 0 {
                                frame.set(px as usize, py as usize, [12, 12, 16]);
                            }
                        }
                    }
                }
            }
        }
        for y in 0..h {
            for x in 0..w {
                if scaled.get(x, y) >= 120 {
                    frame.set(cur_x + x, y0 + y, bgr);
                }
            }
        }
        cur_x += w + 1;
    }
}

#[test]
fn single_item_tab_is_never_marked_covered_by_self_median() {
    let data = repo_data_dir();
    let ui = data.join("ui");
    let cat_dir = data.join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog");
    let reader = StashTabReader::load(&ui).expect("load StashTabReader");

    let mut frame = build_synthetic_orbs_frame(&ui);
    // Stamp ONLY ONE item (Divine Orb at slot 14: x=534.5, y=329.5) with a dark bottom strip
    // that would trip `bottom_strip_value < usual` if `usual` were computed from < 3 items.
    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Divine Orb", 534.5, 329.5, [75, 18, 18]);
    let bx = 534 - 35;
    let by = 330 - 35;
    for y in (by + 58)..(by + 66) {
        for x in (bx + 6)..(bx + 64) {
            frame.set(x, y, [5, 5, 5]);
        }
    }

    let win = reader.locate(&frame).expect("locate synthetic Orbs tab");
    assert_eq!(win.kind, "Orbs");
    let slots = reader.read(&frame, &win);
    let present: Vec<_> = slots.iter().filter(|s| s.present).collect();
    assert_eq!(present.len(), 1, "expected exactly 1 present slot");
    assert_eq!(present[0].name.as_deref(), Some("Divine Orb"));
    assert!(
        !present[0].covered,
        "a single-item tab must never mark its sole item covered"
    );
    assert_eq!(present[0].stack_count, Some(1));
}

#[test]
fn hermetic_synthetic_orbs_tab_verifies_locate_read_and_identify_without_env() {
    use poe2_core::stash::StashIdentifier;

    let data = repo_data_dir();
    let ui = data.join("ui");
    let cat_dir = data.join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog");
    let reader = StashTabReader::load(&ui).expect("load StashTabReader");
    let mut id = StashIdentifier::new(&catalog, &cat_dir);
    let pool: Vec<String> = catalog
        .items
        .iter()
        .filter(|i| i.kind == "currency")
        .map(|i| i.name_en.clone())
        .collect();

    let mut frame = build_synthetic_orbs_frame(&ui);
    let ground = [60, 16, 16];

    // Named slots: Divine Orb (14), Exalted Orb (24), Chaos Orb (29)
    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Divine Orb", 534.5, 329.5, ground);
    stamp_digits_into_slot(&mut frame, &ui, 534.5, 329.5, "42", [240, 240, 240]);

    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Exalted Orb", 84.5, 509.5, ground);
    stamp_digits_into_slot(&mut frame, &ui, 84.5, 509.5, "123", [240, 240, 240]);

    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Chaos Orb", 84.5, 599.5, ground);
    stamp_digits_into_slot(&mut frame, &ui, 84.5, 599.5, "5000", [105, 195, 240]);

    // Free slot 37 (x=201.5, y=869.5): Bloodvial of Eldra
    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Bloodvial of Eldra", 201.5, 869.5, ground);

    // Free slot 38 (x=282.5, y=869.5): Greater Chaos Orb with serifed `II` Roman numeral badge
    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Greater Chaos Orb", 282.5, 869.5, ground);
    let bx38 = 283usize - 35;
    let by38 = 870usize - 35;
    for y in [48usize, 49, 61, 62] {
        for x in 51..=60 {
            frame.set(bx38 + x, by38 + y, [245, 245, 245]);
        }
    }
    for &stem_x in &[52usize, 58] {
        for y in 48..=62 {
            for dx in 0..2 {
                frame.set(bx38 + stem_x + dx, by38 + y, [245, 245, 245]);
            }
        }
    }

    let win = reader.locate(&frame).expect("locate synthetic Orbs tab");
    assert_eq!(win.kind, "Orbs");
    assert!(win.anchor_score >= 0.90, "expected high anchor score, got {}", win.anchor_score);

    let mut slots = reader.read(&frame, &win);
    let mut found: std::collections::HashMap<usize, (Option<String>, Option<u32>, bool)> =
        std::collections::HashMap::new();
    for s in &mut slots {
        if !s.present {
            continue;
        }
        let verified = id.verify_or_identify(&frame, &win.kind, s, &pool);
        found.insert(s.index, (verified, s.stack_count, s.covered));
    }

    assert_eq!(found.len(), 5, "expected 5 present slots, got {found:?}");
    assert_eq!(found.get(&14), Some(&(Some("Divine Orb".into()), Some(42), false)));
    assert_eq!(found.get(&24), Some(&(Some("Exalted Orb".into()), Some(123), false)));
    assert_eq!(found.get(&29), Some(&(Some("Chaos Orb".into()), Some(5000), false)));
    assert_eq!(found.get(&37), Some(&(Some("Bloodvial of Eldra".into()), Some(1), false)));
    assert_eq!(found.get(&38), Some(&(Some("Greater Chaos Orb".into()), Some(1), false)));
}

#[test]
fn orbs_tab_recognizes_both_1_0_1_and_legacy_1_0_0_templates_with_51_slot_layout() {
    use poe2_cv::{ImageBgr, Rect, imread_gray};

    let ui = repo_data_dir().join("ui");
    let reader = StashTabReader::load(&ui).expect("load StashTabReader");
    assert_eq!(reader.tab_kinds().len(), 13);

    for tmpl_name in ["stash-orbs.png", "stash-orbs-1_0_0.png"] {
        let tmpl = imread_gray(ui.join(tmpl_name))
            .unwrap_or_else(|e| panic!("load {tmpl_name}: {e}"));
        assert_eq!((tmpl.width, tmpl.height), (820, 750));

        let mut frame = ImageBgr::new(2560, 1440, [8, 8, 10]);
        for y in 0..tmpl.height {
            for x in 0..tmpl.width {
                let v = tmpl.get(x, y);
                frame.set(40 + x, 240 + y, [v, v, v]);
            }
        }

        let win = reader
            .locate(&frame)
            .unwrap_or_else(|| panic!("expected {tmpl_name} to locate as Orbs"));
        assert_eq!(win.kind, "Orbs");
        assert!(
            win.anchor_score >= 0.90,
            "expected >= 0.90 anchor score for {tmpl_name}, got {:.4}",
            win.anchor_score
        );

        let crop = frame.crop(Rect::new(40, 240, 820, 750));
        assert!(
            reader.is_tab_still_present(&crop, "Orbs"),
            "expected is_tab_still_present(Orbs) == true for {tmpl_name}"
        );

        let slots = reader.read(&frame, &win);
        assert_eq!(slots.len(), 51, "Orbs tab must have 51 slots");
        assert_eq!(
            slots.iter().filter(|s| s.free).count(),
            14,
            "Orbs tab must have 14 bottom free slots"
        );
        assert_eq!(slots[13].name.as_deref(), Some("Fracturing Orb"));
        assert_eq!(slots[14].name.as_deref(), Some("Divine Orb"));
        assert_eq!(slots[15].name.as_deref(), Some("Artificer's Orb"));
        assert_eq!(slots[20].name.as_deref(), Some("Hinekora's Lock"));
        assert_eq!(slots[21].name.as_deref(), Some("Arcanist's Etcher"));
        assert_eq!(slots[22].name.as_deref(), Some("Armourer's Scrap"));
        assert_eq!(slots[23].name.as_deref(), Some("Blacksmith's Whetstone"));
        assert_eq!(slots[27].name.as_deref(), Some("Glassblower's Bauble"));
        assert_eq!(slots[28].name.as_deref(), Some("Gemcutter's Prism"));
        assert_eq!(slots[32].name.as_deref(), Some("Scroll of Wisdom"));
        assert_eq!(slots[33].name.as_deref(), Some("Transmutation Shard"));
        assert_eq!(slots[34].name.as_deref(), Some("Regal Shard"));
        assert_eq!(slots[35].name.as_deref(), Some("Chance Shard"));
        assert_eq!(slots[36].name.as_deref(), Some("Artificer's Shard"));
        for slot in &slots[37..51] {
            assert!(slot.free && slot.name.is_none());
        }
        if tmpl_name == "stash-orbs.png" {
            assert_eq!(
                slots.iter().filter(|s| s.present).count(),
                0,
                "clean 1.0.1 template must have 0 false-positive present slots"
            );
        }
    }
}

fn build_synthetic_tab_frame(ui_dir: &Path, tmpl_name: &str) -> poe2_cv::ImageBgr {
    use poe2_cv::{ImageBgr, imread_gray};

    let tmpl = imread_gray(ui_dir.join(tmpl_name))
        .unwrap_or_else(|e| panic!("load {tmpl_name}: {e}"));
    let mut frame = ImageBgr::new(2560, 1440, [8, 8, 10]);
    for y in 0..tmpl.height {
        for x in 0..tmpl.width {
            let v = tmpl.get(x, y);
            frame.set(40 + x, 240 + y, [v, v, v]);
        }
    }
    frame
}

fn stamp_catalog_item_sized(
    frame: &mut poe2_cv::ImageBgr,
    catalog: &Catalog,
    cat_dir: &Path,
    item_name: &str,
    center: (f64, f64),
    slot_size: usize,
    ground_bgr: [u8; 3],
) {
    use poe2_cv::{imread_bgra, resize_bgra_area};

    let (center_x, center_y) = center;

    let item = catalog
        .items
        .iter()
        .find(|i| i.name_en == item_name)
        .unwrap_or_else(|| panic!("missing catalog item {item_name}"));
    let (bgra, _) = imread_bgra(cat_dir.join(&item.image)).expect("load item webp");
    let half = slot_size / 2;
    let bx = center_x.round() as usize - half;
    let by = center_y.round() as usize - half;
    for y in by..(by + slot_size) {
        for x in bx..(bx + slot_size) {
            frame.set(x, y, ground_bgr);
        }
    }
    let art_sz = slot_size.saturating_sub(8);
    let resized = resize_bgra_area(&bgra, art_sz, art_sz);
    let comp = resized.composite_over(ground_bgr);
    let ox = bx + (slot_size - art_sz) / 2;
    let oy = by + (slot_size - art_sz) / 2;
    for y in 0..art_sz {
        for x in 0..art_sz {
            frame.set(ox + x, oy + y, comp.get(x, y));
        }
    }
}

fn stamp_digits_sized(
    frame: &mut poe2_cv::ImageBgr,
    ui_dir: &Path,
    center_x: f64,
    center_y: f64,
    slot_size: usize,
    text: &str,
    bgr: [u8; 3],
) {
    use poe2_cv::{Interpolation, imread_gray, resize_gray};

    let half = slot_size / 2;
    let bx = center_x.round() as usize - half;
    let by = center_y.round() as usize - half;
    let mut cur_x = bx + 5;
    let y0 = by + 5;
    for ch in text.chars() {
        let tmpl = imread_gray(ui_dir.join("stack-digits").join(format!("{ch}.png")))
            .expect("load digit template");
        let w = if ch == '1' { 6 } else { 9 };
        let h = 15usize;
        let scaled = resize_gray(&tmpl, w, h, Interpolation::Area);
        for y in 0..h {
            for x in 0..w {
                if scaled.get(x, y) >= 120 {
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            let px = (cur_x + x) as i32 + dx;
                            let py = (y0 + y) as i32 + dy;
                            if px >= 0 && py >= 0 {
                                frame.set(px as usize, py as usize, [12, 12, 16]);
                            }
                        }
                    }
                }
            }
        }
        for y in 0..h {
            for x in 0..w {
                if scaled.get(x, y) >= 120 {
                    frame.set(cur_x + x, y0 + y, bgr);
                }
            }
        }
        cur_x += w + 1;
    }
}

#[test]
fn all_active_stash_tab_slots_resolve_in_catalog_with_icons() {
    let data = repo_data_dir();
    let cat_dir = data.join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog.json");
    let by_name: std::collections::HashMap<&str, &str> = catalog
        .items
        .iter()
        .map(|i| (i.name_en.as_str(), i.image.as_str()))
        .collect();

    // Verify all PoE2 1.0.1 additions are present in catalog.json with on-disk icons
    for required in [
        "Essence of the Sanguar",
        "Bloodbound Essence",
        "Bat Idol",
        "Soul Core of Vizoma",
        "Innocence's Ambition",
        "Sin's Lament",
    ] {
        let img = by_name
            .get(required)
            .unwrap_or_else(|| panic!("PoE2 1.0.1 catalog missing '{required}'"));
        assert!(
            cat_dir.join(img).is_file(),
            "missing icon file for '{required}': {img}"
        );
    }

    let raw = std::fs::read_to_string(data.join("ui/stash-tabs.json")).expect("read stash-tabs");
    let json: serde_json::Value = serde_json::from_str(&raw).expect("parse stash-tabs.json");
    let tabs = json["tabs"].as_array().expect("tabs array");
    for tab in tabs {
        let kind = tab["kind"].as_str().unwrap_or("");
        for (idx, slot) in tab["slots"].as_array().unwrap().iter().enumerate() {
            let Some(name) = slot.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            // Skip retired pre-1.0 left-gutter Ritual placeholders (x=59.0)
            let x = slot["x"].as_f64().unwrap_or(0.0);
            if kind == "Ritual" && x <= 60.0 {
                continue;
            }
            let img = by_name.get(name).unwrap_or_else(|| {
                panic!("stash-tabs.json tab '{kind}' slot #{idx} ('{name}') missing from catalog.json")
            });
            assert!(
                cat_dir.join(img).is_file(),
                "stash-tabs.json tab '{kind}' slot #{idx} ('{name}') missing icon '{img}'"
            );
        }
    }
}

#[test]
fn poe2_1_0_1_essence_tab_corrupted_column_parity() {
    use poe2_core::stash::StashIdentifier;

    let data = repo_data_dir();
    let ui = data.join("ui");
    let cat_dir = data.join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog");
    let reader = StashTabReader::load(&ui).expect("load StashTabReader");
    let mut id = StashIdentifier::new(&catalog, &cat_dir);

    let mut frame = build_synthetic_tab_frame(&ui, "stash-essence.png");
    let ground = [60, 16, 16];
    let cases: &[(usize, &str, f64, f64, u32)] = &[
        (76, "Essence of Hysteria", 411.0, 712.5, 5),
        (77, "Essence of Horror", 482.0, 712.5, 4),
        (78, "Essence of Delirium", 411.0, 793.5, 4),
        (79, "Essence of Insanity", 482.0, 793.5, 2),
        (80, "Essence of the Abyss", 411.0, 874.5, 2),
        (81, "Essence of the Breach", 482.0, 874.5, 10),
        (82, "Essence of the Sanguar", 411.0, 955.5, 3),
        (83, "Bloodbound Essence", 482.0, 955.5, 2),
    ];

    for &(_, name, cx, cy, qty) in cases {
        stamp_catalog_item_sized(&mut frame, &catalog, &cat_dir, name, (cx, cy), 64, ground);
        stamp_digits_sized(&mut frame, &ui, cx, cy, 64, &qty.to_string(), [240, 240, 240]);
    }

    let win = reader.locate(&frame).expect("locate Essence tab");
    assert_eq!(win.kind, "Essence");
    let slots = reader.read(&frame, &win);
    assert_eq!(slots.len(), 84, "PoE2 1.0.1 Essence tab must have 84 slots");

    for &(idx, expected_name, _, _, expected_qty) in cases {
        let sl = &slots[idx];
        assert!(sl.present, "Essence slot #{idx} ({expected_name}) must be present");
        assert_eq!(sl.name.as_deref(), Some(expected_name));
        assert_eq!(
            sl.stack_count,
            Some(expected_qty),
            "Essence slot #{idx} ({expected_name}) stack count mismatch"
        );
        let verified = id.verify_or_identify(&frame, &win.kind, sl, &[]);
        assert_eq!(
            verified.as_deref(),
            Some(expected_name),
            "Essence slot #{idx} ({expected_name}) icon verification failed"
        );
    }
}

#[test]
fn poe2_1_0_1_socketable_idole_row2_parity() {
    use poe2_core::stash::StashIdentifier;

    let data = repo_data_dir();
    let ui = data.join("ui");
    let cat_dir = data.join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog");
    let reader = StashTabReader::load(&ui).expect("load StashTabReader");
    let mut id = StashIdentifier::new(&catalog, &cat_dir);

    let mut frame = build_synthetic_tab_frame(&ui, "stash-socketable4.png");
    // Illuminate the Idols subtab warm-gold border (`active: x=498, y=235, 54x6`)
    for y in 235..241 {
        for x in 498..552 {
            frame.set(x, y, [40, 140, 220]);
        }
    }

    let ground = [60, 16, 16];
    let cases: &[(usize, &str, f64, f64, u32)] = &[
        (8, "Stag Idol", 174.5, 443.5, 2),
        (11, "Panther Idol", 444.5, 443.5, 2),
        (14, "Bat Idol", 714.5, 443.5, 1),
    ];
    for &(_, name, cx, cy, qty) in cases {
        stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, name, cx, cy, ground);
        if qty > 1 {
            stamp_digits_into_slot(&mut frame, &ui, cx, cy, &qty.to_string(), [240, 240, 240]);
        }
    }

    let win = reader.locate(&frame).expect("locate Socketable Idole tab");
    assert_eq!(win.kind, "Socketable Idole");
    let slots = reader.read(&frame, &win);
    assert_eq!(slots.len(), 32, "PoE2 1.0.1 Socketable Idole tab must have 32 slots");

    for &(idx, expected_name, _, _, expected_qty) in cases {
        let sl = &slots[idx];
        assert!(sl.present, "Idole slot #{idx} ({expected_name}) must be present");
        assert_eq!(sl.name.as_deref(), Some(expected_name));
        assert_eq!(sl.stack_count, Some(expected_qty));
        let verified = id.verify_or_identify(&frame, &win.kind, sl, &[]);
        assert_eq!(verified.as_deref(), Some(expected_name));
    }
}

#[test]
fn poe2_1_0_1_expedition_top_row_parity() {
    use poe2_core::stash::StashIdentifier;

    let data = repo_data_dir();
    let ui = data.join("ui");
    let cat_dir = data.join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog");
    let reader = StashTabReader::load(&ui).expect("load StashTabReader");
    let mut id = StashIdentifier::new(&catalog, &cat_dir);

    let mut frame = build_synthetic_tab_frame(&ui, "stash-expedition.png");
    let ground = [60, 16, 16];
    let cases: &[(usize, &str, f64, f64, u32)] = &[
        (0, "Expedition Logbook", 264.5, 274.5, 7),
        (3, "Uhtred's Saga", 534.5, 274.5, 1),
        (4, "Olroth's Saga", 624.5, 274.5, 3),
        (5, "Verisium", 309.5, 571.5, 6029),
    ];
    for &(_, name, cx, cy, qty) in cases {
        stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, name, cx, cy, ground);
        if qty > 1 {
            let color = if qty >= 5000 { [105, 195, 240] } else { [240, 240, 240] };
            stamp_digits_into_slot(&mut frame, &ui, cx, cy, &qty.to_string(), color);
        }
    }

    let win = reader.locate(&frame).expect("locate Expedition tab");
    assert_eq!(win.kind, "Expedition");
    let slots = reader.read(&frame, &win);
    for &(idx, expected_name, _, _, expected_qty) in cases {
        let sl = &slots[idx];
        assert!(sl.present, "Expedition slot #{idx} ({expected_name}) must be present");
        assert_eq!(sl.name.as_deref(), Some(expected_name));
        assert_eq!(sl.stack_count, Some(expected_qty));
        let verified = id.verify_or_identify(&frame, &win.kind, sl, &[]);
        assert_eq!(verified.as_deref(), Some(expected_name));
    }
}

#[test]
fn dark_bottom_centered_item_is_never_marked_covered_while_tooltip_corner_still_is() {
    let data = repo_data_dir();
    let ui = data.join("ui");
    let cat_dir = data.join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog");
    let reader = StashTabReader::load(&ui).expect("load StashTabReader");

    let mut frame = build_synthetic_orbs_frame(&ui);
    let ground = [60, 16, 16];
    // Establish usual ground median with 3 clean items
    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Divine Orb", 534.5, 329.5, ground);
    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Exalted Orb", 84.5, 509.5, ground);
    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Chaos Orb", 84.5, 599.5, ground);

    // Free slot #49 (606.5, 950.5): dark-bottomed centered artwork (e.g. Crystallised Corruption)
    // whose dark rim touches only the middle third of the bottom 6px strip while both outer corners
    // remain bright blue item ground.
    stamp_catalog_item_into_slot(
        &mut frame,
        &catalog,
        &cat_dir,
        "Crystallised Corruption",
        606.5,
        950.5,
        ground,
    );
    stamp_digits_into_slot(&mut frame, &ui, 606.5, 950.5, "4", [240, 240, 240]);
    let bx49 = 607usize - 35;
    let by49 = 951usize - 35;
    for y in (by49 + 58)..(by49 + 65) {
        for x in (bx49 + 25)..(bx49 + 45) {
            frame.set(x, y, [8, 8, 8]);
        }
    }

    // Free slot #48 (525.5, 950.5): actual tooltip covering the left half of the bottom strip
    stamp_catalog_item_into_slot(&mut frame, &catalog, &cat_dir, "Architect's Orb", 525.5, 950.5, ground);
    let bx48 = 526usize - 35;
    let by48 = 951usize - 35;
    for y in (by48 + 56)..(by48 + 65) {
        for x in (bx48 + 5)..(bx48 + 42) {
            frame.set(x, y, [6, 6, 6]);
        }
    }

    let win = reader.locate(&frame).expect("locate Orbs tab");
    let slots = reader.read(&frame, &win);
    assert!(slots[49].present);
    assert!(
        !slots[49].covered,
        "centered dark artwork with bright left/right ground corners must not be marked covered"
    );
    assert_eq!(slots[49].stack_count, Some(4));

    assert!(slots[48].present);
    assert!(
        slots[48].covered,
        "a tooltip darkening an outer corner of the bottom strip must still be marked covered"
    );
}
