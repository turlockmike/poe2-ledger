#!/usr/bin/env python3
"""Generate compact `data/items/filter-db.json` for poe2-ledger's Item Filter Overlay
from a PoE2 SQLite database (`base_items` + `mod_tiers`).

Exports:
  - All live equippable base items (name, itemClass, modGroup, armour/evasion/energyShield/ward flags)
  - All normal Prefix/Suffix mod tiers per `modGroup` (affix name, display_tier, tags, parsed stat templates & min/max roll bounds)
"""

from __future__ import annotations

import argparse
import json
import re
import sqlite3
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SQLITE = Path(r"C:\workspace\poe2brain\data\poe2_0.5.5.sqlite")
DEFAULT_OUT = REPO_ROOT / "data" / "items" / "filter-db.json"

# Match PoE2 stat range tokens like "(41-45)", "(13.1-18)", or standalone numbers like "35" / "15" / "-30"
NUM_RANGE_RE = re.compile(r"\(\s*(-?\d+(?:\.\d+)?)\s*[-–]\s*(-?\d+(?:\.\d+)?)\s*\)|(?<![A-Za-z])(-?\d+(?:\.\d+)?)(?![A-Za-z])")

KEEP_TAGS = {
    "resistance",
    "elemental_resistance",
    "fire_resistance",
    "cold_resistance",
    "lightning_resistance",
    "chaos_resistance",
    "defences",
    "energy_shield",
    "armour",
    "evasion",
    "ward",
    "life",
    "mana",
    "flat_life_regen",
    "attribute",
    "speed",
    "critical",
    "caster",
    "attack",
    "damage",
    "physical_damage",
    "elemental_damage",
    "fire",
    "cold",
    "lightning",
    "chaos",
    "minion",
    "gem",
    "drop",
    "spirit",
    "ailment",
    "bleed",
    "flask",
}


def normalize_stat_line(line: str) -> dict:
    """Convert a stat line like `+(41-45)% to Fire Resistance` into a normalized template
    `+#% to fire resistance` plus `ranges: [[41.0, 45.0]]`.
    """
    ranges: list[list[float]] = []

    def repl(m: re.Match) -> str:
        if m.group(1) is not None and m.group(2) is not None:
            lo = float(m.group(1))
            hi = float(m.group(2))
            if lo > hi:
                lo, hi = hi, lo
            ranges.append([lo, hi])
        else:
            val = float(m.group(3))
            ranges.append([val, val])
        return "#"

    tpl = NUM_RANGE_RE.sub(repl, line.strip())
    tpl = re.sub(r"\s+", " ", tpl).strip().lower()
    return {"tpl": tpl, "r": ranges}


def infer_defenses(tags: list[str], props: dict) -> tuple[bool, bool, bool, bool]:
    tag_set = set(tags)
    ar = "armour" in props or any(t in tag_set for t in ("str_armour", "str_dex_armour", "str_int_armour", "str_dex_int_armour"))
    ev = "evasion" in props or any(t in tag_set for t in ("dex_armour", "str_dex_armour", "dex_int_armour", "str_dex_int_armour"))
    es = "energy_shield" in props or any(t in tag_set for t in ("int_armour", "str_int_armour", "dex_int_armour", "str_dex_int_armour"))
    wd = "ward" in props
    return ar, ev, es, wd


def map_mod_group(item_class: str, ar: bool, ev: bool, es: bool, valid_groups: set[str]) -> str | None:
    def suffix() -> str:
        parts = []
        if ar:
            parts.append("str")
        if ev:
            parts.append("dex")
        if es:
            parts.append("int")
        return "_".join(parts)

    armour_map = {
        "Helmet": "Helmets",
        "Body Armour": "Body_Armours",
        "Boots": "Boots",
        "Gloves": "Gloves",
        "Shield": "Shields",
    }
    if item_class in armour_map:
        s = suffix()
        cand = f"{armour_map[item_class]}_{s}" if s else ""
        if cand in valid_groups:
            return cand
        for fallback in ("int", "str", "dex", "str_int", "dex_int", "str_dex"):
            c = f"{armour_map[item_class]}_{fallback}"
            if c in valid_groups:
                return c
        return None

    direct = {
        "Ring": "Rings",
        "Amulet": "Amulets",
        "Belt": "Belts",
        "Focus": "Foci",
        "Buckler": "Bucklers",
        "Quiver": "Quivers",
        "Wand": "Wands",
        "Bow": "Bows",
        "Crossbow": "Crossbows",
        "Warstaff": "Quarterstaves",
        "Quarterstaff": "Quarterstaves",
        "Staff": "Staves",
        "Sceptre": "Sceptres",
        "Spear": "Spears",
        "Talisman": "Talismans",
        "Flail": "Flails",
        "Dagger": "Daggers",
        "Claw": "Claws",
        "Trap": "Traps",
        "One Hand Mace": "One_Hand_Maces",
        "Two Hand Mace": "Two_Hand_Maces",
        "One Hand Sword": "One_Hand_Swords",
        "Two Hand Sword": "Two_Hand_Swords",
        "One Hand Axe": "One_Hand_Axes",
        "Two Hand Axe": "Two_Hand_Axes",
        "Life Flask": "Life_Flasks",
        "Mana Flask": "Mana_Flasks",
        "Utility Flask": "Charms",
        "Charm": "Charms",
        "Jewel": "Sapphire",
    }
    g = direct.get(item_class)
    if g and g in valid_groups:
        return g
    return None


