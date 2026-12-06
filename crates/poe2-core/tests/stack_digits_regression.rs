use poe2_core::stack_digits::StackDigitReader;
use poe2_cv::{ImageBgr, Rect, imread_bgr};
use std::path::{Path, PathBuf};

fn repo_data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("data")
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("stack-digits")
}

#[test]
fn reads_real_poe2_currency_and_ritual_stack_counts() {
    let reader = StackDigitReader::load(repo_data_dir().join("ui").join("stack-digits"))
        .expect("load stack-digit templates");
    let dir = fixtures_dir();

    // Real 70x70 1440p PoE2 slot crops covering every digit 0..9, diagonal-stroke digits
    // ('3', '5', '6') that break under 4-connectivity, 4-digit stacks ('1265', '3213'),
    // and bright white item art directly behind stack digits (Orb of Annulment '21').
    let cases: &[(&str, u32)] = &[
        ("orbs_divine_1265.png", 1265),
        ("orbs_gtrans_3213.png", 3213),
        ("orbs_annul_21.png", 21),
        ("orbs_chaos_54.png", 54),
        ("orbs_vaal_303.png", 303),
        ("orbs_alch_317.png", 317),
        ("orbs_whetstone_376.png", 376),
        ("orbs_gcp_123.png", 123),
        ("orbs_gexalt_83.png", 83),
        ("orbs_ljeweller_93.png", 93),
        ("orbs_ptrans_23.png", 23),
        ("orbs_exalt_37.png", 37),
        ("orbs_regal_479.png", 479),
        ("orbs_wisdom_162.png", 162),
        ("orbs_free_3.png", 3),
        ("ritual_dextral_erasure_5.png", 5),
        ("ritual_catalysing_35.png", 35),
        ("ritual_bartering_3.png", 3),
        ("ritual_refreshment_13.png", 13),
    ];

    for &(file, expected) in cases {
        let img = imread_bgr(dir.join(file)).unwrap_or_else(|e| panic!("load {file}: {e}"));
        let bounds = Rect::new(0, 0, img.width as i32, img.height as i32);
        let got = reader.read_slot(&img, bounds);
        assert_eq!(
            got,
            Some(expected),
            "stack digit mismatch for {file}: expected Some({expected}), got {got:?}"
        );
    }
}

#[test]
fn reads_standard_1440p_digits_inside_140px_large_slot() {
    let reader = StackDigitReader::load(repo_data_dir().join("ui").join("stack-digits"))
        .expect("load stack-digit templates");
    let small = imread_bgr(fixtures_dir().join("orbs_divine_1265.png")).expect("load divine crop");

    // Place the same 1440p corner digits into a 140x140 cell (like Breach/Expedition/Tablets).
    let mut big = ImageBgr::new(140, 140, [10, 10, 14]);
    for y in 0..small.height {
        for x in 0..small.width {
            let s_idx = (y * small.width + x) * 3;
            let d_idx = (y * big.width + x) * 3;
            big.data[d_idx..d_idx + 3].copy_from_slice(&small.data[s_idx..s_idx + 3]);
        }
    }

    let got = reader.read_slot(&big, Rect::new(0, 0, 140, 140));
    assert_eq!(got, Some(1265));
}

#[test]
fn rejects_empty_slots_and_art_slivers_without_phantom_counts() {
    let reader = StackDigitReader::load(repo_data_dir().join("ui").join("stack-digits"))
        .expect("load stack-digit templates");

    // Dark empty slot -> None
    let empty = ImageBgr::new(70, 70, [12, 12, 18]);
    assert_eq!(reader.read_slot(&empty, Rect::new(0, 0, 70, 70)), None);

    // Thin vertical bright art sliver (2x14 pure white bar, not a '1' serif/base) -> None
    let mut sliver = ImageBgr::new(70, 70, [12, 12, 18]);
    for y in 8..22 {
        for x in 10..12 {
            let idx = (y * sliver.width + x) * 3;
            sliver.data[idx..idx + 3].copy_from_slice(&[240, 240, 240]);
        }
    }
    assert_eq!(reader.read_slot(&sliver, Rect::new(0, 0, 70, 70)), None);
}
