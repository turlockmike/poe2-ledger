#!/usr/bin/env python3
"""Programmatic structural & architectural quality gate for poe2-ledger.

Enforces the engineering contracts documented in CONTRIBUTING.md:
  1. Production .rs file size budget (<= 800 non-test lines; legacy ratchet may only shrink)
  2. Test .rs file size budget (<= 1,000 lines; legacy ratchet may only shrink)
  3. Production function length budget (<= 120 lines; legacy ratchet may only shrink)
  4. Parameter-bloat & warning-suppression ratchet:
     - Zero new `#[allow(clippy::too_many_arguments)]` in production code
     - Zero new undocumented production `#[allow(...)]` (must carry `// allow: <reason>`)
  5. `#![forbid(unsafe_code)]` required on pure domain crates
  6. Strict architectural layering / forbidden cross-layer imports across the 8 crates
  7. Zero hardcoded fallback currency helpers (`price_div_or(`) in production code

Usage:
    python tools/check-structure.py                 # Run all checks (exit 1 on any violation)
    python tools/check-structure.py --summary       # Print top offenders & headroom
    python tools/check-structure.py --tighten       # Ratchet down any improved legacy entries
    python tools/check-structure.py --init-ratchet  # Bootstrap tools/structure-ratchet.json
"""

from __future__ import annotations

import argparse
import json
import pathlib
import re
import sys
from dataclasses import dataclass, field
from typing import Any

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
CRATES_DIR = REPO_ROOT / "crates"
RATCHET_PATH = REPO_ROOT / "tools" / "structure-ratchet.json"

MAX_PROD_FILE_LINES = 800
MAX_TEST_FILE_LINES = 1000
MAX_PROD_FN_LINES = 120

PURE_NO_UNSAFE_CRATES = (
    "poe2-cv",
    "poe2-craft-solver",
    "poe2-craft-sim",
    "poe2-merchant",
)

# Forbidden production import patterns per crate (layering boundaries).
LAYER_FORBIDDEN_IMPORTS: dict[str, list[tuple[str, str]]] = {
    "poe2-cv": [
        (r"\b(windows|gpui|ureq|poe2_win|poe2_merchant|poe2_core)::", "poe2-cv must remain pure zero-IO CV math"),
    ],
    "poe2-craft-solver": [
        (r"\b(windows|gpui|ureq|poe2_win|poe2_merchant|poe2_core)::", "poe2-craft-solver must remain pure headless PoE2 rules"),
    ],
    "poe2-craft-sim": [
        (r"\b(windows|gpui|ureq|poe2_win|poe2_merchant|poe2_core)::", "poe2-craft-sim must remain pure headless math"),
    ],
    "poe2-merchant": [
        (r"\b(windows|gpui|poe2_win)::", "poe2-merchant must remain headless with zero Win32/GPUI coupling"),
    ],
    "poe2-core": [
        (r"\b(gpui|poe2_win)::", "poe2-core must remain headless with zero GPUI/Win32 overlay coupling"),
    ],
    "poe2-ledger-cli": [
        (r"\b(gpui|ureq)::", "poe2-ledger-cli must stay a thin CLI adapter delegating to library crates"),
    ],
}

# Thin GPUI view layer rules (`crates/poe2-ledger/src/gpui_*.rs`).
GPUI_VIEW_FORBIDDEN: list[tuple[str, str]] = [
    (r"\bpoe2_craft_solver::Draw\b", "GPUI views must not compute raw Draw pool odds; delegate to poe2-merchant"),
    (r"pathofexile\.com/trade2/search", "GPUI views must not hand-build Trade2 search URLs; use poe2-merchant builders"),
]

FN_SIG_RE = re.compile(
    r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\b"
)
ALLOW_ATTR_RE = re.compile(r"^\s*#!?\[allow\(([^)]+)\)\]")
CFG_TEST_RE = re.compile(r"^\s*#\[cfg\(test\)\]")
PRICE_DIV_OR_RE = re.compile(r"\bprice_div_or\s*\(")


@dataclass
class FileMetrics:
    rel_path: str
    crate: str
    is_test_file: bool
    total_lines: int
    prod_lines: int
    long_fns: dict[str, int] = field(default_factory=dict)
    too_many_args_allows: int = 0
    undocumented_allows: int = 0
    layer_violations: list[str] = field(default_factory=list)
    hardcode_hits: list[str] = field(default_factory=list)


