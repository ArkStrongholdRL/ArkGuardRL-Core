"""Live tests run in their own process, separate from Act3Env."""
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from arkguardrl_core.live import Formation, LiveEngine, VERSION, resource_paths
from tools.bench_cases import extract, write_rows
from tools.stronghold_bench import evaluate, freeze, parity, summarize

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
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.log = Path(temp.name) / 'decisions.jsonl'
        state = snapshot()
        common = dict(round=9, gameData=VERSION, state=state,
                      ledger=dict(needs={}, dirty=[], stats={}, ledgerRound=9))
        self.rows = [dict(t=1000, round=9, decision='enemy preview',
                          result=dict(kinds=NORMAL, template=self.engine.preview(9, NORMAL)['templateId'])),
                     dict(common, decision='prep', action='end', result={}),
                     dict(common, decision='starting battle'),
                     dict(round=9, decision='match end', result=dict(passedRounds=8))]

    def extract(self, **opts):
        write_rows(self.log, self.rows)
        return extract(self.log, self.paths, self.engine, **opts)

    def test_late_fault_vetoes_entire_round(self):
        for event in [dict(decision='screen read', funds=25, projectedFunds=10),
                      dict(result=dict(layout=dict(actions=[dict(receipt=dict(submitted=False))]))),
                      dict(decision='stop'), dict(decision='unresolved simulation')]:
            with self.subTest(event=event):
                self.rows.append(dict(event, round=9))
                cases, rejects = self.extract()
                self.assertFalse(cases)
                self.assertEqual(rejects[0]['issues'][0]['line'], 5)
                self.rows.pop()
        self.rows[1]['ledger']['needs'] = {'/self/hand/1': 'occupied'}
        self.assertFalse(self.extract()[0])
        self.rows[1]['ledger']['needs'] = {}
        self.rows[1]['state']['self']['hand'][0] = dict(occupied=True)
        self.assertFalse(self.extract()[0])

    def test_replay_and_denominators(self):
        cases, rejected = self.extract()
        self.assertFalse(rejected)
        self.assertEqual([r['kind'] for r in cases], ['A', 'C'])
        self.assertEqual(len({r['split'] for r in cases}), 1)
        self.assertEqual(cases[0]['baseline']['loss'], 10)
        self.rows[-1] = dict(round=10, decision='screen read', lp=10)
        cases, _ = self.extract()
        results = list(evaluate(self.engine, cases))
        self.assertEqual([r['status'] for r in results], ['pass', 'pass', 'unscored'])
        summary = summarize(results)
        self.assertEqual(summary['mae']['loss'], dict(n=1, mean=0))
        self.assertEqual(summary['mae']['leaks'], dict(n=0, mean=None))
        self.assertEqual(parity({'loss': 3}, {'loss': 5}, {'loss': 1})[1], ['loss'])
        report = freeze(self.paths, self.engine, [self.log, self.log], self.log.parent)
        self.assertEqual(sum(report['cases'].values()), 3)

    def test_policy_and_parity(self):
        cases, _ = self.extract(truth={'9': dict(loss=0)})
        results = list(evaluate(self.engine, cases, policy=lambda x, a: 0))
        self.assertEqual([r['status'] for r in results], ['pass', 'alert', 'scored'])
        self.assertTrue(results[-1]['agreed'])
        self.assertEqual(summarize(results)['agreement']['success']['n'], 0)

    def test_failed_read_cannot_label_previous_round(self):
        self.rows[-1] = dict(round=10, decision='screen read', lp=10, funds=25, projectedFunds=10)
        cases, rejected = self.extract()
        self.assertEqual([r['kind'] for r in cases], ['A'])
        self.assertEqual(rejected[0]['round'], 10)
        cases, _ = self.extract(truth={'9': dict(loss=2)})
        self.assertEqual(next(r['truth'] for r in cases if r['kind'] == 'B'), {'loss': 2})

    def test_ledger_replays_actual_actions(self):
        self.rows[1].update(action='refresh', result=dict(clicked=True, price=1, estimated=True))
        self.assertTrue(self.extract()[0])
        self.rows[1]['result']['price'] = 999
        self.assertFalse(self.extract()[0])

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
