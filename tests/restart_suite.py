"""Screen starts and V3 candidates in the training environment."""
import json
import os
from pathlib import Path
import unittest

from arkguardrl_core.act3 import Act3Env
from tests.bench_suite import snapshot
from tools.prepare_data import FORMATION


@unittest.skipUnless(os.getenv('ACT3_TEST_DATA'), 'set ACT3_TEST_DATA')
class RestartTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(os.environ['ACT3_TEST_DATA'])
        self.env = Act3Env(self.root)
        self.screen = snapshot()
        self.start = dict(mid=True, round=9, screen=self.screen)

    def test_screen_and_checkpoint(self):
        env = self.env
        self.screen['self']['hand'][0] = dict(kind='token', uid=2, ownerUid=1, id='token_10009_weedy_cannon', count=1)
        env.reset(1, start=self.start, placement='external')
        self.assertEqual(env.describe()['stage'], self.screen['match']['stageId'])
        saved = env.save()
        obs, _ = env.step(0)
        first = obs['placement']
        self.assertEqual(first['current'], [[1, '9,3', 'RIGHT']])
        self.assertIn(2, [t['uid'] for t in first['summons']])
        env.load(saved)
        obs, _ = env.step(0)
        self.assertEqual(obs['placement']['state'], first['state'])
        with self.assertRaisesRegex(RuntimeError, 'start.screen'):
            env.reset(1, start=dict(self.start, round=10), placement='external')

    def test_quoted_price_and_candidates(self):
        own = self.screen['self']
        own['bonds'] = [dict(bondId='visiShip', layers=80)]
        own['shop']['slots'] = [dict(kind='chess', id='chess_char_2_17_a', price=2)]
        self.start['st'] = dict(counters={'bondaddon:visi:disc': 1})
        for funds in (1, 2):
            own['funds'] = funds
            self.env.reset(3, start=self.start, placement='external')
            choices = [a[0] for a in self.env.describe()['candidates']]
            self.assertEqual('buy' in choices, funds == 2)
        self.env.step(choices.index('buy'))
        self.assertEqual(self.env.describe()['funds'], 0)

    def test_keep_does_not_relayout(self):
        env = self.env
        self.screen['self']['lp'] = 1
        env.reset(1, start=dict(self.start, keep=True), placement='external')
        _, done = env.step(0)
        self.assertEqual(done['rounds'][0]['board'][0][2:5], [9, 3, 'RIGHT'])

    def test_screen_purchase_resumes_regular_layout(self):
        self.screen['self']['shop']['slots'] = [dict(kind='chess', id='chess_char_2_17_a', price=2)]
        self.env.reset(3, start=self.start, placement='external')
        choices = [a[0] for a in self.env.describe()['candidates']]
        self.env.step(choices.index('buy'))
        obs, _ = self.env.step(0)
        self.assertNotEqual(obs['placement']['current'], [[1, '9,3', 'RIGHT']])

    def test_portable_summons_and_hidden_boss(self):
        start = dict(mid=True, round=12, hidden='boss_8', disabled=[], diy=[], lp=20, level=5,
                     pieces=[dict(id='chess_char_3_14_a', golden=True, at='field', summons=True),
                             dict(id='chess_char_4_05_a', at='field', summons=True)])
        self.env.reset(137, start=start, placement='external')
        self.assertNotIn('hidden', self.env.describe())
        public = json.loads(self.env.pool.describe(0, for_start=True))
        self.assertEqual(public['hidden'], 'boss_8')
        self.assertIsNone(public['prepStartLayers'])
        obs, _ = self.env.step(0)
        summons = obs['placement']['summons']
        self.assertCountEqual([s['id'] for s in summons], ['token_10028_vigil_wolf', 'token_10009_weedy_cannon'])
        self.assertEqual(len({s['own'] for s in summons}), 2)

    def test_prepared_candidates(self):
        path = self.root / FORMATION
        if not path.is_file():
            self.skipTest('requires native weights')
        env = self.env
        env.register_placement('candidate', path)
        env.reset(1, start=self.start, placement='external')
        obs, _ = env.step(0)
        req = obs['placement']
        answer = env.propose('candidate', req['request_id'])
        self.assertIn('alternatives', answer)
        self.assertEqual(env.describe()['request_id'], req['request_id'])
        with self.assertRaisesRegex((RuntimeError, ValueError), 'stale'):
            env.propose('candidate', req['request_id'] + 1)
        from arkguardrl_core._act3 import Act3Formation
        bare = json.loads(Act3Formation(str(path)).place(json.dumps(dict(req, alternatives=True))))
        self.assertIn('alternatives', bare)
        env.place(answer['plan'], req['request_id'])

    def test_drafted_command_survives_portable_start(self):
        env = self.env
        env.reset(137, band='band_random', start={'diy': []}, placement='builtin')
        self.assertEqual(env.describe()['phase'], 'card')
        env.step(0)
        before = json.loads(env.pool.describe(0, for_start=True))
        self.assertEqual(before['phase'], 'econ')
        command = before['command']
        self.assertTrue(command['effectId'])
        self.assertIn('usesLeft', command)
        start = dict(round=before['r'], mid=True, diy=[], command=command)
        env.reset(325, band='band_random', start=start, placement='builtin')
        after = json.loads(env.pool.describe(0, for_start=True))
        self.assertEqual(after['phase'], 'econ')
        self.assertEqual(after['command'], command)

    def test_one_round_stops_after_next_prep_start(self):
        pool = self.env.pool
        with self.assertRaises(ValueError):
            pool.reset(0, 137, max_rounds=0)
        start = dict(round=4, mid=True, lp=20, disabled=[], diy=[],
                     pieces=[dict(id='chess_char_4_05_a', at='hand', summons=True)])
        pool.reset(0, 137, start=json.dumps(start), placement='builtin', max_rounds=1)
        batch, _, errors = pool.recv()
        self.assertFalse(errors)
        self.assertEqual(len(self.env.describe()['hand']), 1)
        while batch:
            pool.act([0], [0])
            batch, done, errors = pool.recv()
            self.assertFalse(errors)
        result = json.loads(done[0][1])
        self.assertIsNone(result['result'])
        self.assertEqual(len(result['rounds']), 1)
        self.assertIsNotNone(result['rounds'][0]['nextPrepLayers'])