def strip_line_comments_and_strings(line: str, in_block_comment: bool) -> tuple[str, bool]:
    """Strip Rust comments and string/char literals for reliable brace counting."""
    out: list[str] = []
    i = 0
    n = len(line)
    in_str = False
    while i < n:
        ch = line[i]
        nxt = line[i + 1] if i + 1 < n else ""
        if in_block_comment:
            if ch == "*" and nxt == "/":
                in_block_comment = False
                i += 2
            else:
                i += 1
            continue
        if in_str:
            if ch == "\\":
                i += 2
                continue
            if ch == '"':
                in_str = False
            i += 1
            continue
        if ch == "/" and nxt == "/":
            break
        if ch == "/" and nxt == "*":
            in_block_comment = True
            i += 2
            continue
        if ch == '"':
            in_str = True
            i += 1
            continue
        if ch == "'":
            # Distinguish char literal ('x', '\n', '\'') from lifetime ('a, 'static).
            if i + 2 < n and nxt == "\\":
                end = line.find("'", i + 2)
                if end != -1 and end - i <= 8:
                    i = end + 1
                    continue
            elif i + 2 < n and line[i + 2] == "'":
                i += 3
                continue
        out.append(ch)
        i += 1
    return "".join(out), in_block_comment


def is_test_path(rel_path: str) -> bool:
    parts = pathlib.PurePosixPath(rel_path).parts
    if "tests" in parts or "benches" in parts or "examples" in parts:
        return True
    name = parts[-1] if parts else ""
    return name == "tests.rs" or name.endswith("_tests.rs")


def split_prod_lines(lines: list[str]) -> list[tuple[int, str]]:
    """Return `(1-based line_no, text)` for production (non-`#[cfg(test)]`) code."""
    prod: list[tuple[int, str]] = []
    in_block_comment = False
    skip_cfg_test = False
    cfg_test_brace_depth = 0
    cfg_test_seen_brace = False
    pending_cfg_test = False

    for idx, raw in enumerate(lines, start=1):
        code, in_block_comment = strip_line_comments_and_strings(raw, in_block_comment)
        opens = code.count("{")
        closes = code.count("}")

        if skip_cfg_test:
            cfg_test_brace_depth += opens - closes
            if opens > 0:
                cfg_test_seen_brace = True
            if cfg_test_seen_brace and cfg_test_brace_depth <= 0:
                skip_cfg_test = False
                cfg_test_brace_depth = 0
                cfg_test_seen_brace = False
            elif not cfg_test_seen_brace and ";" in code:
                # e.g. `#[cfg(test)] mod tests;`
                skip_cfg_test = False
            continue

        if CFG_TEST_RE.match(raw):
            pending_cfg_test = True
            if opens > 0:
                skip_cfg_test = True
                pending_cfg_test = False
                cfg_test_seen_brace = True
                cfg_test_brace_depth = opens - closes
                if cfg_test_brace_depth <= 0:
                    skip_cfg_test = False
            elif ";" in code:
                pending_cfg_test = False
            continue

        if pending_cfg_test:
            stripped = code.strip()
            if not stripped or stripped.startswith("#["):
                continue
            pending_cfg_test = False
            if opens > 0:
                skip_cfg_test = True
                cfg_test_seen_brace = True
                cfg_test_brace_depth = opens - closes
                if cfg_test_brace_depth <= 0:
                    skip_cfg_test = False
                continue
            if ";" in code:
                continue
            # Multi-line `mod tests` header before `{`
            skip_cfg_test = True
            cfg_test_seen_brace = False
            cfg_test_brace_depth = 0
            continue

        prod.append((idx, raw))

    return prod


