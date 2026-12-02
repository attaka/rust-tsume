#!/usr/bin/env python3
"""Auto-merge guard for rust-tsume autoloop PRs.

Exit 0 only when the PR is safe to merge under AUTOLOOP.md:
- label `autoloop`, not `needs-human`, not draft
- every CI check green
- <= 300 changed lines, <= 5 files, no deleted files
- no added `#[ignore]` or `unsafe`
- .github/workflows/**, LICENSE*, Cargo.toml untouched
"""
import json
import subprocess
import sys

REPO = "attaka/rust-tsume"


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
    if info.get("isDraft"):
        print("draft")
        return 1
    if "autoloop" not in labels:
        print("missing autoloop label")
        return 1
    if "needs-human" in labels:
        print("needs-human")
        return 1

    rc, _ = gh(["pr", "checks", str(pr), "--repo", REPO])
    if rc != 0:
        print("checks not all green")
        return 1

    rc, out = gh(["api", f"repos/{REPO}/pulls/{pr}/files?per_page=100"])
    if rc != 0:
        print("cannot list files")
        return 1
    files = json.loads(out)
    if len(files) > 5:
        print(f"too many files: {len(files)}")
        return 1
    changed = sum(f.get("additions", 0) + f.get("deletions", 0) for f in files)
    if changed > 300:
        print(f"too many changed lines: {changed}")
        return 1
    for f in files:
        name = f["filename"]
        if f.get("status") == "removed":
            print(f"deletes {name}")
            return 1
        if name.startswith(".github/workflows/") or name.startswith("LICENSE"):
            print(f"protected file: {name}")
            return 1
        if name == "Cargo.toml":
            print("Cargo.toml is human-only")
            return 1

    rc, patch = gh(["pr", "diff", str(pr), "--repo", REPO])
    if rc != 0:
        print("cannot read diff")
        return 1
    added = [ln for ln in patch.splitlines() if ln.startswith("+") and not ln.startswith("+++")]
    for ln in added:
        if "#[ignore]" in ln or ln.strip().startswith("unsafe "):
            print(f"forbidden addition: {ln.strip()[:80]}")
            return 1

    print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
