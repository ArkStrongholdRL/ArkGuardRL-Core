import unittest

from tools.prepare_data import VERSION, training_table


class TrainingTableTest(unittest.TestCase):
    def setUp(self):
        self.pool = [dict(charId='b', skill=2), dict(charId='a', skill=1)]
        self.full = dict(version=VERSION, pool='all', tokens={'all': 1}, tiers={
            tier: dict(slots=[tier], cands=[
                dict(charId='a', skillIndex=0), dict(charId='b', skillIndex=0),
                dict(charId='b', skillIndex=1)])
            for tier in ('5', '6')})

    def test_pool_order_and_one_based_skill_for_each_tier(self):
        small = training_table(self.full, self.pool)
        self.assertEqual(small['pool'], 'diy_pool.json')
        self.assertEqual(small['tokens'], {})
        for tier in ('5', '6'):
            original = self.full['tiers'][tier]['cands']
            self.assertEqual(len(original), 3)
            self.assertEqual(small['tiers'][tier]['cands'], [original[2], original[0]])
            self.assertEqual(small['tiers'][tier]['slots'], [tier])

    def test_missing_skill_in_one_tier(self):
        self.full['tiers']['6']['cands'].pop()
        with self.assertRaisesRegex(ValueError, 'Missing DIY candidate in tier 6'):
            training_table(self.full, self.pool)

    def test_duplicate_key_rejected(self):
        with self.assertRaisesRegex(ValueError, 'duplicate DIY pool'):
            training_table(self.full, self.pool * 2)
        self.full['tiers']['5']['cands'] *= 2
        with self.assertRaisesRegex(ValueError, 'Duplicate DIY candidate'):
            training_table(self.full, self.pool)

    def test_requires_full_current_table(self):
        for bad in (dict(version='old'), dict(pool='small')):
            with self.assertRaisesRegex(ValueError, 'full DIY table'):
                training_table(self.full | bad, self.pool)