def analyze_file(path: pathlib.Path) -> FileMetrics:
    rel = path.relative_to(REPO_ROOT).as_posix()
    parts = path.relative_to(CRATES_DIR).parts
    crate = parts[0] if parts else ""
    test_file = is_test_path(rel)
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    metrics = FileMetrics(
        rel_path=rel,
        crate=crate,
        is_test_file=test_file,
        total_lines=len(lines),
        prod_lines=0 if test_file else len(lines),
    )
    if test_file:
        return metrics

    prod_lines = split_prod_lines(lines)
    metrics.prod_lines = len(prod_lines)

    # Layering checks, allow checks, hardcode checks, and function length scan.
    crate_rules = LAYER_FORBIDDEN_IMPORTS.get(crate, [])
    is_gpui_view = crate == "poe2-ledger" and path.name.startswith("gpui_")

    in_block_comment = False
    brace_depth = 0
    # Track active outer functions (depth 0 for free fns, depth 1 for impl/mod fns).
    pending_fn: tuple[str, int, int] | None = None  # (name, start_line, target_depth)
    active_fn: tuple[str, int, int] | None = None  # (name, start_line, exit_depth)
    fn_name_counts: dict[str, int] = {}

    prev_line_raw = ""
    for line_no, raw in prod_lines:
        code, in_block_comment = strip_line_comments_and_strings(raw, in_block_comment)

        if PRICE_DIV_OR_RE.search(code):
            metrics.hardcode_hits.append(f"{rel}:{line_no}: {raw.strip()}")

        for pat, reason in crate_rules:
            if re.search(pat, code):
                metrics.layer_violations.append(f"{rel}:{line_no}: {reason} -> {raw.strip()}")
        if is_gpui_view:
            for pat, reason in GPUI_VIEW_FORBIDDEN:
                if re.search(pat, code):
                    metrics.layer_violations.append(f"{rel}:{line_no}: {reason} -> {raw.strip()}")

        m_allow = ALLOW_ATTR_RE.match(raw)
        if m_allow:
            inner = m_allow.group(1)
            if "too_many_arguments" in inner:
                metrics.too_many_args_allows += 1
            has_reason = (
                "// allow:" in raw.lower()
                or "// allow:" in prev_line_raw.lower()
            )
            if not has_reason:
                metrics.undocumented_allows += 1

        opens = code.count("{")
        closes = code.count("}")

        if active_fn is None:
            if pending_fn is None and brace_depth <= 1:
                m_fn = FN_SIG_RE.match(code)
                if m_fn:
                    fn_name = m_fn.group(1)
                    if opens > 0:
                        if brace_depth + opens - closes > brace_depth:
                            active_fn = (fn_name, line_no, brace_depth)
                    elif ";" not in code:
                        pending_fn = (fn_name, line_no, brace_depth)
            elif pending_fn is not None:
                if opens > 0:
                    fn_name, start_ln, target_d = pending_fn
                    pending_fn = None
                    if brace_depth + opens - closes > target_d:
                        active_fn = (fn_name, start_ln, target_d)
                elif ";" in code:
                    pending_fn = None

        brace_depth += opens - closes

        if active_fn is not None:
            fn_name, start_ln, exit_d = active_fn
            if brace_depth <= exit_d:
                length = line_no - start_ln + 1
                if length > MAX_PROD_FN_LINES:
                    fn_name_counts[fn_name] = fn_name_counts.get(fn_name, 0) + 1
                    key = fn_name if fn_name_counts[fn_name] == 1 else f"{fn_name}#{fn_name_counts[fn_name]}"
                    metrics.long_fns[key] = max(metrics.long_fns.get(key, 0), length)
                active_fn = None

        prev_line_raw = raw

    return metrics


def check_forbid_unsafe() -> list[str]:
    errors: list[str] = []
    for crate in PURE_NO_UNSAFE_CRATES:
        lib_rs = CRATES_DIR / crate / "src" / "lib.rs"
        if not lib_rs.exists():
            errors.append(f"Missing pure crate entrypoint: {lib_rs.relative_to(REPO_ROOT).as_posix()}")
            continue
        txt = lib_rs.read_text(encoding="utf-8", errors="replace")
        if "#![forbid(unsafe_code)]" not in txt:
            errors.append(
                f"{lib_rs.relative_to(REPO_ROOT).as_posix()}: pure domain crate must declare `#![forbid(unsafe_code)]`"
            )
    return errors


def build_ratchet_from_metrics(all_metrics: list[FileMetrics]) -> dict[str, Any]:
    prod_files: dict[str, int] = {}
    test_files: dict[str, int] = {}
    long_fns: dict[str, dict[str, int]] = {}
    too_many_args: dict[str, int] = {}
    undocumented_allows: dict[str, int] = {}

    for m in sorted(all_metrics, key=lambda x: x.rel_path):
        if m.is_test_file:
            if m.total_lines > MAX_TEST_FILE_LINES:
                test_files[m.rel_path] = m.total_lines
        else:
            if m.prod_lines > MAX_PROD_FILE_LINES:
                prod_files[m.rel_path] = m.prod_lines
            if m.long_fns:
                long_fns[m.rel_path] = dict(sorted(m.long_fns.items()))
            if m.too_many_args_allows > 0:
                too_many_args[m.rel_path] = m.too_many_args_allows
            if m.undocumented_allows > 0:
                undocumented_allows[m.rel_path] = m.undocumented_allows

    return {
        "schema_version": 1,
        "budgets": {
            "max_prod_file_lines": MAX_PROD_FILE_LINES,
            "max_test_file_lines": MAX_TEST_FILE_LINES,
            "max_prod_fn_lines": MAX_PROD_FN_LINES,
        },
        "legacy_prod_file_lines": prod_files,
        "legacy_test_file_lines": test_files,
        "legacy_long_fns": long_fns,
        "legacy_too_many_arguments_allows": too_many_args,
        "legacy_undocumented_allows": undocumented_allows,
    }


