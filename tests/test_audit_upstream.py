from pathlib import Path
import re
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
        self.git("init", "-q")
        (self.repo / "old file.js").write_text("original")
        self.git("add", ".")
        self.git("commit", "-qm", "baseline")
        self.git("tag", "old")

    def git(self, *args):
        subprocess.run(["git", "-C", self.repo, "-c", "user.name=Test",
                        "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false",
                        *args], check=True, capture_output=True)

    def audit(self, new="HEAD", old="old"):
        return subprocess.run([sys.executable, audit_upstream.__file__, self.repo, new, "--old", old],
                              capture_output=True, text=True)

    def test_core_routes_exist(self):
        src = audit_upstream.ROOT / "crates/act3/src"
        seen = set()
        for node, target, _ in audit_upstream.routes():
            with self.subTest(node=node):
                self.assertNotIn(node, seen)
                seen.add(node)
                paths = re.findall(r"`([^`]+)`", target)
                self.assertTrue(paths, target)
                for path in paths:
                    self.assertTrue((src / path).exists(), path)

    def test_net_diff_and_routes(self):
        for name in ("server/unmapped.js", "server/sim/content/bosses.js", "server/match/player/round.js",
                     "data/versions/example/config.json", "test/sample.js", "transient.js"):
            path = self.repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("new")
        self.git("add", ".")
        self.git("commit", "-qm", "add rules")
        self.git("mv", "old file.js", "new file.js")
        self.git("rm", "transient.js")
        self.git("commit", "-qm", "move and remove")
        (self.repo / "test/uncommitted.js").write_text("uncommitted")

        result = self.audit()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertRegex(result.stdout, r"server/sim/content/bosses\.js .*sim/content/bosses\.rs")
        self.assertRegex(result.stdout, r"server/match/player/round\.js .*game/phases\.rs")
        self.assertRegex(result.stdout, r"data/versions/example/config\.json .*→")
        self.assertIn("[规则与数据待查] 1\nA  server/unmapped.js", result.stdout)
        self.assertIn("[上游测试] 1\nA  test/sample.js", result.stdout)
        self.assertIn("D  old file.js", result.stdout)
        self.assertIn("A  new file.js", result.stdout)
        self.assertNotIn("transient", result.stdout)
        self.assertNotIn("uncommitted", result.stdout)

    def test_invalid_range_is_not_a_clean_diff(self):
        self.git("commit", "--allow-empty", "-qm", "more")
        self.assertIn("无文件差异", self.audit().stdout)
        self.assertNotEqual(self.audit(old="HEAD", new="old").returncode, 0)
        self.assertNotEqual(self.audit(new="missing").returncode, 0)
        self.assertRegex(audit_upstream.reference_commit(), r"^[0-9a-f]{40}$")
