"""Live tests run in their own process, separate from Act3Env."""
import json
import os
import unittest

from arkguardrl_core.live import Formation, LiveEngine, VERSION, resource_paths
from tools.stronghold_bench import inspect

NORMAL = ['enemy_1148_dssbr', 'enemy_1148_dssbr_2', 'enemy_1439_dslntf']
LEADER = ['enemy_1251_lysyta', 'enemy_1006_shield_2', 'enemy_9013_acstmk']


def snapshot(r=9):
    row, col = (9, 3) if r == 9 else (11, 7)
    return {'match': dict(round=r, stageId='act3autochess_m10', bossId='boss_1', disabledBonds=[]),
            'config': dict(modeId='mode_single_20'),
            'self': dict(lp=20, funds=10, bandId='band_bonus', deployCap=8, uidBase=100,
                         hand=[None]*10, temp=[None]*5, shop=dict(level=5, slots=[], frozen=False,
                                                                 freeRefreshes=0, upgradePrice=5),
                         nextEnemies=NORMAL if r == 9 else LEADER,
                         board=[dict(kind='chess', id='chess_char_4_05_a', row=row, col=col, uid=1, dir='RIGHT')])}


@unittest.skipUnless(os.getenv('ACT3_LIVE_DATA'), 'set ACT3_LIVE_DATA')
class BenchTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.paths = resource_paths(os.environ['ACT3_LIVE_DATA'])
        cls.engine = LiveEngine(*cls.paths)

    def setUp(self):
        state = snapshot()
        common = dict(round=9, gameData=VERSION, state=state,
                      ledger=dict(needs={}, dirty=[], stats={}, ledgerRound=9))
        self.rows = [dict(t=1000, round=9, decision='enemy preview',
                          result=dict(kinds=NORMAL, template=self.engine.preview(9, NORMAL)['templateId'])),
                     dict(common, decision='prep', action='end', result={}),
                     dict(common, decision='starting battle'),
                     dict(round=9, decision='match end', result=dict(passedRounds=8))]

    def check_round(self, **kwargs):
        return next(inspect(self.rows, self.paths, self.engine, selected=9, **kwargs))

    def test_sold_slots_and_delayed_deployment(self):
        state = self.rows[1]['state']
        state['unread'] = ['self.shop.slots[0].id', 'self.shop.slots[0].price']
        state['self']['shop']['slots'] = [dict(id=None, price=None, sold=True)]
        self.rows.insert(1, dict(round=9, decision='field pending', result=dict(aux=dict(ok=False))))
        self.rows.insert(2, dict(round=9, decision='screen read', funds=25, projectedFunds=10))
        self.assertIsNotNone(self.check_round()[1])
        state['self']['shop']['slots'][0]['sold'] = False
        self.assertEqual(self.check_round()[0]['route'], 'vision')
        state['self']['shop']['slots'][0]['sold'] = True
        state['unread'].append('self.shop.slots[1].id')
        self.assertEqual(self.check_round()[0]['route'], 'vision')

    def test_late_fault_vetoes_entire_round(self):
        for event in [dict(result=dict(layout=dict(actions=[dict(receipt=dict(submitted=False))]))),
                      dict(decision='stop'), dict(decision='unresolved simulation')]:
            with self.subTest(event=event):
                self.rows.append(dict(event, round=9))
                report, start = self.check_round()
                self.assertIsNone(start)
                self.assertEqual(report['issues'][0]['line'], 5)
                self.rows.pop()
        self.rows[1]['ledger']['needs'] = {'/self/hand/1': 'occupied'}
        self.assertEqual(self.check_round()[0]['route'], 'ledger')
        self.rows[1]['ledger']['needs'] = {}
        self.rows[1]['state']['self']['hand'][0] = dict(occupied=True)
        self.assertEqual(self.check_round()[0]['route'], 'vision')

    def test_terminal_without_next_read_and_intervals(self):
        report, start = self.check_round(battles=8)
        self.assertEqual(report['truth'], {'died': True})
        self.assertTrue(start['mid'] and start['keep'])
        sim = report['simulation']
        self.assertEqual(sim['ranges']['loss']['n'], 8)
        self.assertLessEqual(sim['ranges']['loss']['min'], sim['metrics']['loss'])
        self.assertLessEqual(sim['metrics']['loss'], sim['ranges']['loss']['max'])
        self.assertIn('died', sim['ranges'])
        self.assertEqual(self.check_round(truth={'9': {'loss': 99}})[0]['route'], 'realfix')

    def test_direction_required_only_at_battle_start(self):
        self.rows[1]['state'] = snapshot()
        self.rows[1]['state']['self']['board'][0].pop('dir')
        self.assertIsNotNone(self.check_round()[1])
        state = self.rows[2]['state']
        for direction in (None, 'up', ''):
            state['self']['board'][0]['dir'] = direction
            report, start = self.check_round()
            self.assertIsNone(start)
            self.assertEqual(report['route'], 'evidence')
            self.assertEqual(report['issues'][0]['line'], 3)
            with self.assertRaisesRegex(RuntimeError, 'direction'):
                self.engine.benchmark(state)

    def test_seed_boundaries_and_measurement_types(self):
        for seed in (0, 2**32 - 1):
            with self.assertRaises(ValueError):
                self.engine.benchmark(snapshot(), seed=seed, battles=2)
        self.assertEqual(self.engine.benchmark(snapshot(), seed=2**32-2, battles=2)['battles'], 2)
        for measurement in ({'loss': True}, {'died': 1}, {'leaked': 2}, {'cleared': 0}):
            report, start = self.check_round(truth={'9': measurement})
            self.assertEqual(report['route'], 'evidence')
            self.assertIsNone(start)

    def test_only_use_independent_lp(self):
        self.rows[-1] = dict(round=10, decision='screen read', lp=10, lpCarried=True)
        self.assertEqual(self.check_round()[0]['route'], 'replay-only')
        self.rows[-1]['lpCarried'] = False
        self.assertEqual(self.check_round()[0]['truth'], {'loss': 10})
        self.rows.append(dict(round=10, decision='stop'))
        self.assertEqual(self.check_round()[0]['truth'], {})

    def test_ledger_inherits_round(self):
        del self.rows[1]['round']
        self.rows[1].update(action='refresh', result=dict(clicked=True, price=1, estimated=True))
        self.assertIsNotNone(self.check_round()[1])
        self.rows[1]['result']['price'] = 999
        self.assertEqual(self.check_round()[0]['issues'][0]['line'], 2)

    def test_leader_and_illegal_tiles(self):
        state = snapshot(14)
        out = self.engine.benchmark(state)
        self.assertIn('progress', out['metrics'])
        self.assertNotIn('killSeconds', out['metrics'])
        self.assertEqual(out['board'], [[1, '11,7', 'RIGHT']])
        state['self']['board'].append(dict(state['self']['board'][0], uid=2))
        with self.assertRaisesRegex(RuntimeError, 'overlapping'):
            self.engine.benchmark(state)

    @unittest.skipUnless(os.getenv('ACT3_FORMATION'), 'set ACT3_FORMATION')
    def test_candidate_preserves_original(self):
        model = Formation(os.environ['ACT3_FORMATION'])
        state = snapshot()
        state['self']['board'].append(dict(kind='token', id='token_10009_weedy_cannon', count=1,
                                           uid=2, ownerUid=1, row=9, col=4, dir='RIGHT'))
        before = json.dumps(state)
        live = self.engine.layout(state, model, fill=False)
        out = self.engine.benchmark(state, model)
        self.assertIn('leaks', out['metrics'])
        # Live returns moved summons separately. The benchmark returns the resulting board.
        self.assertCountEqual([p[1:] for p in out['board']],
                              [p[1:] for p in live['plan']] + [p[2:] for p in live['summons']])
        self.assertEqual(json.dumps(state), before)
