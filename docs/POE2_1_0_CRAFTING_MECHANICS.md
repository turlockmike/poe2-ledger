# Path of Exile 2 (1.0 *Conquerors of Wraeclast*) Crafting Mechanics & Verification Reference

Authoritative, solver-verified reference for Path of Exile 2 **1.0 (*Conquerors of Wraeclast*)** crafting mechanics, currency modifier-level gates, Forgemark/Bloodvial rules, Abyssal Desecration laws, and the mandatory theorycraft verification rubric.

> **Verification Policy:** Every rule in this document is verified against `poe2db_1_0.json`, live PoE2 1.0 in-game behavior, and regression tests in `crates/poe2-craft-solver` and `crates/poe2-craft-sim`. When a rule changes in a future patch, update both this reference and its corresponding invariant test.

---

## 1. Core Structural Invariants

1. **No Orb of Scouring & No Recombinator:**
   - Item rarity moves strictly upward (`Normal -> Magic -> Rare`).
   - There is **no Orb of Scouring** and **no Recombinator** in PoE2 1.0. Never model, recommend, or reference recombinating.
2. **Affix Caps & Dynamic Base Implicits:**
   - Standard Rare equipment: **`3` Prefixes / `3` Suffixes** (`3P / 3S`).
   - Rare Jewels: **`2` Prefixes / `2` Suffixes** (`2P / 2S`).
   - **`Lament Amulet`** (implicit: `-1 Prefix Modifier allowed`): **`2` Prefixes / `3` Suffixes** (`2P / 3S`).
3. **Crafted Modifier Cap (`1` Native, `2` with `Astrid's Creativity`):**
   - **ALL** Essences (`Greater`, `Perfect`, and `Corrupted` Essences) and Verisium Alloys add **`{ Crafted }`** modifiers.
   - Rare items natively allow at most **`1` Crafted modifier**.
   - Socketing **`Astrid's Creativity`** (a permanent Rune that consumes **`1` Augment Socket**) raises the Crafted modifier cap from **`1` to `2`**, trading `1` Iron Rune / Soul Core socket for a second deterministic Crafted Essence or Alloy modifier (which also drops a 2-socket Armour/Weapon down to `1` effective Iron Rune socket for valuation).
4. **Desecrated Modifier Cap (`1` Per Item):**
   - An item can hold at most **`1` Desecrated modifier** (whether veiled or revealed).
   - You cannot apply another Abyssal Bone until the existing Desecrated modifier is cleared via `Omen of Light + Annul`, a Forgemark/Bloodvial veil-replace (on unfractured items), `Omen of Whittling`, or a Perfect Essence/Alloy overwrite.
5. **Greater vs. Perfect/Corrupted Essences & Verisium Alloys:**
   - **Greater Essences (`poe2db` `"essence"`):** **Magic -> Rare ONLY**. Verified live in PoE2 1.0: they stamp **`{ Crafted }`** on the added modifier, **consume the 1/1 Crafted cap** (blocking `Essence of Horror` / Perfect Essences unless removed or expanded with `Astrid's Creativity`), and are **illegal** on Rare items or paired with Crystallisation Omens.
   - **Perfect / Corrupted Essences & Verisium Alloys (`poe2db` `"perfect_essence"`):** **Rare -> Rare ONLY**. They remove 1 random unfractured modifier and add their guaranteed `{ Crafted }` modifier.
6. **NO-Omen Full-Side Rules:**
   - When the **target side is full** (`3/3`, or `2/2` on `Lament Amulet` Prefixes), a same-side Perfect Essence or Alloy **must** remove a modifier from that side to make room — **no `Sinistral`/`Dextral Crystallisation` Omen is needed**.
   - When the **opposite side is full** (`3/3`), Exalting or Desecrating into the open side requires **no `Sinistral`/`Dextral Exaltation` or `Necromancy` Omen**.
   - When `max_side - 1` modifiers on a full side are `Fractured` (e.g., `2/3` Fractured Suffixes + `1` unfractured Suffix), a same-side Perfect Essence/Alloy has a **100% deterministic target** (the sole unfractured modifier) with **zero Omen required**.
