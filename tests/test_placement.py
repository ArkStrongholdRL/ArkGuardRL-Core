import os
import unittest

from arkguardrl_core.act3 import Act3Env


@unittest.skipUnless(os.environ.get("ACT3_TEST_DATA"), "set ACT3_TEST_DATA to the Act3 data directory")
class PlacementTest(unittest.TestCase):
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
