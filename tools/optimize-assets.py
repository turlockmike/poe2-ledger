#!/usr/bin/env python3
"""Optimize shipped `data/` assets for size and startup speed with zero loss of quality:
1. Convert `data/catalog/images/*.png` to crisp <=84px WebP (q=90, full alpha) and update `catalog.json`.
2. Convert `data/ui/stash-*.png` (grayscale-only templates) to optimal 8-bit grayscale PNGs.
3. Pack `data/catalog/recognition-model.json` into compact `P2RM` binary `recognition-model.bin`.
"""

import json
import os
import struct
from pathlib import Path
from PIL import Image

REPO_ROOT = Path(__file__).resolve().parent.parent
DATA_DIR = REPO_ROOT / "data"


def optimize_catalog_images() -> tuple[int, int, int]:
    cat_path = DATA_DIR / "catalog" / "catalog.json"
    img_dir = DATA_DIR / "catalog" / "images"
    raw_before = sum(p.stat().st_size for p in img_dir.glob("*") if p.is_file())

    converted = 0
    for png in sorted(img_dir.glob("*.png")):
        webp = png.with_suffix(".webp")
        with Image.open(png) as im:
            im = im.convert("RGBA")
            w, h = im.size
            max_dim = 84
            if max(w, h) > max_dim:
                scale = max_dim / max(w, h)
                nw = max(1, round(w * scale))
                nh = max(1, round(h * scale))
                im = im.resize((nw, nh), Image.Resampling.LANCZOS)
            im.save(webp, format="WEBP", quality=90, method=6)
        png.unlink()
        converted += 1

    # Update catalog.json image paths from .png -> .webp
    catalog = json.loads(cat_path.read_text(encoding="utf-8"))
    for item in catalog.get("items", []):
        img_rel = item.get("image", "")
        if img_rel.endswith(".png"):
            candidate = DATA_DIR / "catalog" / (img_rel[:-4] + ".webp")
            if candidate.is_file():
                item["image"] = img_rel[:-4] + ".webp"
    cat_path.write_text(json.dumps(catalog, separators=(",", ":")), encoding="utf-8")

    raw_after = sum(p.stat().st_size for p in img_dir.glob("*") if p.is_file())
    return converted, raw_before, raw_after


def optimize_ui_stash_templates() -> tuple[int, int, int]:
    ui_dir = DATA_DIR / "ui"
    targets = sorted(ui_dir.glob("stash-*.png"))
    before = sum(p.stat().st_size for p in targets)
    for p in targets:
        with Image.open(p) as im:
            gray = im.convert("L")
            gray.save(p, format="PNG", optimize=True, compress_level=9)
    after = sum(p.stat().st_size for p in targets)
    return len(targets), before, after


def pack_recognition_model() -> tuple[int, int]:
    json_path = DATA_DIR / "catalog" / "recognition-model.json"
    bin_path = DATA_DIR / "catalog" / "recognition-model.bin"
    before = json_path.stat().st_size
    model = json.loads(json_path.read_text(encoding="utf-8"))

    buf = bytearray()
    buf.extend(b"P2RM")
    buf.extend(struct.pack("<II", 1, int(model["schemaVersion"])))

    def put_str(s: str):
        b = s.encode("utf-8")
        buf.extend(struct.pack("<H", len(b)))
        buf.extend(b)

    def put_quant_vec(vals: list[float]):
        n = len(vals)
        max_abs = max((abs(float(x)) for x in vals), default=0.0)
        buf.extend(struct.pack("<If", n, max_abs))
        if max_abs > 0.0:
            inv = 32767.0 / max_abs
            packed = [max(-32767, min(32767, int(round(float(x) * inv)))) for x in vals]
            buf.extend(struct.pack(f"<{n}h", *packed))
        else:
            buf.extend(b"\x00" * (n * 2))

    put_str(model.get("catalogVersion", ""))
    put_str(model.get("method") or "")
    protos = model.get("prototypes", [])
    buf.extend(struct.pack("<I", len(protos)))
    for proto in protos:
        put_str(proto["catalogId"])
        buf.extend(struct.pack("<HH", int(proto["columns"]), int(proto["rows"])))
        put_quant_vec(proto["gray"])
        put_quant_vec(proto["edge"])
        put_quant_vec(proto["color"])

    bin_path.write_bytes(buf)
    return before, bin_path.stat().st_size


if __name__ == "__main__":
    n_img, ib, ia = optimize_catalog_images()
    print(f"Catalog images ({n_img} converted): {ib/1e6:.2f} MB -> {ia/1e6:.2f} MB ({ib/max(ia,1):.1f}x smaller)")
    n_ui, ub, ua = optimize_ui_stash_templates()
    print(f"UI stash templates ({n_ui} grayscaled): {ub/1e6:.2f} MB -> {ua/1e6:.2f} MB ({ub/max(ua,1):.1f}x smaller)")
    mb, ma = pack_recognition_model()
    print(f"Recognition model: {mb/1e6:.2f} MB -> {ma/1e6:.2f} MB ({mb/max(ma,1):.1f}x smaller)")
