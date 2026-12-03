#!/usr/bin/env python3
"""Unit tests for guard.py's pure decision function.

Run: python3 -m unittest scripts.autoloop.test_guard
(or: python3 scripts/autoloop/test_guard.py)

The regression that matters most: PR #83 (a sakui semantics change)
was auto-merged with no `needs-human` label and no independent
review. The guard now decides protected paths from the diff itself,
so the cases below pin that a protected path is rejected even when
every other condition (label, gate, size) is satisfied.
"""
import importlib.util
import unittest
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "guard", Path(__file__).resolve().parent / "guard.py")
guard = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(guard)

evaluate = guard.evaluate


def files(*specs):
    out = []
    for spec in specs:
        name, status, add, dele = (spec + ("modified", 10, 2))[:4] if len(spec) < 4 else spec
        out.append({"filename": name, "status": status,
                    "additions": add, "deletions": dele})
    return out


BASE = dict(labels={"autoloop"}, is_draft=False, gate_exists=True,
            files=files(("src/explain.rs",)), added_lines=["+fn f() {}"])


def decide(**over):
    kw = dict(BASE)
    kw.update(over)
    return evaluate(**kw)


class TestAccept(unittest.TestCase):
    def test_plain_change_accepted(self):
        ok, reason = decide()
        self.assertTrue(ok, reason)

    def test_docs_and_tests_accepted(self):
        ok, reason = decide(files=files(("docs/notes.md",), ("tests/ghi_tests.rs",)))
        self.assertTrue(ok, reason)


class TestProtectedPaths(unittest.TestCase):
    def test_every_protected_path_rejected(self):
        for name in sorted(guard.PROTECTED_PATHS):
            ok, reason = decide(files=files((name,)))
            self.assertFalse(ok, f"{name} must not auto-merge")
            self.assertIn("protected path", reason)

    def test_sakui_semantics_change_rejected_without_label(self):
        # The PR #83 shape: small, tested, gate green, no needs-human
        # label -- still rejected, from the file list alone.
        ok, reason = decide(files=files(
            ("src/sakui.rs", "modified", 18, 1),
            ("tests/sakui_tests.rs", "modified", 30, 0),
            ("MISSION.md", "modified", 6, 0),
        ))
        self.assertFalse(ok)
        self.assertIn("src/sakui.rs", reason)

    def test_protected_path_rejected_even_within_budget(self):
        ok, _ = decide(files=files(("SEMANTICS.md", "modified", 1, 1)))
        self.assertFalse(ok)


class TestExistingRules(unittest.TestCase):
    def test_draft_rejected(self):
        self.assertFalse(decide(is_draft=True)[0])

    def test_missing_autoloop_label_rejected(self):
        self.assertFalse(decide(labels=set())[0])

    def test_needs_human_rejected(self):
        self.assertFalse(decide(labels={"autoloop", "needs-human"})[0])

    def test_missing_gate_rejected(self):
        self.assertFalse(decide(gate_exists=False)[0])

    def test_too_many_files_rejected(self):
        many = files(*[(f"src/f{i}.rs",) for i in range(6)])
        self.assertFalse(decide(files=many)[0])

    def test_too_many_lines_rejected(self):
        self.assertFalse(decide(files=files(("src/explain.rs", "modified", 250, 60)))[0])

    def test_deleted_file_rejected(self):
        self.assertFalse(decide(files=files(("src/explain.rs", "removed", 0, 10)))[0])

    def test_cargo_toml_rejected(self):
        self.assertFalse(decide(files=files(("Cargo.toml",)))[0])

    def test_workflows_rejected(self):
        self.assertFalse(decide(files=files((".github/workflows/ci.yml",)))[0])

    def test_license_rejected(self):
        self.assertFalse(decide(files=files(("LICENSE-MIT",)))[0])

    def test_added_ignore_rejected(self):
        self.assertFalse(decide(added_lines=["+#[ignore]"])[0])

    def test_added_unsafe_rejected(self):
        self.assertFalse(decide(added_lines=["+    unsafe { p.read() }"])[0])


if __name__ == "__main__":
    unittest.main()