def tighten_ratchet(existing: dict[str, Any], current: dict[str, Any]) -> dict[str, Any]:
    """Never raise a cap; only shrink or drop resolved legacy entries."""
    out = dict(current)

    def min_map(old_m: dict[str, int], cur_m: dict[str, int]) -> dict[str, int]:
        res: dict[str, int] = {}
        for k, cur_v in cur_m.items():
            old_v = old_m.get(k)
            res[k] = min(old_v, cur_v) if old_v is not None else cur_v
        return dict(sorted(res.items()))

    out["legacy_prod_file_lines"] = min_map(
        existing.get("legacy_prod_file_lines", {}),
        current["legacy_prod_file_lines"],
    )
    out["legacy_test_file_lines"] = min_map(
        existing.get("legacy_test_file_lines", {}),
        current["legacy_test_file_lines"],
    )
    out["legacy_too_many_arguments_allows"] = min_map(
        existing.get("legacy_too_many_arguments_allows", {}),
        current["legacy_too_many_arguments_allows"],
    )
    out["legacy_undocumented_allows"] = min_map(
        existing.get("legacy_undocumented_allows", {}),
        current["legacy_undocumented_allows"],
    )

    old_fns: dict[str, dict[str, int]] = existing.get("legacy_long_fns", {})
    cur_fns: dict[str, dict[str, int]] = current["legacy_long_fns"]
    tight_fns: dict[str, dict[str, int]] = {}
    for rel, fn_map in cur_fns.items():
        old_fn_map = old_fns.get(rel, {})
        tight_fns[rel] = min_map(old_fn_map, fn_map)
    out["legacy_long_fns"] = dict(sorted(tight_fns.items()))
    return out


def verify_against_ratchet(all_metrics: list[FileMetrics], ratchet: dict[str, Any]) -> tuple[list[str], list[str]]:
    errors: list[str] = []
    notes: list[str] = []

    errors.extend(check_forbid_unsafe())

    prod_caps: dict[str, int] = ratchet.get("legacy_prod_file_lines", {})
    test_caps: dict[str, int] = ratchet.get("legacy_test_file_lines", {})
    fn_caps: dict[str, dict[str, int]] = ratchet.get("legacy_long_fns", {})
    tma_caps: dict[str, int] = ratchet.get("legacy_too_many_arguments_allows", {})
    allow_caps: dict[str, int] = ratchet.get("legacy_undocumented_allows", {})

    for m in sorted(all_metrics, key=lambda x: x.rel_path):
        errors.extend(m.layer_violations)
        errors.extend(m.hardcode_hits)

        if m.is_test_file:
            cap = test_caps.get(m.rel_path, MAX_TEST_FILE_LINES)
            if m.total_lines > cap:
                kind = "legacy test ratchet" if m.rel_path in test_caps else f"max test file budget ({MAX_TEST_FILE_LINES})"
                errors.append(
                    f"FILE SIZE: {m.rel_path} has {m.total_lines} lines > {cap} ({kind}). Split into focused tests/<topic>.rs!"
                )
            elif m.rel_path in test_caps and cap - m.total_lines >= 50:
                notes.append(f"Ratchet improved: {m.rel_path} shrunk {cap} -> {m.total_lines} lines (run --tighten)")
            continue

        cap = prod_caps.get(m.rel_path, MAX_PROD_FILE_LINES)
        if m.prod_lines > cap:
            kind = "legacy monolith ratchet" if m.rel_path in prod_caps else f"max prod file budget ({MAX_PROD_FILE_LINES})"
            errors.append(
                f"FILE SIZE: {m.rel_path} has {m.prod_lines} prod lines > {cap} ({kind}). Extract a cohesive submodule!"
            )
        elif m.rel_path in prod_caps and cap - m.prod_lines >= 50:
            notes.append(f"Ratchet improved: {m.rel_path} shrunk {cap} -> {m.prod_lines} prod lines (run --tighten)")

        file_fn_caps = fn_caps.get(m.rel_path, {})
        for fn_name, length in sorted(m.long_fns.items()):
            fcap = file_fn_caps.get(fn_name, MAX_PROD_FN_LINES)
            if length > fcap:
                kind = "legacy fn ratchet" if fn_name in file_fn_caps else f"max fn budget ({MAX_PROD_FN_LINES})"
                errors.append(
                    f"FN LENGTH: {m.rel_path}::fn {fn_name} is {length} lines > {fcap} ({kind}). Decompose into helpers!"
                )

        tma_cap = tma_caps.get(m.rel_path, 0)
        if m.too_many_args_allows > tma_cap:
            errors.append(
                f"PARAM BLOAT: {m.rel_path} has {m.too_many_args_allows} `#[allow(clippy::too_many_arguments)]` > {tma_cap}. Group parameters into a typed context struct!"
            )

        allow_cap = allow_caps.get(m.rel_path, 0)
        if m.undocumented_allows > allow_cap:
            errors.append(
                f"UNDOCUMENTED ALLOW: {m.rel_path} has {m.undocumented_allows} undocumented production `#[allow(...)]` > {allow_cap}. Add `// allow: <reason>` or remove it!"
            )

    return errors, notes


