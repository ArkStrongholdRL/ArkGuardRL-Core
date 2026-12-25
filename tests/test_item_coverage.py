from pathlib import Path
import unittest

from tools import coverage


class ItemCoverageTest(unittest.TestCase):
    def setUp(self):
        rules = coverage.load_rules(Path(__file__).resolve().parents[1] / "crates/act3/src")
        self.audit = coverage.Coverage({}, rules, {"future_buff"}, set())

    def test_registered_key_does_not_depend_on_a_literal_or_an_item_id(self):
        status, _ = self.audit.classify("items", "key", "prep_end_act_bond", "new_item", {})
        self.assertEqual(status, "OK")

    def test_unknown_consumable_is_flagged_even_if_mentioned_in_rust(self):
        for kind in ("consume_on_equip", "consume_on_equip_or_delayed"):
            status, _ = self.audit.classify("items", "key", "future_buff", "new_item", {"kind": kind})
            self.assertEqual(status, "CHECK")

    def test_item_registry_does_not_mask_a_missing_commander_rule(self):
        status, _ = self.audit.classify("effects", "key", "prep_end_act_bond", "new_skill",
                                        {"effectType": "BAND_SKILL"})
        self.assertEqual(status, "CHECK")
