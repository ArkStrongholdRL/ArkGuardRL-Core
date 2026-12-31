#!/usr/bin/env python3
"""Show the net Node changes, Core entry points and upstream test paths.

    python3 tools/audit_upstream.py "$SP_REPO" NEW [--old OLD]

Only committed trees in the local checkout are read. OLD defaults to Core's
pinned Stronghold Protocol commit. A rename lists both sides for review.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[1]


def reference_commit():
    return json.loads((ROOT / "crates/act3/data/reference.json").read_bytes())["stronghold_protocol"]


def git(repo, *args):
    # A partial clone can otherwise fetch objects during a read.
    return subprocess.check_output(
        ["git", "-C", repo, *args],
        env=dict(os.environ, GIT_NO_LAZY_FETCH="1", GIT_ALLOW_PROTOCOL=""),
    )


def resolve(repo, rev):
    return git(repo, "rev-parse", "--verify", "--end-of-options", rev + "^{commit}").decode().strip()


def routes():
    # Keep the human and CLI navigation in one table. A trailing slash denotes a directory.
    doc = (ROOT / "docs/upstream/architecture.md").read_text(encoding="utf-8")
    rows = re.findall(r"^\| *`([^`|\n]+)` *\| *([^|\n]+)\| *(.+?) *\| *$", doc, re.M)
    if not rows:
        raise ValueError("cannot find Node routes in docs/upstream/architecture.md")
    return sorted(rows, key=lambda row: len(row[0]), reverse=True)


def audit(repo, old, new):
    old, new = resolve(repo, old), resolve(repo, new)
    if git(repo, "merge-base", old, new).decode().strip() != old:
        raise ValueError("OLD must be an ancestor of NEW")
    diff = git(repo, "diff", "--name-status", "--no-renames", "--no-ext-diff", "-z", old, new, "--")
    fields = iter(diff.decode(errors="surrogateescape").split("\0")[:-1])
    hints = routes()
    mapped, unknown, tests, other = [], [], [], []
    for status, path in zip(fields, fields):
        line = f"{status}  {path if path.isprintable() else repr(path)}"
        if path.startswith("test/"):
            tests.append(line)
            continue
        for key, target, check in hints:
            if path == key or (key.endswith("/") and path.startswith(key)):
                mapped.append(f"{line}  →  {target.strip()}  {check}")
                break
        else:
            group = unknown if path.startswith(("server/", "shared/", "data/")) else other
            group.append(line)
    print(f"{old}..{new}")
    for title, group in [("Core 入口提示，需复核", mapped), ("规则与数据待查", unknown),
                         ("上游测试", tests), ("其他变更", other)]:
        if group:
            print(f"\n[{title}] {len(group)}")
            print(*group, sep="\n")
    if not diff:
        print("无文件差异")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("repo", type=Path, help="local Stronghold-Protocol checkout")
    parser.add_argument("new", help="proposed upstream revision")
    parser.add_argument("--old", help="previous revision (default: Core's pinned commit)")
    args = parser.parse_args()
    try:
        audit(args.repo, args.old or reference_commit(), args.new)
    except subprocess.CalledProcessError as exc:
        parser.error(f"git {exc.cmd[3]} failed. Check revisions and local history.")
    except (KeyError, OSError, ValueError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
