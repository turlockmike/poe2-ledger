#!/usr/bin/env python3
"""Unit tests for tools/check-structure.py (structural & architectural gate)."""

from __future__ import annotations

import importlib.util
import pathlib
import sys
import unittest

SCRIPT_PATH = pathlib.Path(__file__).resolve().parent / "check-structure.py"
SPEC = importlib.util.spec_from_file_location("check_structure", SCRIPT_PATH)
assert SPEC and SPEC.loader
MOD = importlib.util.module_from_spec(SPEC)
sys.modules["check_structure"] = MOD
SPEC.loader.exec_module(MOD)


class CheckStructureTests(unittest.TestCase):
    def test_split_prod_lines_excludes_cfg_test_blocks(self) -> None:
        src = [
            "pub fn alpha() -> i32 {",
            "    1",
            "}",
            "#[cfg(test)]",
            "mod tests {",
            "    #[test]",
            "    fn huge_test() {",
            "        assert_eq!(1, 1);",
            "    }",
            "}",
            "pub fn beta() -> i32 { 2 }",
        ]
        prod = MOD.split_prod_lines(src)
        texts = [t for _, t in prod]
        self.assertEqual(len(texts), 4)
        self.assertIn("pub fn beta() -> i32 { 2 }", texts)
        self.assertFalse(any("huge_test" in t for t in texts))

    def test_ratchet_blocks_growth_and_allows_shrink(self) -> None:
        ratchet = {
            "legacy_prod_file_lines": {"crates/poe2-merchant/src/big.rs": 1200},
            "legacy_test_file_lines": {},
            "legacy_long_fns": {"crates/poe2-merchant/src/big.rs": {"giant_fn": 200}},
            "legacy_too_many_arguments_allows": {"crates/poe2-merchant/src/big.rs": 2},
            "legacy_undocumented_allows": {"crates/poe2-merchant/src/big.rs": 1},
        }
        grown = MOD.FileMetrics(
            rel_path="crates/poe2-merchant/src/big.rs",
            crate="poe2-merchant",
            is_test_file=False,
            total_lines=1205,
            prod_lines=1205,
            long_fns={"giant_fn": 201, "new_long_fn": 130},
            too_many_args_allows=3,
            undocumented_allows=2,
        )
        errors, _ = MOD.verify_against_ratchet([grown], ratchet)
        joined = "\n".join(errors)
        self.assertIn("FILE SIZE:", joined)
        self.assertIn("giant_fn", joined)
        self.assertIn("new_long_fn", joined)
        self.assertIn("PARAM BLOAT:", joined)
        self.assertIn("UNDOCUMENTED ALLOW:", joined)

        shrunk = MOD.FileMetrics(
            rel_path="crates/poe2-merchant/src/big.rs",
            crate="poe2-merchant",
            is_test_file=False,
            total_lines=1100,
            prod_lines=1100,
            long_fns={"giant_fn": 180},
            too_many_args_allows=1,
            undocumented_allows=0,
        )
        errors_ok, notes = MOD.verify_against_ratchet([shrunk], ratchet)
        # Filter out check_forbid_unsafe (tested separately on live repo).
        non_unsafe = [e for e in errors_ok if "forbid(unsafe_code)" not in e]
        self.assertEqual(non_unsafe, [])
        self.assertTrue(any("Ratchet improved" in n for n in notes))

    def test_tighten_never_raises_cap(self) -> None:
        old = {
            "legacy_prod_file_lines": {"a.rs": 1000, "b.rs": 900},
            "legacy_test_file_lines": {},
            "legacy_long_fns": {"a.rs": {"f1": 150}},
            "legacy_too_many_arguments_allows": {"a.rs": 2},
            "legacy_undocumented_allows": {"a.rs": 2},
        }
        cur = {
            "legacy_prod_file_lines": {"a.rs": 1100, "b.rs": 850},
            "legacy_test_file_lines": {},
            "legacy_long_fns": {"a.rs": {"f1": 140}},
            "legacy_too_many_arguments_allows": {"a.rs": 1},
            "legacy_undocumented_allows": {"a.rs": 3},
        }
        tight = MOD.tighten_ratchet(old, cur)
        self.assertEqual(tight["legacy_prod_file_lines"]["a.rs"], 1000)
        self.assertEqual(tight["legacy_prod_file_lines"]["b.rs"], 850)
        self.assertEqual(tight["legacy_long_fns"]["a.rs"]["f1"], 140)
        self.assertEqual(tight["legacy_too_many_arguments_allows"]["a.rs"], 1)
        self.assertEqual(tight["legacy_undocumented_allows"]["a.rs"], 2)


if __name__ == "__main__":
    unittest.main()
