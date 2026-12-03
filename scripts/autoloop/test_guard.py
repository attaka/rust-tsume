#!/usr/bin/env python3
"""Unit tests for guard.py's pure decision function.

Run: python3 scripts/autoloop/test_guard.py
(or: python3 -m unittest discover -s scripts/autoloop -p 'test_*.py')

The regression that matters most: PR #83 (a sakui semantics change)
was auto-merged with no `needs-human` label and no independent
review. The guard now decides protected paths from the diff itself,
so the cases below pin that a protected path is rejected even when
every other condition (label, gate, size) is satisfied.

A second regression class is pinned below: PR #101 checked only the
post-change path (`filename`), so renaming a protected file away
(src/sakui.rs -> src/sakui_impl.rs) slipped past it. Both sides of
a rename/copy, deletions, moves, and changes to the guard's own
configuration must all be rejected, while ordinary renames/copies
of unprotected files must still be accepted.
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
        if isinstance(spec, dict):
            out.append(spec)
            continue
        name, status, add, dele = (spec + ("modified", 10, 2))[:4] if len(spec) < 4 else spec
        out.append({"filename": name, "status": status,
                    "additions": add, "deletions": dele})
    return out


def entry(name, status="modified", add=10, dele=2, prev=None):
    """One files-API entry; `prev` sets previous_filename (rename/copy)."""
    e = {"filename": name, "status": status, "additions": add, "deletions": dele}
    if prev is not None:
        e["previous_filename"] = prev
    return e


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


class TestRenameCopyBypass(unittest.TestCase):
    """Both sides of a rename/copy are checked (the PR #101 gap)."""

    def test_rename_away_from_protected_rejected(self):
        ok, reason = decide(files=files(
            entry("src/sakui_impl.rs", status="renamed", add=18, dele=1,
                  prev="src/sakui.rs"),
            entry("src/lib.rs"),
        ))
        self.assertFalse(ok)
        self.assertIn("src/sakui.rs", reason)

    def test_rename_into_protected_rejected(self):
        ok, _ = decide(files=files(
            entry("src/mudaai.rs", status="renamed", prev="src/helpers.rs"),
        ))
        self.assertFalse(ok)

    def test_rename_protected_to_module_dir_form_rejected(self):
        ok, reason = decide(files=files(
            entry("src/sakui/mod.rs", status="renamed", add=40, dele=0,
                  prev="src/sakui.rs"),
            entry("src/lib.rs"),
        ))
        self.assertFalse(ok)
        self.assertIn("protected path", reason)

    def test_new_file_under_protected_module_dir_rejected(self):
        # No previous_filename at all: the directory form alone is
        # enough, because src/sakui/** is the module of src/sakui.rs.
        ok, _ = decide(files=files(
            entry("src/sakui/mod.rs", status="added", add=50, dele=0),
        ))
        self.assertFalse(ok)

    def test_copy_from_protected_rejected(self):
        ok, reason = decide(files=files(
            entry("src/sakui_copy.rs", status="copied", add=120, dele=0,
                  prev="src/sakui.rs"),
        ))
        self.assertFalse(ok)
        self.assertIn("src/sakui.rs", reason)

    def test_copy_into_protected_rejected(self):
        ok, _ = decide(files=files(
            entry("src/proof.rs", status="copied", prev="src/draft.rs"),
        ))
        self.assertFalse(ok)

    def test_move_of_protected_rejected(self):
        ok, _ = decide(files=files(
            entry("src/moved/proof.rs", status="renamed", prev="src/proof.rs"),
        ))
        self.assertFalse(ok)

    def test_delete_protected_rejected(self):
        ok, _ = decide(files=files(
            entry("SEMANTICS.md", status="removed", add=0, dele=200),
        ))
        self.assertFalse(ok)

    def test_rename_away_from_workflow_rejected(self):
        ok, _ = decide(files=files(
            entry("docs/ci-notes.md", status="renamed",
                  prev=".github/workflows/ci.yml"),
        ))
        self.assertFalse(ok)

    def test_guard_config_changes_rejected(self):
        for name in sorted(guard.GUARD_CONFIG_PATHS):
            ok, reason = decide(files=files((name,)))
            self.assertFalse(ok, f"{name} must not auto-merge")
            self.assertIn("protected path", reason)

    def test_rename_away_from_guard_config_rejected(self):
        ok, _ = decide(files=files(
            entry("scripts/autoloop/guard_v2.py", status="renamed",
                  prev="scripts/autoloop/guard.py"),
        ))
        self.assertFalse(ok)

    def test_ordinary_rename_accepted(self):
        ok, reason = decide(files=files(
            entry("src/explain2.rs", status="renamed", add=3, dele=1,
                  prev="src/explain.rs"),
        ))
        self.assertTrue(ok, reason)

    def test_ordinary_copy_accepted(self):
        ok, reason = decide(files=files(
            entry("src/explain_copy.rs", status="copied", add=60, dele=0,
                  prev="src/explain.rs"),
        ))
        self.assertTrue(ok, reason)

    def test_ordinary_new_module_accepted(self):
        ok, reason = decide(files=files(
            entry("src/new_module.rs", status="added", add=80, dele=0),
        ))
        self.assertTrue(ok, reason)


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
