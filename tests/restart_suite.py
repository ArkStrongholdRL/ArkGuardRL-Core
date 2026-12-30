"""Training process only. Do not load a LiveEngine here."""
import os
from pathlib import Path
import random
import unittest

import numpy as np

from tools.restart_pool import Act3Env, SCHEMA, VERSION, collect, live_entries, replay, sample, signature
from tools.restart_train import act, rollout, update
from tests.bench_suite import snapshot


def cases():
    for r, kind in [(12, 'C'), (13, 'C'), (14, 'A')]:
        yield dict(round=r, game='one', split='train', id=str(r), kind=kind, gameData=VERSION,
                   schema=SCHEMA, tags=['boss'] if r == 14 else [], failed=r == 14, state=snapshot(r), stats={})


class PoolTest(unittest.TestCase):
    def test_split_and_window(self):
        rows = list(cases())
        pool = list(live_entries(rows))
        self.assertEqual([x['round'] for x in pool], [12, 13, 14])
        self.assertEqual(sample(pool, 'placement', random.Random(2))['round'], 14)
        self.assertEqual(list(live_entries(rows[:-1])), [])
        rows[-1]['baseline'] = {'loss': 4}
        self.assertEqual(list(live_entries(rows + [dict(rows[-1], kind='B', truth={'loss': 0})])), [])
        rows[0]['split'] = 'eval'
        self.assertEqual(list(live_entries(rows)), [])

    def test_gradient(self):
        weights = {}
        self.assertEqual(update(weights, [(1, {'buy': .5}), (0, {'buy': -.5})], .1), .5)
        self.assertAlmostEqual(weights['buy'], .05)
        update(weights, [(.1, {'sell': 1})] * 4, .1)
        self.assertEqual(weights, {'buy': .05})

    @unittest.skipUnless(os.getenv('ACT3_TEST_DATA'), 'set ACT3_TEST_DATA')
    def test_live_screen_and_checkpoint(self):
        env = Act3Env(os.environ['ACT3_TEST_DATA'])
        screen = snapshot()
        screen['self']['hand'][0] = dict(kind='token', uid=2, ownerUid=1, id='token_10009_weedy_cannon', count=1)
        start = dict(mid=True, round=9, screen=screen)
        env.reset(1, start=start, placement='external')
        self.assertEqual(env.describe()['stage'], screen['match']['stageId'])
        self.assertEqual(env.describe()['funds'], 10)
        saved = env.save()
        env.step(0)
        first = signature(env)
        env.load(saved)
        obs, _ = env.step(0)
        self.assertEqual(signature(env), first)
        self.assertEqual(obs['placement']['round'], 9)
        self.assertIn(2, [t['uid'] for t in obs['placement']['summons']])
        with self.assertRaisesRegex(RuntimeError, 'start.screen'):
            env.reset(1, start=dict(start, round=10), placement='external')

    @unittest.skipUnless(os.getenv('ACT3_TEST_DATA'), 'set ACT3_TEST_DATA')
    def test_sim_prefix_and_group(self):
        root = Path(os.environ['ACT3_TEST_DATA'])
        if not (root / 'models/formation-v2.genrs').exists():
            self.skipTest('requires formation-v2.genrs')
        env = Act3Env(root)
        from arkguardrl_core._act3 import Act3Formation
        model = Act3Formation(str(root / 'models/formation-v2.genrs'))
        reset = dict(seed=7, start=dict(mid=True, round=13, diy=[], disabled=[], lp=20,
                                       pieces=[dict(id='chess_char_4_05_a', at='field')]))
        pool = list(collect(env, reset, lambda obs, view: 0, model))
        self.assertEqual([r['task'] for r in pool], ['placement', 'econ'])
        for item in pool:
            replay(env, item)
            saved = env.save()
            value, gradient = rollout(env, saved, item, model, {}, np.random.default_rng(1), act)
            self.assertTrue(np.isfinite(value))
            self.assertTrue(gradient)
            broken = dict(item, signature='wrong')
            with self.assertRaisesRegex(ValueError, 'state drift'):
                replay(env, broken)
