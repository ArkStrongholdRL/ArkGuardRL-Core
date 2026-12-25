from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from tools import audit_upstream


class AuditUpstreamTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name)
        self.git("init", "-q", "-b", "main")
        self.git("commit", "--allow-empty", "-qm", "baseline")
        self.git("tag", "old")

    def git(self, *args):
        subprocess.run(["git", "-C", self.repo, "-c", "user.name=Test",
                        "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false",
                        *args], check=True, capture_output=True)

    def audit(self, new="HEAD", old="old"):
        return subprocess.run([sys.executable, audit_upstream.__file__, self.repo, new, "--old", old],
                              capture_output=True, text=True)

    def test_audit_includes_transient_changes_merge_and_other_paths(self):
        self.git("switch", "-qc", "topic")
        paths = ["server/match/effectsMeta.js", "shared/itemRules.js", "server/sim/content/items.js",
                 "data/effects.json", "test/items/example.js", "new dir/a file.js"]
        for name in paths:
            path = self.repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("first")
        self.git("add", ".")
        self.git("commit", "-qm", "add rules")
        self.git("mv", paths[-1], "shared/new.js")
        self.git("rm", paths[0])
        self.git("commit", "-qm", "move and remove")
        self.git("switch", "-q", "main")
        self.git("merge", "--no-ff", "-qm", "merge rules", "topic")
        (self.repo / "ignored.txt").write_text("uncommitted")

        result = self.audit()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("3 commits, 7 paths", result.stdout)
        for path in paths + ["shared/new.js"]:
            self.assertIn(path, result.stdout.splitlines())
        self.assertRegex(result.stdout, r"effectsMeta.js\n  A  \w+ add rules\n  D  \w+ move and remove")
        self.assertIn("merge rules", result.stdout)
        self.assertIn("[other]", result.stdout)
        self.assertNotIn("ignored.txt", result.stdout)

    def test_invalid_range_does_not_report_clean_audit(self):
        self.git("commit", "--allow-empty", "-qm", "more")
        self.assertIn("more", self.audit().stdout)
        self.assertNotEqual(self.audit(old="HEAD", new="old").returncode, 0)
        self.assertNotEqual(self.audit(new="missing").returncode, 0)
        self.assertIn("0 commits, 0 paths", self.audit(new="old").stdout)
        self.assertRegex(audit_upstream.reference_commit(), r"^[0-9a-f]{40}$")
