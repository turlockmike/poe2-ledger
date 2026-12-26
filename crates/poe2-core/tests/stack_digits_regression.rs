#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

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

fn load_digit_template(ch: char) -> poe2_cv::ImageGray {
    let path = repo_data_dir()
        .join("ui")
        .join("stack-digits")
        .join(format!("{ch}.png"));
    poe2_cv::imread_gray(path).expect("load digit template")
}

fn paint_digit_into(
    img: &mut ImageBgr,
    ch: char,
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    bgr: [u8; 3],
) {
    let tmpl = load_digit_template(ch);
    let scaled = poe2_cv::resize_gray(&tmpl, w, h, poe2_cv::Interpolation::Area);
    for y in 0..h {
        for x in 0..w {
            if scaled.get(x, y) >= 120 && x0 + x < img.width && y0 + y < img.height {
                img.set(x0 + x, y0 + y, bgr);
            }
        }
    }
}

#[test]
fn splits_touching_multi_digit_components_via_split_wide_glyph() {
    let reader = StackDigitReader::load(repo_data_dir().join("ui").join("stack-digits"))
        .expect("load stack-digit templates");

    // Render touching multi-digit stacks (`10`, `20`, `100`) with a 1px horizontal bridge
    // between adjacent digits so 8-connectivity merges them into a single wide component that
    // `split_wide_glyph` must separate cleanly.
    for (text, expected) in [("10", 10u32), ("20", 20u32), ("100", 100u32)] {
        let mut cell = ImageBgr::new(92, 92, [14, 14, 20]);
        let dw = 11usize;
        let dh = 19usize;
        let y0 = 7usize;
        let mut cur_x = 8usize;
        let mut prev_right: Option<usize> = None;
        for ch in text.chars() {
            let w = if ch == '1' { 8 } else { dw };
            paint_digit_into(&mut cell, ch, cur_x, y0, w, dh, [242, 242, 242]);
            if let Some(gap_x) = prev_right {
                // Force a 1px touching pixel bridge in the 1px inter-glyph seam so all digits
                // merge into a single 8-connected component with a 1px vertical valley.
                let bridge_y = y0 + dh / 2;
                cell.set(gap_x, bridge_y, [242, 242, 242]);
            }
            prev_right = Some(cur_x + w);
            cur_x += w + 1;
        }

        let got = reader.read_slot(&cell, Rect::new(0, 0, 92, 92));
        assert_eq!(
            got,
            Some(expected),
            "expected touching component '{text}' to decode as Some({expected}), got {got:?}"
        );
    }
}

#[test]
fn reads_gold_5000_plus_stack_counts() {
    let reader = StackDigitReader::load(repo_data_dir().join("ui").join("stack-digits"))
        .expect("load stack-digit templates");

    // PoE2 renders 5000+ currency stacks in bright stack-gold (R=240, G=195, B=105 -> BGR [105, 195, 240]).
    let gold_bgr = [105, 195, 240];
    for (text, expected) in [("5000", 5000u32), ("12500", 12500u32)] {
        let mut cell = ImageBgr::new(92, 92, [18, 16, 22]);
        let mut cur_x = 8usize;
        for ch in text.chars() {
            let w = if ch == '1' { 8 } else { 11 };
            paint_digit_into(&mut cell, ch, cur_x, 7, w, 19, gold_bgr);
            cur_x += w + 2;
        }
        let got = reader.read_slot(&cell, Rect::new(0, 0, 92, 92));
        assert_eq!(
            got,
            Some(expected),
            "expected gold stack count '{text}' to decode as Some({expected}), got {got:?}"
        );
    }
}