7. **Cross-Side `Omen of Sinistral / Dextral Crystallisation`:**
   - **`Omen of Dextral Crystallisation`** forces a Perfect/Corrupted Essence or Alloy to remove **only a Suffix**. When an open Prefix exists (`open_p > 0`), pairing `Dextral Crystallisation` with a **Prefix Essence** removes a junk Suffix and lands cleanly in the open Prefix slot at **0% risk** to existing Prefixes.
   - **`Omen of Sinistral Crystallisation`** forces removal of **only a Prefix**, pairing symmetrically with a **Suffix Essence** when an open Suffix exists (`open_s > 0`).
8. **`ilvl = 1` Crafted-Mod Whittling Trap (`Essence of Horror` / `Essence of Insanity`):**
   - Corrupted Essence modifiers such as **`Essence of Horror`** (`60% increased effect of Socketed Augment Items`) and **`Essence of Insanity`** carry **`ilvl = 1`**.
   - A plain **`Omen of Whittling`** will target and delete an `ilvl = 1` Crafted modifier ahead of all higher-ilvl mods. Always Whittle **before** applying Horror/Insanity, or stack **`Omen of Whittling + Omen of Sinistral/Dextral Erasure`** so Whittling only inspects the opposite side.
9. **`Essence of the Breach` (`+20% to Maximum Quality`):**
   - Adds a Prefix **`{ Fractured, Crafted }`** modifier (`"Breachlord's"`, `ilvl 1`) on **Rings & Amulets** granting `+20% to Maximum Quality` (verified live on `Carrion Band` & `Chimeric Twirl`).
   - **Fractures itself & marks the item `Fractured Item`:** Once applied, **NO Forgemark / Hide / Auric Gold / Eternal Gold / Bloodvial (`Rithva`/`Sevira`) / Fracturing Orb** can be used afterwards — always apply any Forgemark/Bloodvial **BEFORE** `Essence of the Breach`! Because the mod is Fractured, subsequent `Annul` / `Chaos` / `Whittling` / `Sinistral Necromancy` cannot delete it.
   - Cannot stack twice; unlocks **`40%` maximum quality** on standard Rings/Amulets and **`60%` maximum quality** on a `Breach Ring` (`40%` base max quality) for Catalyst scaling (`Necrotic` for Minion, `Flesh` for Life, `Reaver` for Attack, etc.).

---

## 2. Minimum Modifier Levels, Caps & Family Retention

In PoE2 1.0, currencies with a `min_ilvl` floor follow **Family Retention**:

> **Family Retention Rule:** If a modifier family's highest rollable tier (T1) has a required level **below** the currency's `min_ilvl` floor, that family is **NOT removed** from the pool — its highest rollable tier is retained. For example, on `ilvl 82` Boots, `Perfect Transmute` / `Perfect Augment` (`min_ilvl 70`) still retains T1 Life (`Athlete's`, `ilvl 60`), yielding 6 prefix families (`16.7%` hit rate for 35% Movement Speed); `Perfect Regal` (`min_ilvl 50`) still rolls `Djinn's` T2 Hybrid ES+Stun (`ilvl 63`).

