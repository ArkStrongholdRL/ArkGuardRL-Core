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
