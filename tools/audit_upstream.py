#!/usr/bin/env python3
"""List committed upstream changes by path for a reference upgrade.

    python3 tools/audit_upstream.py "$SP_REPO" NEW [--old OLD]

OLD defaults to Core's pinned reference. NEW must contain OLD in its history.
Every path is shown, including deletes, both sides of renames and changes later
reverted. Merge commits show changes relative to their first parent, so a path
may appear under both a topic commit and its merge. No checkout or fetch.
"""
import argparse
from collections import defaultdict
import os
from pathlib import Path
import re
import subprocess


def reference_commit():
    source = Path(__file__).resolve().parents[1] / "crates/act3/src/command.rs"
    match = re.search(r'const REFERENCE_COMMIT:\s*&str\s*=\s*"([0-9a-f]{40})"', source.read_text(encoding="utf-8"))
    if not match:
        raise ValueError("cannot read REFERENCE_COMMIT from Core; supply --old")
    return match[1]


def git(repo, *args):
    # A partial clone can otherwise fetch missing objects during a read.
    return subprocess.check_output(
        ["git", "-C", repo, *args],
        env=dict(os.environ, GIT_NO_LAZY_FETCH="1", GIT_ALLOW_PROTOCOL=""),
    )


def resolve(repo, rev):
    return git(repo, "rev-parse", "--verify", "--end-of-options", rev + "^{commit}").decode().strip()


def display(text):
    return text if text.isprintable() else repr(text)


def audit(repo, old, new):
    old, new = resolve(repo, old), resolve(repo, new)
    if git(repo, "merge-base", old, new).decode().strip() != old:
        raise ValueError("OLD must be an ancestor of NEW; check revisions and local history")

    # A colon marks each commit header in the status column. Consume the
    # following pathname verbatim, even if it looks like a status or header.
    log = git(repo, "log", "--reverse", "--topo-order", "--diff-merges=first-parent",
              "--no-renames", "--no-color", "--no-show-signature", "--no-notes",
              "--format=:%h %s", "--name-status", "-z", f"{old}..{new}", "--")
    fields = iter(log.decode(errors="surrogateescape").split("\0"))
    changes = defaultdict(list)
    commits = []
    with_paths = set()
    for field in fields:
        if field.startswith(":"):
            commit = field[1:]
            commits.append(commit)
        elif field:
            changes[next(fields)].append((field.strip(), commit))
            with_paths.add(commit)

    print(f"{old}..{new}  {len(commits)} commits, {len(changes)} paths")
    for prefix in ("server/match/", "shared/", "server/sim/", "data/", "test/", ""):
        paths = sorted(p for p in changes if p.startswith(prefix))
        if paths:
            print(f"\n[{prefix or 'other'}]")
        for path in paths:
            print(display(path))
            for status, commit in changes.pop(path):
                print(f"  {status}  {display(commit)}")
    if len(commits) != len(with_paths):
        print("\n[no changed paths]")
        for commit in commits:
            if commit not in with_paths:
                print("  " + display(commit))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("repo", type=Path, help="local Stronghold-Protocol checkout")
    parser.add_argument("new", help="proposed upstream revision")
    parser.add_argument("--old", help="previous revision (default: Core's pinned commit)")
    args = parser.parse_args()
    try:
        audit(args.repo, args.old or reference_commit(), args.new)
    except subprocess.CalledProcessError as exc:
        parser.error(f"git {exc.cmd[3]} failed; check local checkout, revisions and history")
    except (OSError, ValueError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