def main() -> int:
    ap = argparse.ArgumentParser(description="Programmatic structural quality gate for poe2-ledger")
    ap.add_argument("--init-ratchet", action="store_true", help="Write current baseline to tools/structure-ratchet.json")
    ap.add_argument("--tighten", action="store_true", help="Shrink tools/structure-ratchet.json to lock in improvements")
    ap.add_argument("--summary", action="store_true", help="Print structural debt summary")
    args = ap.parse_args()

    rs_files = sorted(CRATES_DIR.rglob("*.rs"))
    all_metrics = [analyze_file(p) for p in rs_files]
    current = build_ratchet_from_metrics(all_metrics)

    if args.init_ratchet:
        RATCHET_PATH.write_text(json.dumps(current, indent=2) + "\n", encoding="utf-8")
        print(
            f"Initialized {RATCHET_PATH.relative_to(REPO_ROOT).as_posix()}: "
            f"{len(current['legacy_prod_file_lines'])} oversized prod files, "
            f"{len(current['legacy_test_file_lines'])} oversized test files, "
            f"{sum(len(v) for v in current['legacy_long_fns'].values())} long prod fns, "
            f"{sum(current['legacy_too_many_arguments_allows'].values())} too_many_arguments allows."
        )
        return 0

    if not RATCHET_PATH.exists():
        print(f"FAIL: Missing {RATCHET_PATH.relative_to(REPO_ROOT).as_posix()}. Run with --init-ratchet once.", file=sys.stderr)
        return 1

    ratchet = json.loads(RATCHET_PATH.read_text(encoding="utf-8"))

    if args.tighten:
        tightened = tighten_ratchet(ratchet, current)
        RATCHET_PATH.write_text(json.dumps(tightened, indent=2) + "\n", encoding="utf-8")
        print(f"Tightened {RATCHET_PATH.relative_to(REPO_ROOT).as_posix()} cleanly.")
        ratchet = tightened

    errors, notes = verify_against_ratchet(all_metrics, ratchet)

    if args.summary:
        print("=== Structural Debt Summary ===")
        print(f"  Rust files scanned        : {len(all_metrics)}")
        print(f"  Prod files > {MAX_PROD_FILE_LINES} lines   : {len(current['legacy_prod_file_lines'])}")
        print(f"  Test files > {MAX_TEST_FILE_LINES} lines  : {len(current['legacy_test_file_lines'])}")
        print(f"  Prod fns   > {MAX_PROD_FN_LINES} lines   : {sum(len(v) for v in current['legacy_long_fns'].values())}")
        print(f"  too_many_arguments allows : {sum(current['legacy_too_many_arguments_allows'].values())}")
        print(f"  undocumented prod allows  : {sum(current['legacy_undocumented_allows'].values())}")
        top_prod = sorted(current["legacy_prod_file_lines"].items(), key=lambda kv: -kv[1])[:10]
        print("  Top 10 largest production files:")
        for rel, ln in top_prod:
            print(f"    {ln:6d}  {rel}")

    for note in notes:
        print(f"NOTE: {note}")

    if errors:
        print(f"FAIL: {len(errors)} structural violation(s) detected:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(
        f"PASS: Structural gate clean across {len(all_metrics)} Rust files "
        f"(0 budget regressions, 0 layer violations, 0 unsafe-forbid violations)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