| Currency | `min_ilvl` / `max_ilvl` Gate | Family Retention? | Notes |
|---|---|---|---|
| `Greater Transmute` / `Greater Augment` | `min_ilvl 44` | **Yes** | Magic crafting floor (`44`). |
| `Perfect Transmute` / `Perfect Augment` | `min_ilvl 70` | **Yes** | High-tier Magic crafting floor (`70`). |
| `Greater Regal` / `Greater Exalt` / `Greater Chaos` | `min_ilvl 35` *(not 50)* | **Yes** | Rare crafting floor (`35`). |
| `Greater Forgemark` (`Incurable Hide` / `Auric Gold` / `Sanguine Iron`) | `min_ilvl 35` *(not 50)* | **Yes** | Often outperforms Perfect Forgemarks on cost/EV. |
| `Perfect Regal` / `Perfect Exalt` / `Perfect Chaos` | `min_ilvl 50` *(not 70)* | **Yes** | High-tier Rare floor (`50`). |
| `Perfect Forgemark` (`Undying Hide` / `Eternal Gold` / `Sovereign Iron`) | `min_ilvl 50` *(not 70)* | **Yes** | High-budget Forgemark tier (`50`). |
| `Base Forgemarks` (`Scarlet Hide` / `Vermilion Gold` / `Crimson Iron`) | **`max_ilvl 64`** | N/A | **Illegal** on endgame `ilvl 65+` bases. |
| `Upgrading Forgemarks` (`Sanguar Thread` / `Sanguar Oil` / `Sanguar Resin`) | **`max_ilvl 35`** | N/A | Formerly Crimson Leather/Silver/Copper; upgrades chosen mod **`+1` tier** (ignoring the `ilvl 35` cap) and fractures on Reveal. Works on Essence & revealed Desecrated mods. |
| `Ancient Rib` / `Ancient Collarbone` / `Ancient Jawbone` | `min_ilvl 40` (requires item `ilvl >= 40`) | **Yes** | High-floor Abyssal Desecration (`40`). |
| `Gnawed Rib` / `Gnawed Collarbone` / `Gnawed Jawbone` | **`max_ilvl 64`** | N/A | **Illegal** on endgame `ilvl 65+` bases. |

---

## 3. Forgemarks, Bloodvials & Multi-Veil Mechanics

1. **Targeted Choice + Multi-Veil Stacking + Single Reveal:**
   - Forgemarks (`Hide`, `Gold`, `Iron`, `Sanguar` upgrades) and Bloodvials (`Eldra`, `Rithva`, `Sevira`, `Komaki`, `Raw Bloodstone`) let you **choose** the exact non-fractured, revealed modifier to veil (**0% risk** to kept modifiers).
   - You may **stack multiple Forgemarks** (plus up to **`1` Bloodmark**) onto distinct modifiers of the same unfractured item **before** clicking Reveal.
   - Each item gets **exactly `1` Reveal**, which unveils and locks **all** pending Forgemark and Bloodmark veils as **`Fractured`** simultaneously. Once revealed, the item is `Fractured` and no further Forgemarks or Bloodvials can be applied.
   - **Solver Simplification (`Sanguar` Upgrading Forgemarks):** In `poe2-craft-solver`, `Sanguar` Upgrading Forgemarks (`Sanguar Thread` / `Sanguar Oil` / `Sanguar Resin`) are modeled as an atomic **1-step upgrade-and-reveal** action (upgrading the chosen `ilvl <= 35` modifier `+1` tier and immediately fracturing it). In-game, a `Sanguar` veil can also be stacked alongside another Forgemark or Bloodvial before clicking Reveal once; keep this intentional 1-step solver simplification in mind when evaluating multi-veil Sanguar lines.
2. **Unrevealed Veil Fragility (Never Essence/Chaos Before Reveal):**
   - Unrevealed Forgemark/Bloodmark veils are **NOT fractured yet** until you click Reveal.
   - Applying an Orb of Annulment, Chaos Orb, or Perfect Essence/Alloy while holding an unrevealed veil **can overwrite and destroy the paid veil**.
   - Forgemarks do **not** shield a modifier from or shift the target of `Omen of Whittling`.
3. **Cheap Desecrated-Tag Reset (`~0.39d` vs `~10–12d` `Omen of Light`):**
   - Verified live in PoE2 1.0: Forgemarks, Bloodvials, and Sanguar Upgrading Forgemarks **can target a revealed `Desecrated` modifier** on an unfractured item (only unrevealed veiled modifiers are locked).
   - Veiling a bad revealed Desecrated modifier **clears its `Desecrated` tag**, immediately allowing a fresh Abyssal Bone desecration without spending an `Omen of Light`.
4. **Double-Fracture Essence-Desecrate Cycle ("Free Omen of Light"):**
   - When a full side holds **`max_side - 1` Fractured modifiers** (e.g. `2/3` Fractured Prefixes or Suffixes, or `1/2` Fractured Prefix on a `Lament Amulet`) and the opposite side has no colliding Crafted/Desecrated state, a failed Desecrated mod on the lone unfractured slot can be scrubbed **100% deterministically** by applying a cheap non-colliding Perfect Essence/Alloy (`~1–5c`).
   - Follow immediately with `Omen of Sinistral/Dextral Necromancy + Preserved/Ancient Bone (+ Abyssal Lord Omen if eligible)` to re-desecrate that exact slot — saving `~10d` per retry compared to `Omen of Light + Annul`.
