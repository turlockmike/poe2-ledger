//! Every drawing step of the example frames, compared with `scene_snapshots.txt`.
//!
//! A difference means something moved, changed colour or reads differently on screen. If that is
//! intended, run the test with `UPDATE_SNAPSHOTS=1` and review the diff of the text file.

use super::scenes;
use crate::overlay::canvas::{Color, DrawOp, Font, HudRect, Icon, IconSource};
use crate::overlay::scene::layout_scene;
use std::fmt::Write;

/// Has every icon, or none.
struct TestIcons(bool);

impl IconSource for TestIcons {
    fn divine(&self) -> Option<Icon> {
        self.0.then_some(Icon::DivineOrb)
    }

    fn find(&mut self, name: &str) -> Option<Icon> {
        self.0.then(|| Icon::Named(name.to_lowercase()))
    }
}

fn number(v: f32) -> String {
    let text = format!("{v:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn area(r: &HudRect) -> String {
    let [l, t, r, b] = [r.left, r.top, r.right, r.bottom].map(number);
    format!("({l}, {t})-({r}, {b})")
}

fn color(c: &Color) -> String {
    let [r, g, b] = [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}/{}", number(c.a))
}

fn line(op: &DrawOp) -> String {
    match op {
        DrawOp::Fill { rect, color: c } => format!("fill {} {}", area(rect), color(c)),
        DrawOp::Stroke {
            rect,
            width,
            color: c,
        } => format!("stroke {} {} w{}", area(rect), color(c), number(*width)),
        DrawOp::FillRound { shape, color: c } => {
            let radius = number(shape.radius);
            format!("fill {} r{radius} {}", area(&shape.rect), color(c))
        }
        DrawOp::StrokeRound {
            shape,
            width,
            color: c,
        } => {
            let (radius, width) = (number(shape.radius), number(*width));
            format!(
                "stroke {} r{radius} {} w{width}",
                area(&shape.rect),
                color(c)
            )
        }
        DrawOp::Vignette {
            rect,
            center,
            radius,
        } => {
            let [x, y, rx, ry] = [center.0, center.1, radius.0, radius.1].map(number);
            format!("vignette {} at ({x}, {y}) r({rx}, {ry})", area(rect))
        }
        DrawOp::Text {
            text,
            font,
            rect,
            color: c,
            clip,
        } => {
            let kind = if *clip { "text" } else { "text unclipped" };
            format!("{kind} {} {} {font:?} {text:?}", area(rect), color(c))
        }
        DrawOp::OutlinedText {
            text,
            font,
            rect,
            color: c,
        } => format!(
            "text outlined {} {} {font:?} {text:?}",
            area(rect),
            color(c)
        ),
        DrawOp::Icon { icon, rect, alpha } => {
            format!("icon {} {icon:?} a{}", area(rect), number(*alpha))
        }
        DrawOp::Punch { rect } => format!("punch {}", area(rect)),
    }
}

#[test]
fn frames_match_the_snapshot() {
    let mut out = String::new();
    for (name, scene) in scenes::all() {
        for (icons, label) in [(true, "icons"), (false, "no icons")] {
            let (width, height) = (scene.screen.width as f32, scene.screen.height as f32);
            writeln!(out, "== {name} ({label})").unwrap();
            for op in layout_scene(&scene, width, height, &mut TestIcons(icons)) {
                writeln!(out, "{}", line(&op)).unwrap();
            }
        }
    }
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/overlay/tests/scene_snapshots.txt"
    );
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(path, &out).unwrap();
    }
    let expected = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    for (n, (want, got)) in expected.lines().zip(out.lines()).enumerate() {
        assert_eq!(want, got, "scene_snapshots.txt line {}", n + 1);
    }
    assert_eq!(expected.lines().count(), out.lines().count());
}

/// The painter only prepares the fonts in [`Font::FIXED`].
#[test]
fn every_font_in_use_is_prepared() {
    for (name, scene) in scenes::all() {
        for op in layout_scene(&scene, 1920.0, 1080.0, &mut TestIcons(true)) {
            if let DrawOp::Text { font, .. } | DrawOp::OutlinedText { font, .. } = op {
                let sized = matches!(font, Font::Label { .. } | Font::FilterBadge { .. });
                assert!(sized || Font::FIXED.contains(&font), "{name}: {font:?}");
            }
        }
    }
}