def build_db(sqlite_path: Path, out_path: Path) -> None:
    db = sqlite3.connect(str(sqlite_path))
    cur = db.cursor()

    # Load all normal prefix/suffix mod tiers grouped by base_group_slug
    mod_groups: dict[str, list[dict]] = {}
    rows = cur.execute(
        """
        SELECT base_group_slug, affix_side, affix_name, display_tier, mod_tags_json, stat_text
        FROM mod_tiers
        WHERE source_pool = 'normal'
          AND affix_side IN ('prefix', 'suffix')
          AND display_tier IS NOT NULL
          AND stat_text IS NOT NULL
          AND trim(stat_text) != ''
        ORDER BY base_group_slug, affix_side, display_tier, affix_name
        """
    ).fetchall()

    seen_per_group: dict[str, set[tuple]] = {}
    for slug, side, name, tier, tags_raw, stat_text in rows:
        if slug.endswith("_Tablet") or slug.endswith("_Relic") or slug.startswith("Waystones"):
            continue
        raw_tags = json.loads(tags_raw or "[]")
        tags = sorted({t for t in raw_tags if t in KEEP_TAGS})
        # Also detect spirit/rarity/movement speed/gem tags from stat_text if missing
        low_stat = stat_text.lower()
        if "to spirit" in low_stat and "spirit" not in tags:
            tags.append("spirit")
        if "movement speed" in low_stat and "speed" not in tags:
            tags.append("speed")
        if "rarity of items found" in low_stat and "drop" not in tags:
            tags.append("drop")
        if "to level of all" in low_stat and "gem" not in tags:
            tags.append("gem")
        if ("energy shield" in low_stat or "armour" in low_stat or "evasion" in low_stat) and "defences" not in tags:
            if "reduced" not in low_stat:
                tags.append("defences")

        lines = [normalize_stat_line(ln) for ln in stat_text.splitlines() if ln.strip()]
        if not lines:
            continue
        dedup_key = (side, name, int(tier), tuple((l["tpl"], tuple(tuple(x) for x in l["r"])) for l in lines))
        s = seen_per_group.setdefault(slug, set())
        if dedup_key in s:
            continue
        s.add(dedup_key)
        mod_groups.setdefault(slug, []).append(
            {
                "s": "P" if side == "prefix" else "S",
                "n": name,
                "t": int(tier),
                "g": tags,
                "l": lines,
            }
        )

    valid_groups = set(mod_groups.keys())

    # Export all live equippable base items
    bases: list[dict] = []
    seen_bases: set[str] = set()
    base_rows = cur.execute(
        """
        SELECT name, item_class, drop_level, tags_json, properties_json
        FROM base_items
        WHERE is_live_poe2 = 1
        ORDER BY item_class, drop_level, name
        """
    ).fetchall()

    for name, item_class, drop_level, tags_raw, props_raw in base_rows:
        if not name or name in seen_bases:
            continue
        tags = json.loads(tags_raw or "[]")
        props = json.loads(props_raw or "{}")
        ar, ev, es, wd = infer_defenses(tags, props)
        mod_group = map_mod_group(item_class, ar, ev, es, valid_groups)
        # Special case: Jewels have distinct base names matching their mod group
        if item_class == "Jewel":
            for jg in ("Ruby", "Emerald", "Sapphire", "Diamond", "Time-Lost_Ruby", "Time-Lost_Emerald", "Time-Lost_Sapphire", "Time-Lost_Diamond"):
                if jg.replace("_", " ").lower() in name.lower():
                    mod_group = jg
                    break
        if not mod_group:
            continue
        seen_bases.add(name)
        entry = {
            "n": name,
            "c": item_class,
            "m": mod_group,
        }
        if ar:
            entry["ar"] = True
        if ev:
            entry["ev"] = True
        if es:
            entry["es"] = True
        if wd:
            entry["wd"] = True
        if drop_level:
            entry["dl"] = int(drop_level)
        bases.append(entry)

    payload = {
        "schemaVersion": 1,
        "patch": "0.5.5",
        "bases": bases,
        "modGroups": mod_groups,
    }
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(payload, separators=(",", ":")), encoding="utf-8")
    size_kb = out_path.stat().st_size / 1024.0
    total_mods = sum(len(v) for v in mod_groups.values())
    print(f"Wrote {out_path} ({size_kb:.1f} KB): {len(bases)} bases, {len(mod_groups)} modGroups, {total_mods} normal mod tiers")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--sqlite", type=Path, default=DEFAULT_SQLITE)
    p.add_argument("--out", type=Path, default=DEFAULT_OUT)
    args = p.parse_args()
    build_db(args.sqlite, args.out)