5. **Bloodvial Slot Eligibility (`ilvl >= 65` Mod Gate, Suffix ONLY, Max `1` Bloodmark Per Item, `Fractured: No`):**

| Bloodvial | Eligible Slots | Ineligible Traps | Notable Chase Outcomes |
|---|---|---|---|
| **`Bloodvial of Eldra`** | **Armour + Offhands** (`Helmet`, `Body Armour`, `Gloves`, `Boots`, **`Focus`, `Shield`, `Buckler`** — offhands added in `1.0.1`) | **NOT** Belt, Ring, Amulet, Weapon, or Quiver | Boots: `Cannot be Frozen`; Gloves: `Critical Strikes have Culling Strike`; Body: `Corrupted Blood` immunity, `% max Life as Extra ES`; Focus (`1.0.1`, exact 3-mod pool = 100% deterministic pick): `+1 Summoned Totems`, `(20–30)% CDR`, `(75–100)% reduced Critical Damage Bonus`. |
| **`Bloodvial of Rithva`** | **`Rings` & `Amulets`** (`conquerors_maraketh_mod`) | Not Belts or Armour | Ring: `(5–10)% increased Reservation Efficiency of Skills` (5-mod pool; Ring-only, NOT Amulet). |
| **`Bloodvial of Sevira`** | **`Belts` & `Amulets`** (`conquerors_vampire_mod`; drop level 75, mod `ilvl 65`) | Not Rings or Armour | Belt: `+1 Charm Slot`, `Purity`, `(15–20)% increased bonuses gained from left/right Equipped Ring`, `Legacy of Mage's Legacy`. |
| **`Bloodvial of Komaki`** | **Weapons ONLY** (including `Sceptre` — Reforging fixed in `1.0.1`) | **0 mods** on `Quiver`, `Axe`, `Claw`, `Flail` | 2H Sword / Melee: `Strikes deal Splash Damage`, `Sand Disks are Vampiric`; Sceptre (`1.0.1`, exact 2-mod pool = 100% deterministic): `(20–30)% increased Effect of Puppet Master`, `Allies in your Presence Regenerate 3 Rage/s`. |
| **`Raw Bloodstone`** | **Magic / Rare Jewels** (`2P / 2S`) | Not gear | Jewel Bloodmark suffix outcomes. |

> **Important Weighting Caveat (`weight_known: false`):** In `poe2db_1_0.json`, **Bloodmark** and **Desecrated** modifier pools carry `weight_known: false` because GGG does not expose exact in-game spawn weights for those tables. Actual in-game weights are **non-uniform**. The solver assigns conservative median-known priors and treats flat-uniform odds as approximate upper bounds — always sensitivity-test high-budget Bloodvial/Desecrate EV estimates rather than assuming exact uniform odds.

---

## 4. Omens, Abyssal Lords, Fracturing, Void Flux & Finishers

1. **Abyssal Lord Omens — Strictly Weapons, Quivers & Jewellery ONLY:**
   - **`Omen of the Sovereign` (Ulaman)**, **`Omen of the Liege` (Amanamu)**, and **`Omen of the Blackblooded` (Kurgal)** apply **strictly to Weapons (including Swords, Traps, and Daggers — fixed in `1.0.1`), Quivers, and Jewellery**. They are **never legal** on Armour, Focus, Shield, or Buckler.
   - Bone matching: **Armour / Focus** -> `Rib`; **Belts / Jewellery** -> `Collarbone`; **Weapons / Quivers** -> `Jawbone`; **Jewels** -> `Preserved Cranium`.
   - High-impact 1.0 deterministic/narrow snipes:
     - `Quiver Prefix + Omen of the Sovereign (Ulaman)` = **`100%` (`1/1`)** `Projectile Speed also applies to Damage with Bows`.
     - `Amulet Prefix + Omen of the Blackblooded (Kurgal)` = **`33.3%` (`1/3`)** `(35–50)% increased Energy Shield from Equipped Body Armour`.
     - `Ring Prefix + Omen of the Liege (Amanamu)` = `Minions deal increased Damage if you've Hit Recently`.
