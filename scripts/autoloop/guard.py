#!/usr/bin/env python3
"""Auto-merge guard for rust-tsume autoloop PRs.

Exit 0 only when the PR is safe to merge under AUTOLOOP.md:
- label `autoloop`, not `needs-human`, not draft
- local gate passed for the exact PR head SHA
- <= 300 changed lines, <= 5 files, no deleted files
- no added `#[ignore]` or `unsafe`
- .github/workflows/**, LICENSE*, Cargo.toml untouched
- no protected path touched (see PROTECTED_PATHS): semantics and
  verdict-core changes are never auto-merged, whatever the labels
  say. They require an independent review and a manual merge.

The protected-path decision is made from the PR's own file list,
never from labels: the `needs-human` label is applied by the PR
author (self-report), and PR #83 -- a sakui semantics change --
reached main with no label and no independent review.

Both sides of a rename/copy are checked: the files API reports the
new path in `filename` and the old path in `previous_filename`, and
checking `filename` alone let a PR rename a protected file away
(src/sakui.rs -> src/sakui_impl.rs) and pass. The module-directory
form of a protected file (src/sakui/** for src/sakui.rs) and the
guard's own configuration files (see GUARD_CONFIG_PATHS) are
protected for the same reason.
"""
import json
import subprocess
import sys
from pathlib import Path

REPO = "attaka/rust-tsume"
ROOT = Path(__file__).resolve().parents[2]

# Paths whose changes can alter verdicts or the semantics they rest
# on. A PR touching any of these is never auto-merged by the
# supervisor; it waits for an independent review and a manual merge.
PROTECTED_PATHS = {
    # Semantics definitions
    "SEMANTICS.md",
    "SOUNDNESS.md",
    "GHI.md",
    # Sakui verification and nominal (modulo) counting
    "src/sakui.rs",
    "src/mudaai.rs",
    # Search cores and proven-bound machinery
    "src/dfpn.rs",
    "src/tt_dfpn.rs",
    "src/shortest.rs",
    "src/shortest_tt.rs",
    # Proof / disproof certificates and the reference oracle
    "src/proof.rs",
    "src/proofpieces.rs",
    "src/oracle.rs",
    "src/soundness.rs",
}

# The guard's own configuration. A PR that rewrites the protected
# list, the guard, or the pipeline that runs it must never be merged
# by that same pipeline without a human looking at it.
GUARD_CONFIG_PATHS = {
    "scripts/autoloop/guard.py",
    "scripts/autoloop/supervisor.sh",
    "scripts/autoloop/local_gate.sh",
}


def _protected_reason(path):
    """Why `path` is never auto-merged, or None if it is unprotected."""
    if path in PROTECTED_PATHS or path in GUARD_CONFIG_PATHS:
        return f"protected path (independent review required): {path}"
    # Module-directory form of a protected file: src/sakui.rs can be
    # reorganised into src/sakui/mod.rs plus siblings, so everything
    # under the directory named after a protected file is protected.
    for protected in PROTECTED_PATHS:
        if protected.endswith(".rs") and path.startswith(protected[:-3] + "/"):
            return f"protected path (independent review required): {path}"
    return None


def _human_only_reason(path):
    """Why `path` is human-only (workflows, licenses, manifest)."""
    if path.startswith(".github/workflows/") or path.startswith("LICENSE"):
        return f"protected file: {path}"
    if path == "Cargo.toml":
        return "Cargo.toml is human-only"
    return None


def evaluate(labels, is_draft, gate_exists, files, added_lines):
    """Pure auto-merge decision. Returns (ok, reason).

    `files` is the pulls/{n}/files API payload (dicts with
    `filename`, `status`, `additions`, `deletions`, and -- for
    renames and copies -- `previous_filename`); `added_lines`
    is the added lines of the PR diff (lines starting with '+').
    """
    if is_draft:
        return False, "draft"
    if "autoloop" not in labels:
        return False, "missing autoloop label"
    if "needs-human" in labels:
        return False, "needs-human"
    if not gate_exists:
        return False, "no local gate for the PR head"
    if len(files) > 5:
        return False, f"too many files: {len(files)}"
    changed = sum(f.get("additions", 0) + f.get("deletions", 0) for f in files)
    if changed > 300:
        return False, f"too many changed lines: {changed}"
    for f in files:
        name = f["filename"]
        # Check BOTH sides of a rename/copy. The files API reports
        # the new path in `filename` and the old path in
        # `previous_filename`; checking `filename` alone let a PR
        # rename a protected file away and pass the guard.
        paths = [name]
        prev = f.get("previous_filename")
        if prev:
            paths.append(prev)
        for path in paths:
            reason = _protected_reason(path) or _human_only_reason(path)
            if reason:
                return False, reason
        if f.get("status") == "removed":
            return False, f"deletes {name}"
    for ln in added_lines:
        # Strip the diff '+' marker first: checking the raw line would
        # only ever match an `unsafe` written at column 0.
        code = ln[1:].strip() if ln.startswith("+") else ln.strip()
        if "#[ignore]" in ln or code.startswith("unsafe ") or code.startswith("unsafe{"):
            return False, f"forbidden addition: {ln.strip()[:80]}"
    return True, "ok"


def gh(args):
    p = subprocess.run(["gh", *args], capture_output=True, text=True)
    return p.returncode, p.stdout


def main(pr):
    rc, out = gh(["pr", "view", str(pr), "--repo", REPO,
                  "--json", "labels,isDraft,state"])
    if rc != 0:
        print(f"cannot read PR #{pr}")
        return 1
    info = json.loads(out)
    labels = {l["name"] for l in info.get("labels", [])}

    # Local gate is authoritative for autoloop PRs (CI remains a
    # backstop on main). The key is the exact PR head SHA.
    rc_sha, sha = gh(["pr", "view", str(pr), "--repo", REPO,
                      "--json", "headRefOid", "--jq", ".headRefOid"])
    gate = ROOT / "scripts" / "autoloop" / "gate" / sha.strip()
    gate_exists = rc_sha == 0 and gate.exists()
    if gate_exists:
        print(f"using local gate {gate.name}")

    rc, out = gh(["api", f"repos/{REPO}/pulls/{pr}/files?per_page=100"])
    if rc != 0:
        print("cannot list files")
        return 1
    files = json.loads(out)

    rc, patch = gh(["pr", "diff", str(pr), "--repo", REPO])
    if rc != 0:
        print("cannot read diff")
        return 1
    added = [ln for ln in patch.splitlines() if ln.startswith("+") and not ln.startswith("+++")]

    ok, reason = evaluate(labels, bool(info.get("isDraft")), gate_exists, files, added)
    print(reason)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