#[test]
fn recovers_from_capline_poisoning_highlight_left_of_digits() {
    let reader = StackDigitReader::load(repo_data_dir().join("ui").join("stack-digits"))
        .expect("load stack-digit templates");

    let mut cell = ImageBgr::new(92, 92, [14, 14, 20]);

    // Paint a bright specular non-digit block to the left of the stack count, shifted downward
    // so its capline/baseline differs by > max_top_diff from the real digits.
    // In read_region coordinates (offset by +4, +4): rx = 1..8, ry = 10..28 (y <= max_top 14,
    // height = 18 >= min_h 13, x <= max_left 26).
    for y in 14..32 {
        for x in 5..12 {
            // Checker/diamond blob that does not match any digit template
            if (x + y) % 2 == 0 || y == 14 || y == 31 || x == 5 || x == 11 {
                cell.set(x, y, [245, 245, 245]);
            }
        }
    }

    // Paint real digits "42" cleanly to the right (rx = 14 <= max_left 26, ry = 2).
    paint_digit_into(&mut cell, '4', 18, 6, 11, 19, [242, 242, 242]);
    paint_digit_into(&mut cell, '2', 31, 6, 11, 19, [242, 242, 242]);

    let got = reader.read_slot(&cell, Rect::new(0, 0, 92, 92));
    assert_eq!(
        got,
        Some(42),
        "reader must retry after a capline-poisoning left highlight and decode 42, got {got:?}"
    );
}

#[test]
fn reads_narrow_descender_five_in_70px_currency_slots() {
    let reader = StackDigitReader::load(repo_data_dir().join("ui").join("stack-digits"))
        .expect("load stack-digit templates");

    // In 70x70 1440p Currency cells, PoE2's Fontin '5' can measure 6x15 (aspect = 0.40 <= 0.44),
    // which must decode as '5' rather than being rejected by the narrow-'1'-only branch.
    for (text, expected) in [("50", 50u32), ("125", 125u32), ("3665", 3665u32)] {
        let mut cell = ImageBgr::new(70, 70, [14, 14, 20]);
        let mut cur_x = 8usize;
        for ch in text.chars() {
            let (w, h, y0) = match ch {
                '1' => (5, 13, 7),
                '5' => (6, 15, 7),
                '3' => (8, 15, 7),
                '6' => (9, 15, 5),
                _ => (9, 13, 7),
            };
            paint_digit_into(&mut cell, ch, cur_x, y0, w, h, [242, 242, 242]);
            cur_x += w + 2;
        }
        let got = reader.read_slot(&cell, Rect::new(0, 0, 70, 70));
        assert_eq!(
            got,
            Some(expected),
            "expected narrow-'5' stack '{text}' to decode as Some({expected}), got {got:?}"
        );
    }
}

#[test]
fn decodes_leading_digits_even_when_trailing_specular_art_exceeds_six_components() {
    let reader = StackDigitReader::load(repo_data_dir().join("ui").join("stack-digits"))
        .expect("load stack-digit templates");

    // 92px cell with real leading digits "42" followed by 6 trailing specular non-digit
    // art blobs at the exact same capline/baseline so `run.len() == 8 > 6`.
    let mut cell = ImageBgr::new(92, 92, [14, 14, 20]);
    paint_digit_into(&mut cell, '4', 6, 6, 10, 18, [242, 242, 242]);
    paint_digit_into(&mut cell, '2', 18, 6, 10, 18, [242, 242, 242]);

    // Paint 6 tight non-digit checker/sliver blobs to the right within `max_gap` (7px)
    // and matching capline/baseline (`y = 6..24`).
    for idx in 0..6 {
        let bx = 31 + idx * 7;
        for y in 6..24 {
            for dx in 0..4 {
                if bx + dx < 76 && ((bx + dx + y) % 2 == 0 || y == 6 || y == 23) {
                    cell.set(bx + dx, y, [242, 242, 242]);
                }
            }
        }
    }

    let got = reader.read_slot(&cell, Rect::new(0, 0, 92, 92));
    assert_eq!(
        got,
        Some(42),
        "trailing specular artwork pushing run.len() > 6 must not discard valid leading digits 42, got {got:?}"
    );
}

#[test]
fn rejects_implausible_seven_consecutive_valid_digits() {
    let reader = StackDigitReader::load(repo_data_dir().join("ui").join("stack-digits"))
        .expect("load stack-digit templates");

    // 7 consecutive real '1' digits in a wider synthetic region (>6 digits is impossible in PoE2)
    let mut region = ImageBgr::new(110, 40, [14, 14, 20]);
    let mut cur_x = 4usize;
    for _ in 0..7 {
        paint_digit_into(&mut region, '1', cur_x, 4, 8, 19, [242, 242, 242]);
        cur_x += 10;
    }

    let got = reader.read_region(&region, 1.0);
    assert_eq!(
        got, None,
        "implausible 7-digit consecutive run must be rejected, got {got:?}"
    );
}