2. **`Omen of Sinistral / Dextral Necromancy` on a Full `3/3` Side:**
   - Works cleanly even when the opposite side has `< 3` modifiers (e.g., `3P/0S` or `3P/2S`): removes `1` random unfractured modifier on the chosen side and adds a veiled Desecrated modifier on that same side.
3. **Verified Omen Stacking:**
   - **`Omen of Whittling` + `Omen of Sinistral/Dextral Erasure`** stack on the same Chaos Orb: snipes the lowest-`ilvl` modifier strictly on the chosen side while protecting lower-`ilvl` modifiers (such as `ilvl 1` Horror or `ilvl 54` Desecrated Spirit) on the opposite side.
   - **`Omen of Greater Exaltation`** (`2` modifiers from `1` Exalt) stacks with `Sinistral`/`Dextral Exaltation` and `Perfect Exalt`.
   - **`Omen of Abyssal Echoes`** rerolls all 3 Well of Souls unveil options once — **MUST be activated BEFORE opening the Well of Souls**, and is **ALWAYS consumed on reveal** once activated (even if you pick from the first 3 options without clicking reroll).
4. **`Omen of Homogenising` Removed in PoE2 1.0:**
   - `Omen of Homogenising` is disabled from dropping in PoE2 1.0 trade leagues. Never recommend it (pre-1.0 guides still cite it).
5. **`Fracturing Orb` Gate (`>= 4` Non-Desecrated Explicit Mods):**
   - Requires **`>= 4` fracturable (non-desecrated, non-unrevealed)** explicit modifiers.
   - Desecrated modifiers **cannot** be fractured and do **not** count toward the 4-modifier gate.
6. **`Void Flux` (Elemental Resistance -> Same-Tier Chaos Resistance):**
   - Rerolls `1` random unfractured, non-crafted explicit single Elemental Resistance (`Fire`, `Cold`, or `Lightning`) into **Chaos Resistance at the exact same tier** (up to T1 `25%`).
   - Requires **`explicit_chaos_res == 0`** (`Amethyst Ring` Chaos Res **implicit** IS eligible).
   - Ignores `(crafted)` and `(rune)` lines; **`All Elemental Resistances`** is **not** eligible.
7. **Caster Weapon `+Skill Levels` Are Prefixes in 1.0:**
   - `Wand` (`+4` Ele Spell, `ilvl 75`), `Staff` (`+5` Ele Spell, `ilvl 78`), `Sceptre` (`+4` Minion, `ilvl 78`), and `Focus` (`+1` Spell `ilvl 33` / `+1` Minion Desecrated Prefix `ilvl 65`).
   - Other key `ilvl` breakpoints: `Boots` `35%` Movement Speed (`Hellion's`) requires **`ilvl >= 82`** (`ilvl 80–81` caps at `30%`); `Amulet` `+3` Minion Suffix requires `ilvl 75`; `Helmet` `+2` Minion Suffix requires `ilvl 41`.
8. **Masterwork Rune Arbitrage:**
   - `Greater Iron Rune + Masterwork Rune` beats buying a direct `Perfect Iron Rune` whenever `P(Greater) + P(Masterwork) < P(Perfect)`. Always compare live exchange prices before socketing endgame armour/weapons.

---

## 5. Mandatory 10-Point Subagent Theorycraft & Solver Verification Rubric

Before recommending any PoE2 1.0 craft, recipe, or crafting step — or shipping a solver change — verify all 10 checkpoints:

