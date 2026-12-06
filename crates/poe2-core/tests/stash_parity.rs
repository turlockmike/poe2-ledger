use poe2_core::models::{AppearanceModel, Catalog};
use poe2_core::occluder::{InventoryPanel, NumberGlyphs, OccluderDetector};
use poe2_core::recognizer::{FavoursLocator, OmenGroups, RarityCorners, SelectionDetector};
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

    let model = AppearanceModel::load(cat_dir.join("recognition-model.json"))
        .expect("load recognition-model.json");
    assert_eq!(model.catalog_version, catalog.version);
    assert!(!model.prototypes.is_empty());

    let stash = StashTabReader::load(&ui).expect("load stash-tabs.json + templates");
    assert_eq!(stash.tab_kinds().len(), 13);

    let _inv = InventoryPanel::load(&ui).expect("load inventory panel templates");
    let occ = OccluderDetector::load(&ui).expect("load occluder templates");
    assert_eq!(occ.header_count(), 7, "expected all 7 tooltip header templates loaded");
    let _glyphs = NumberGlyphs::load(&ui).expect("load number glyph templates");
    let _fav = FavoursLocator::load(&ui).expect("load favours locator");
    let _corners = RarityCorners::load(&ui).expect("load rarity corners");
    let _sel = SelectionDetector::load(&ui).expect("load selection detector");
    let _omens = OmenGroups::build(&catalog);
}

#[test]
fn binary_recognition_model_matches_json_and_catalog_images_exist() {
    let cat_dir = repo_data_dir().join("catalog");
    let catalog = Catalog::load(cat_dir.join("catalog.json")).expect("load catalog.json");
    for item in &catalog.items {
        let p = cat_dir.join(&item.image);
        assert!(p.is_file(), "missing catalog image {}", p.display());
    }

    let json_model =
        AppearanceModel::load_json(cat_dir.join("recognition-model.json")).expect("load json");
    let bin_path = cat_dir.join("recognition-model.bin");
    let bin_model = AppearanceModel::load_bin(&bin_path).expect("load bin");
    assert_eq!(bin_model.catalog_version, json_model.catalog_version);
    assert_eq!(bin_model.prototypes.len(), json_model.prototypes.len());

    let mut max_rel_err = 0.0f32;
    for (b, j) in bin_model.prototypes.iter().zip(&json_model.prototypes) {
        assert_eq!(b.catalog_id, j.catalog_id);
        assert_eq!(b.columns, j.columns);
        assert_eq!(b.rows, j.rows);
        for (bvec, jvec) in [(&b.gray, &j.gray), (&b.edge, &j.edge), (&b.color, &j.color)] {
            assert_eq!(bvec.len(), jvec.len());
            let scale = jvec
                .iter()
                .copied()
                .map(f32::abs)
                .fold(0.0f32, f32::max)
                .max(1.0);
            for (bv, jv) in bvec.iter().zip(jvec) {
                max_rel_err = max_rel_err.max((bv - jv).abs() / scale);
            }
        }
    }
    assert!(
        max_rel_err < 5e-5,
        "quantized binary model relative error {max_rel_err} exceeded 5e-5"
    );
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
