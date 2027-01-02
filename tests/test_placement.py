import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

from arkguardrl_core.act3 import Act3Env


def load_tests(loader, tests, pattern):
    # Restarts share the training engine. Never initialize LiveEngine in this process.
    from tests import restart_suite
    tests.addTests(loader.loadTestsFromModule(restart_suite))
    return tests


def fight_matches(env):
    """Recorded layouts: a timeout, clean and leaking rounds in the first match, Final Assault in the second."""
    ids = ["4_03", "5_03", "3_03", "4_10", "4_05", "4_22", "5_16", "4_07"]
    matches = []
    for number in (5, 14):
        obs, done = env.reset(1, placement="external", start=dict(
            mid=True, round=number, level=6, lp=30, diy=[], disabled=[], layers=dict(yanShip=300),
            pieces=[dict(id=f"chess_char_{i}_a", golden=True, at="field") for i in ids]))
        while obs is not None:
            request = obs.get("placement")
            obs, done = env.place(request["current"], request["request_id"]) if request else env.step(0)
        done["result"].pop("pickMs", None)  # Wall-clock time varies across runs.
        matches.append(done)
    return matches


@unittest.skipUnless(os.environ.get("ACT3_TEST_DATA"), "set ACT3_TEST_DATA to the Act3 data directory")
class PlacementTest(unittest.TestCase):
    def hidden_start(self):
        return dict(mid=True, round=15, hidden="boss_8", lp=12, diy=[], disabled=[],
                    pieces=[dict(id="chess_char_4_03_a", at="field")])

    def test_hidden_start(self):
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        for key, value in (("round", 16), ("round", "15"), ("hidden", "bad"), ("hidden", 123)):
            with self.subTest(key=key, value=value), self.assertRaisesRegex(RuntimeError, f"start[.]{key}"):
                env.reset(1, start={**self.hidden_start(), key: value}, placement="external")
        obs, _ = env.reset(1, start=self.hidden_start(), placement="external")
        while obs is not None and "placement" not in obs:
            obs, _ = env.step(0)
        request = obs["placement"]
        self.assertEqual(request["round"], 15)
        self.assertEqual(request["state"]["bossId"], "boss_8")
        self.assertTrue(request["state"]["hidden"])
        obs, done = env.place(request["current"], request["request_id"])
        self.assertIsNone(obs)
        self.assertEqual(done["result"]["fa"], 1)
        self.assertEqual(done["result"]["faEndLp"], 12)
        self.assertTrue(done["result"]["hid"])

    def test_battle_seed_refights_a_saved_layout(self):
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        ids = ["4_03", "5_03", "3_03", "4_10", "4_05", "4_22", "5_16", "4_07"]
        # A normal round with a board that leaks, and Final Assault.
        for number, level, field in ((5, 3, ids[:3:2]), (14, 6, ids)):
            with self.subTest(round=number):
                start = dict(mid=True, round=number, level=level, lp=30, diy=[], disabled=[],
                             pieces=[dict(id=f"chess_char_{i}_a", golden=True, at="field") for i in field])
                env.pool.reset(0, 1, "band_bonus", None, json.dumps(start), "external", None, max_rounds=1)
                obs, _ = env._next()
                while "placement" not in obs:
                    obs, _ = env.step(0)
                state = env.save()

                def fight(*seed):
                    obs, _ = env.load(state)
                    request = obs["placement"]
                    obs, done = env.place(request["current"], request["request_id"], *seed)
                    self.assertIsNone(obs)
                    return done["rounds"][-1]

                default = fight()
                self.assertEqual(fight(None), default)
                self.assertEqual(fight(1), default)  # The match's own seed is the default stream.
                reseeded = [fight(seed) for seed in (2, 3, 4)]
                self.assertEqual(fight(2), reseeded[0])
                self.assertTrue(any(row["fight"] != default["fight"] for row in reseeded))
                for row in reseeded:
                    self.assertEqual({**row, "fight": None, "lpAfter": None, "layersAfter": None},
                                     {**default, "fight": None, "lpAfter": None, "layersAfter": None})
                self.assertEqual(fight(), default)  # A seed lasts for one fight.

    def test_bond_token_layers_reach_999(self):
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        for layers in (299, 300, 301, 999):
            with self.subTest(layers=layers):
                obs, _ = env.reset(1, core="yanShip", placement="external", start=dict(
                    mid=True, round=5, diy=[], disabled=[], layers=dict(yanShip=layers), pieces=[dict(id="chess_char_4_03_a", at="field")]))
                token = (obs["ti"][:, 0] == 3) & (obs["ti"][:, 1] == obs["core"][0])
                self.assertEqual(obs["bond"][0, 3], layers)
                self.assertAlmostEqual(float(obs["tf"][token, 3][0]), layers / 100, places=5)

    def test_load_hidden_core(self):
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        start = self.hidden_start()
        env.reset(1, start=start, placement="external")
        saved = env.save()

        def finish(decision):
            obs, _ = decision
            hidden = int(obs["ti"][0, 5])
            while "placement" not in obs:
                obs, _ = env.step(0)
            request = obs["placement"]
            _, done = env.place(request["current"], request["request_id"])
            done["result"].pop("pickMs", None)  # Wall-clock time varies across runs.
            return hidden, request["state"], done

        original = finish(env.load(saved))
        self.assertEqual(finish(env.load(saved, {"hidden": "boss_8"})), original)
        changed = finish(env.load(saved, {"hidden": "boss_16"}))
        self.assertNotEqual(changed[0], original[0])
        self.assertEqual(changed[1]["bossId"], "boss_16")
        self.assertNotEqual(changed[1]["wave"]["id"], original[1]["wave"]["id"])
        self.assertEqual(changed[2]["result"]["hcBoss"], "boss_16")
        self.assertEqual(changed, finish(env.reset(1, start=dict(start, hidden="boss_16"), placement="external")))

    def test_load_hidden_validation_and_round_start(self):
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        env.reset(1, start=dict(round=15, hidden="boss_8", diy=[]), placement="external")
        saved = env.save()
        for value in ("bad", "boss_1", 123):
            with self.subTest(hidden=value), self.assertRaisesRegex(RuntimeError, "start[.]hidden"):
                env.load(saved, {"hidden": value})
        for key in ("diy", "disabled", "stage", "boss", "mid"):
            with self.subTest(key=key), self.assertRaisesRegex(RuntimeError, f"start[.]{key}: only for a fresh match"):
                env.load(saved, {"hidden": "boss_16", key: None})
        obs, _ = env.load(saved, dict(hidden="boss_16", round=15, seed=7))
        self.assertEqual(obs["ti"][0, 5], 6)
        obs, _ = env.load(saved)
        self.assertEqual(obs["ti"][0, 5], 1)

    def v2_path(self):
        path = Path(os.environ["ACT3_TEST_DATA"]) / "models/formation-v2.genrs"
        if not path.is_file():
            self.skipTest("requires formation-v2.genrs")
        return path

    def test_external_request_keeps_summons(self):
        path = self.v2_path()
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        from arkguardrl_core._act3 import Act3Formation
        model = Act3Formation(str(path))
        start = dict(mid=True, round=4, diy=[], disabled=[],
                     pieces=[dict(id="chess_char_4_05_a", at="field")])
        obs, _ = env.reset(1, start=start, placement="external")
        while obs is not None and "placement" not in obs:
            obs, _ = env.step(0)
        request = obs["placement"]
        flat = dict(request["state"], summons=request["summons"])
        expected = json.loads(model.place(json.dumps(flat)))["plan"]
        self.assertIn(request["summons"][0]["uid"], [row[0] for row in expected])
        self.assertEqual(json.loads(model.place(json.dumps(request)))["plan"], expected)

    def test_default_uses_v2(self):
        path = self.v2_path()
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        from arkguardrl_core._act3 import Act3Formation
        self.assertEqual(Act3Formation(str(path)).version, os.environ["ECON_VERSION"])
        env.register_placement("v2", path)

        def run(policy):
            obs, done = env.reset(1, start=self.hidden_start(), placement=policy)
            while obs is not None:
                obs, done = env.step(0)
            self.assertEqual(done["placement_fallbacks"], 0)
            self.assertEqual([r["round"] for r in done["placements"]], [15])
            return done["placements"]

        self.assertEqual(run(None), run("v2"))

    def test_battle_stats_only_add_a_record(self):
        data = os.environ["ACT3_TEST_DATA"]
        off = fight_matches(Act3Env(data))
        with self.assertRaisesRegex(RuntimeError, "other load options"):
            Act3Env(data, battle_stats=True)
        # The switch holds for a whole process.
        code = ("import json, sys; from arkguardrl_core.act3 import Act3Env; from tests.test_placement import fight_matches; "
                "print(json.dumps(fight_matches(Act3Env(sys.argv[1], battle_stats=True))))")
        on = json.loads(subprocess.run([sys.executable, "-c", code, data], cwd=Path(__file__).parents[1],
                                       check=True, capture_output=True, text=True).stdout)
        seen, uncounted = set(), 0
        for fight in (r["fight"] for match in on for r in match["rounds"]):
            stats = fight.pop("stats")
            leaks, kills = stats["leaks"], stats["kills"]
            self.assertTrue(stats["units"] and kills)
            self.assertTrue(all(0 <= x["hp"] <= 1 for x in leaks + stats["units"]))
            self.assertTrue(all(x["dist"] is None or x["dist"] >= 0 for x in kills))
            uncounted += sum(not x["counted"] for x in kills)
            if "win" in fight:
                seen.add("leader")
                continue
            self.assertEqual([x["id"] for x in leaks if x["counted"]], [x[0] for x in fight["leaked"]])
            self.assertEqual(sum(x["counted"] for x in kills), fight["killed"])
            if fight["deaths"]:  # Counts operators only, so a fallen summon alone leaves it at zero.
                self.assertTrue(any(x["first_death"] is not None for x in stats["units"]))
            seen.add("timeout" if any(x["timeout"] for x in leaks) else "leak" if leaks else "clean")
        self.assertEqual(seen, {"timeout", "leak", "clean", "leader"})
        self.assertGreater(uncounted, 0)
        self.assertEqual(on, off)

    def test_rehearsal_replays_and_repeats(self):
        path = self.v2_path()
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        with self.assertRaisesRegex(Exception, "candidates 2-64"):
            env.register_placement("bad", path, rehearse=(1, 6))
        env.register_placement("rehearsed", path, rehearse=(8, 3))
        ids = ["chess_char_4_03_a", "chess_char_5_03_a", "chess_char_3_03_a", "chess_char_4_10_a"]

        def run(start, policy, **options):
            obs, done = env.reset(5, start=start, placement=policy, **options)
            while obs is not None:
                obs, done = env.step(0)
            return done

        for number in (13, 14):
            with self.subTest(round=number):
                start = dict(mid=True, round=number, level=6, lp=20, diy=[], disabled=[], layers=dict(ursusShip=200),
                             pieces=[dict(id=i, at="field") for i in ids])
                done = run(start, "rehearsed")
                self.assertTrue(done["result"]["picks"][0][5].startswith("rehearsal:"))
                self.assertEqual(done["placement_fallbacks"], 0)
                again = run(start, "rehearsed")
                self.assertEqual(again["placements"], done["placements"])
                replay = run(start, "recorded", layouts=done["placements"])
                self.assertEqual(replay["rounds"], done["rounds"])

    @unittest.skipUnless(os.environ.get("ACT3_SH_ENV"), "requires sh_env built with legacy-tools")
    def test_fixed_round_only_consumes_successful_batches(self):
        model = str(self.v2_path().resolve())
        Act3Env(os.environ["ACT3_TEST_DATA"])  # Configure game tables for the subprocess.
        roster = dict(op="roster", seed=1, band="band_bonus", start=self.hidden_start())
        batches = [dict(op="fixed_round", ids=ids, models=[model])
                   for ids in ([1, 999], [1, 1], [1, "bad"], [1], [1])]
        stream = "".join(json.dumps(req) + "\n" for req in [roster, *batches])
        output = subprocess.run([os.environ["ACT3_SH_ENV"], "serve", "1"], input=stream,
                                capture_output=True, text=True, check=True, timeout=90)
        ready, snapshot, unknown, duplicate, invalid, success, used = map(json.loads, output.stdout.splitlines())
        self.assertEqual(ready["op"], "ready")
        self.assertEqual(snapshot.get("id"), 1, snapshot)
        for error in (unknown, duplicate, invalid, used):
            self.assertIn("error", error)
        self.assertEqual(success.get("ids"), [1], success)

    def test_restore_rejects_stale_response_without_consuming_new_request(self):
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        start = {"mid": True, "round": 4, "diy": [], "disabled": [],
                 "pieces": [{"id": "chess_char_4_03_a", "at": "field"}]}
        obs, _ = env.reset(1, start=start, placement="external")
        while obs is not None and "placement" not in obs:
            obs, _ = env.step(0)
        self.assertIsNotNone(obs)
        old = obs["placement"]
        obs, _ = env.load(env.save())
        current = obs["placement"]
        self.assertEqual(old["current"], current["current"])
        self.assertNotEqual(old["request_id"], current["request_id"])
        with self.assertRaisesRegex(ValueError, "stale"):
            env.place(old["current"], old["request_id"])
        env.place(current["current"], current["request_id"])

    def test_illegal_response_keeps_board_and_counts_one_fallback(self):
        env = Act3Env(os.environ["ACT3_TEST_DATA"])
        start = {"mid": True, "round": 4, "diy": [], "disabled": [],
                 "pieces": [{"id": "chess_char_4_03_a", "at": "field"}]}
        obs, result = env.reset(137, start=start, placement="external")
        first = changed = None
        while obs is not None:
            if "placement" not in obs:
                obs, result = env.step(0)
                continue
            request = obs["placement"]
            plan = request["current"]
            if first is None:
                first = plan
                self.assertTrue(first)
                plan = []  # well-formed but missing the fielded operator
            elif changed is None:
                changed = [row.copy() for row in plan]
                changed[0][2] = "RIGHT" if changed[0][2] != "RIGHT" else "LEFT"
                plan = changed
            obs, result = env.place(plan, request["request_id"])
            if changed is None and obs is not None:
                obs, result = env.load(env.save())
        self.assertEqual(result["placement_fallbacks"], 1)
        self.assertEqual(result["placements"][0]["plan"], first)
        self.assertIn("illegal:", result["placements"][0]["fallback"])
        self.assertIsNotNone(changed)
        self.assertEqual(result["placements"][1]["plan"], changed)

        obs, replay = env.reset(137, start=start, placement="recorded", layouts=result["placements"])
        while obs is not None:
            obs, replay = env.step(0)
        self.assertEqual(replay["rounds"], result["rounds"])
        self.assertEqual(replay["placement_fallbacks"], 0)
