#!/usr/bin/env python3
"""Generate `data/items/filter-db.json`, the item filter's list of bases and mod tiers.

Reads the 1.0 mod database (`poe2db_1_0.json`, the file the craft solver uses) and
`data/base_items_1_0.json`, and keeps only what the item filter needs:
  - every equippable base: name, item class, mod group and which defences it has
  - every normal prefix and suffix tier per mod group: affix name, tier, tags and roll ranges

Mod groups without tiers in the mod database have no entry, so their mods are shown without a tier: traps,
diamonds, time-lost jewels, and the helmets, gloves and boots that need all three attributes (Grand Visage,
Grand Manchettes, Grand Cuisses). `only_known_mod_groups_have_no_tiers` keeps the list.

    python tools/build-filter-db.py --mods <path>/poe2db_1_0.json
"""

from __future__ import annotations

import argparse
import json
import re
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
BASES = REPO_ROOT / "data" / "base_items_1_0.json"
DEFAULT_OUT = REPO_ROOT / "data" / "items" / "filter-db.json"

# "(41—45)", "(13.1-18)", or a plain number such as "35" or "-30"
NUM_RANGE_RE = re.compile(
    r"\(\s*(-?\d+(?:\.\d+)?)\s*[-–—]\s*(-?\d+(?:\.\d+)?)\s*\)|(?<![A-Za-z])(-?\d+(?:\.\d+)?)(?![A-Za-z])"
)
# The mod database writes the lines of a hybrid mod without a separator: "... Energy Shield+(42—49) to ..."
LINE_BREAK_RE = re.compile(r"(?<=[a-z])(?=\+?\(|\+?\d)")

# The tags `ModCategory::matches_mod` in item_filter.rs looks at, plus a few for future categories.
KEEP_TAGS = {
    "resistance", "elemental_resistance", "fire_resistance", "cold_resistance",
    "lightning_resistance", "chaos_resistance", "defences", "energy_shield", "armour", "evasion",
    "ward", "life", "mana", "flat_life_regen", "attribute", "speed", "critical", "caster", "attack",
    "damage", "physical_damage", "elemental_damage", "fire", "cold", "lightning", "chaos", "minion",
    "gem", "drop", "spirit", "ailment", "bleed", "flask",
}  # fmt: skip

# Tags the mod database leaves out, by the words that show them.
TEXT_TAGS = {
    "to spirit": "spirit",
    "movement speed": "speed",
    "rarity of items found": "drop",
    "to level of all": "gem",
}

# Armour made with a rune has Ward. `base_items_1_0.json` does not list Ward; this comes from the previous
# game database, where every armour with these names had it and only one other base did. The filter
# uses it only when a tooltip shows no defence values.
WARD_BASE_PREFIXES = ("Runeforged ", "Runemastered ")

# Mod database slot -> mod group.
ARMOUR_SLOTS = {
    "Helmet": "Helmets",
    "Boots": "Boots",
    "Gloves": "Gloves",
    "Body Armour": "Body_Armours",
}
SLOT_GROUPS = {
    "Focus": "Foci",
    "Tower Shield": "Shields_str",
    "Targe": "Shields_str_dex",
    "Crest Shield": "Shields_str_int",
    "Buckler": "Bucklers",
    "Quiver": "Quivers",
    "Amulet": "Amulets",
    "Ring": "Rings",
    "Belt": "Belts",
    "Wand": "Wands",
    "Sceptre": "Sceptres",
    "Staff": "Staves",
    "Bow": "Bows",
    "Crossbow": "Crossbows",
    "One-Hand Sword": "One_Hand_Swords",
    "Two-Hand Sword": "Two_Hand_Swords",
    "Spear": "Spears",
    "Quarterstaff": "Quarterstaves",
    "One-Hand Mace": "One_Hand_Maces",
    "Two-Hand Mace": "Two_Hand_Maces",
    "One-Hand Axe": "One_Hand_Axes",
    "Two-Hand Axe": "Two_Hand_Axes",
    "Dagger": "Daggers",
    "Claw": "Claws",
    "Flail": "Flails",
    "Talisman": "Talismans",
    "Sapphire Jewel": "Sapphire",
    "Ruby Jewel": "Ruby",
    "Emerald Jewel": "Emerald",
}

# Item class in the base data -> the filter's name for it, as users have saved it in their rules.
CLASS_NAMES = {
    "Body Armours": "Body Armour",
    "Helmets": "Helmet",
    "Gloves": "Gloves",
    "Boots": "Boots",
    "Shields": "Shield",
    "Foci": "Focus",
    "Quarterstaves": "Warstaff",
    "Staves": "Staff",
}