1. **Base & `ilvl` Gate:** Confirm exact base type (e.g., `Sekhema` vs `Luxurious`, `Lament` `2P/3S`, `Breach` `40%` Q, `Rattling` Sceptre) and exact `ilvl` floor/ceiling (`i82` Boots 35% MS, `i78` Helmet T1 ES, `i75` STR Gloves `+2 Melee`, `i65+` Bloodvials, `i<=35` Sanguar Upgrade, `i<=64` Gnawed Bones / Base Forgemarks).
2. **Hard Flag & Cap Audit:** Check `Corrupted`, `Fractured`, `Crafted` (`0/1`, or `0/2` with `Astrid's Creativity`), `Desecrated` (`0/1`), `Sockets` (`1S/2S/3S`), and effective `max_p / max_s`.
3. **Pool & Verbatim Text Check (`poe2db_1_0.json`):** Confirm modifier side (Prefix vs Suffix), family collisions, `weight_known` status (sensitivity-test `weight_known: false` Bloodmark/Desecrated pools), and exact 1.0 modifier text.
4. **No-Omen Full-Side Check:** Confirm whether the opposite or target side is already full (`3/3`, or `2/2` Lament P) before paying for `Sinistral`/`Dextral Exaltation`, `Necromancy`, or `Crystallisation`.
5. **Cross-Side Crystallisation Check:** When adding a Prefix Essence with an open Prefix (or Suffix Essence with an open Suffix) while junk sits on the opposite side, evaluate `Dextral`/`Sinistral Crystallisation` to protect kept modifiers at 0% risk.
6. **`ilvl`-Order & Whittling Trap Check:** List the exact `ilvl` of every unfractured modifier before Whittling (`Essence of Horror` = `i1`, Desecrated Spirit = `i54`); require stacked `Whittling + Sinistral/Dextral Erasure` whenever the opposite side holds a lower or tied `ilvl`.
7. **Cheaper Desecrated-Reset Check:** Before recommending `Omen of Light`, check:
   - (a) `Omen of Whittling` if the bad Desecrated mod has strictly the lowest `ilvl`,
   - (b) Forgemark / Bloodvial veil-reset if the item is unfractured, and
   - (c) Double-Fracture Essence-Desecrate Cycle if `max_side - 1` mods are fractured on that side.
8. **PoE2 1.0.1 Legality Trap Check:** Reject `Omen of Homogenising`, `Recombinator`, `Greater Essence` on Rares, Abyssal Lord Omens on Armour/Focus/Shield/Buckler, Bloodvials on ineligible slots (`Eldra` != Belt/Jewellery/Weapon/Quiver — `Focus`/`Shield`/`Buckler` unlocked in `1.0.1`; `Komaki` != Sceptre/Quiver/Axe/Claw/Flail), and `Fracturing Orb` with `< 4` non-desecrated explicit mods.
9. **Empirical Solver Cross-Check (`pcb.exe advise` & `legal-moves`):** Run offline `pcb.exe advise --no-warm --no-log` and inspect `#1` plus `#2–#4` alternatives and `warnings`; flag any `Unmodeled T1/T2` or stale live surface before trusting raw EV.
10. **Finish & Net-Cost Audit:** Account for `Q20`, `Masterwork Rune` arbitrage, `Astrid's Creativity` socket tradeoff, `Void Flux` (Ele -> Chaos Res), and Divine Orb roll EV before quoting final net profit.

---

## 6. PoE2 `1.0.1` Patch Updates (2026-12-23)

Verified changes from the official Path of Exile 2 **`1.0.1`** patch notes affecting crafting, bases, and vision templates:

1. **Forgemarks, Bloodvials & Abyssal Lord Omens:**
   - **`Bloodvial of Eldra` Unlocked on `Shield`, `Focus`, and `Buckler`:** `Tower Shield`, `Crest Shield`, `Targe`, `Focus`, and `Buckler` (`ilvl >= 65`, Suffix only, `Fractured: No`) are now eligible for `Bloodvial of Eldra`. Still blocked on `Belt`, `Ring`, `Amulet`, `Weapon`, and `Quiver`. Re-sync `poe2db_1_0.json` once `1.0.1` data deploys to populate exact offhand Eldra modifier tables (when `bloodmark` is empty on a pre-sync JSON, the solver safely suppresses EV simulation rather than fabricating outcomes).
   - **`Bloodvial of Komaki` Sceptre Reforging Fix:** Fixed a bug where Sceptres bearing `"Bloodmarked by Komaki"` could not be Reforged at the Reforging Bench.
   - **Abyssal Lord Omens (`Omen of the Blackblooded`, `Omen of the Sovereign`, `Omen of the Liege`) on Swords, Traps & Daggers:** Fixed a bug preventing these three Omens from working on **Swords**, **Traps**, and **Daggers**. They remain strictly **Weapons, Quivers & Jewellery ONLY** (never legal on Armour, Focus, Shield, or Buckler).
   - **Runeforging Skill-Granting Mod Fix:** Fixed a bug where Runeforging an item with a skill-granting modifier removed that skill.
2. **New `1.0.1` Crafting Currencies, Bases & Core Mod Pool Changes:**
   - **New Sanguar-Exclusive Essences:** `Essence of the Sanguar` and `Bloodbound Essence` (priced under `poe.ninja` `Essences`).
   - **New Socketable:** `Bat Idol` (Hunting Grounds reward, priced under `poe.ninja` `Idols`).
   - **New Amulet Bases:** `Enriched Crimson Amulet` and `Enriched Bloodstone Amulet`.
   - **`Runeforged Exquisite Vest` Fix:** Now grants **`340` Evasion** (up from `187`) and **`0` Energy Shield** (fixed bug where `Exquisite Vest` gained Energy Shield when Runeforging).
   - **Sceptre Core Pool:** Enabled two `Puppet Master` modifiers in the core Sceptre modifier pool.
3. **Jewellery `1.0.1` Modifier Range Buffs & Weight Shifts** *(existing items update via Divine Orb; re-sync `poe2db_1_0.json` once `1.0.1` deploys)*:
   - **Ring `% increased Fire / Cold / Lightning / Chaos Damage`:**
     - `T4` (`Searing` / `Bitter` / `Charged` / `Impure`): **`12–14%`** *(was `8–12%`)*
     - `T3` (`Sizzling` / `Biting` / `Hissing` / `Tainted`): **`15–18%`** *(was `13–17%`)*
     - `T2` (`Blistering` / `Alpine` / `Bolting` / `Clouded`): **`19–23%`** *(was `18–22%`)*
     - `T1` (`Cauterising` / `Snowy` / `Coursing` / `Darkened`): **`24–28%`** *(was `23–28%`)*
     - Roll weight increased by roughly **`+50%`**.
   - **Amulet `% increased Spell Damage`:**
     - `Apprentice's`: **`14–18%`** *(was `9–14%`)*
     - `Adept's`: **`19–23%`** *(was `15–20%`)*
     - `Scholar's`: **`24–28%`** *(was `21–26%`)*
     - `Professor's`: **`29–34%`** *(was `27–32%`)*
     - `Occultist's`: **`35–41%`** *(was `33–38%`)*
     - `Incanter's`: **`42–48%`** *(was `39–45%`)*
   - **Ring & Amulet Weight Shifts:** `Cast Speed` appears **`+25%`** more often; `Life Regeneration` appears **`-20%`** less often.
4. **Atlas `Armaments of Evil` Multichoice Node (`1.0.1`):**
   - Multichoice node letting Tier 5 Rares dropped by Abyssal Monsters roll your choice of: `1` Desecrated Modifier, `10%` chance of `2` Desecrated Modifiers, or **normal maximum sockets** (`1S` Gloves/Boots/Helmets, `2S` Body Armour — **NOT** Exceptional `+1` socket `2S`/`3S` bases). This socket choice functions as an opt-out for players who want **non-Desecrated** Tier 5 Abyssal rares rather than a source of Exceptional `2S`/`3S` bases.
5. **Currency Stash Tab Art Updated (`1.0.1` — Verified):**
   - Patch `1.0.1` updated the in-game **Currency Stash Tab background art** (all 51 slot positions, names, and center craft box bounds remain unchanged). `data/ui/stash-orbs.png` now uses the clean `1.0.1` background template, with `data/ui/stash-orbs-1_0_0.png` retained via `extraTemplates` in `data/ui/stash-tabs.json` so both `1.0.1` and legacy `1.0.0` captures recognize cleanly.