def mod_group_for_slot(slot: str) -> str:
    """`Helmet (DEX/INT)` -> `Helmets_dex_int`."""
    if m := re.fullmatch(r"(.+) \(([A-Z/]+)\)", slot):
        return f"{ARMOUR_SLOTS[m[1]]}_{m[2].lower().replace('/', '_')}"
    return SLOT_GROUPS[slot]


def stat_line(line: str) -> dict:
    """`+(41—45)% to Fire Resistance` -> `+#% to fire resistance` with ranges `[[41.0, 45.0]]`."""
    ranges: list[list[float]] = []

    def repl(m: re.Match) -> str:
        values = [float(v) for v in m.groups() if v is not None]
        ranges.append([min(values), max(values)])
        return "#"

    template = NUM_RANGE_RE.sub(repl, line)
    return {"tpl": " ".join(template.lower().split()), "r": ranges}


def mod_tags(tags: list[str], text: str) -> list[str]:
    low = text.lower()
    found = {t for t in tags if t in KEEP_TAGS}
    found |= {tag for words, tag in TEXT_TAGS.items() if words in low}
    if re.search("energy shield|armour|evasion", low) and "reduced" not in low:
        found.add("defences")
    return sorted(found)


def group_mods(slot: dict) -> list[dict]:
    mods = []
    for side, letter in (("prefix", "P"), ("suffix", "S")):
        for family in slot[side]:
            # One family can hold different mods, such as reduced chill and reduced shock duration.
            # Each has its own tiers: 1 is the one with the highest item level.
            seen: dict[tuple, int] = {}
            for tier in sorted(family["tiers"], key=lambda t: -t["ilvl"]):
                lines = [stat_line(x) for x in LINE_BREAK_RE.split(tier["str"])]
                key = tuple(x["tpl"] for x in lines)
                seen[key] = seen.get(key, 0) + 1
                tags = mod_tags(tier.get("tags") or family["tags"], tier["str"])
                mods.append({"s": letter, "n": tier["name"], "t": seen[key], "g": tags, "l": lines})
    return sorted(mods, key=lambda m: (m["s"], m["t"], m["n"], m["l"][0]["tpl"]))


def base_entry(name: str, item: dict) -> dict:
    item_class = item["item_class"]
    defences = [k for k in ("ar", "ev", "es") if k in item]
    if item_class in (*(f"{c}s" for c in ("Helmet", "Shield", "Body Armour")), "Boots", "Gloves"):
        stats = {"ar": "str", "ev": "dex", "es": "int"}
        # The data has no defence values for a few bases. Their group is worked out from the tooltip.
        group = "_".join([item_class.replace(" ", "_"), *(stats[d] for d in defences)])
        group = group if defences else ""
    elif item_class == "Jewels":
        group = name.replace(" ", "_")
    else:
        group = item_class.replace(" ", "_")
    entry = {"n": name, "c": CLASS_NAMES.get(item_class, item_class.removesuffix("s")), "m": group}
    entry |= {d: True for d in defences}
    if defences and name.startswith(WARD_BASE_PREFIXES):
        entry["wd"] = True
    return entry


def build(mods_path: Path, bases_path: Path) -> dict:
    slots = json.loads(mods_path.read_text(encoding="utf-8"))
    bases = json.loads(bases_path.read_text(encoding="utf-8"))
    entries = [base_entry(name, item) for name, item in bases["items"].items()]
    groups = {mod_group_for_slot(slot): group_mods(pools) for slot, pools in slots.items()}
    return {
        "schemaVersion": 1,
        "patch": bases["_meta"]["patch"],
        "bases": sorted(entries, key=lambda b: (b["c"], b["n"])),
        "modGroups": dict(sorted(groups.items())),
    }


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--mods", type=Path, required=True, help="path to poe2db_1_0.json")
    p.add_argument("--bases", type=Path, default=BASES)
    p.add_argument("--out", type=Path, default=DEFAULT_OUT)
    args = p.parse_args()
    db = build(args.mods, args.bases)
    args.out.write_text(json.dumps(db, separators=(",", ":"), ensure_ascii=False), encoding="utf-8", newline="\n")
    tiers = sum(map(len, db["modGroups"].values()))
    print(f"{args.out}: {len(db['bases'])} bases, {len(db['modGroups'])} mod groups, {tiers} mod tiers")
