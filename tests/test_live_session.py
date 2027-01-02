"""Run in a fresh Python process because live and training configure different tables."""
import json
import os
from pathlib import Path
import unittest

from arkguardrl_core.live import Formation, LiveEngine, VERSION, resource_paths


CARD = dict(kind='chess', id='chess_char_1_07_a', price=2, sold=False)
BUY = dict(op='buy', slot=0, id=CARD['id'], price=2)
ITEM = 'chess_item_1_01_e_a'
SUMMON = dict(kind='token', id='token_10009_weedy_cannon', count=1)


def state():
    return {'match': dict(round=1, stageId='act3autochess_m09'),
            'self': dict(hand=[None]*10, board=[], temp=[None]*5, funds=10, bandId='band_bonus', lp=24,
                         shop=dict(slots=[CARD]*3, frozen=False, level=1, freeRefreshes=0, upgradePrice=5))}


@unittest.skipUnless(os.getenv('ACT3_LIVE_DATA'), 'set ACT3_LIVE_DATA to the live bundle')
class SessionTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        d = Path(os.environ['ACT3_LIVE_DATA'])
        cls.paths = resource_paths(d)
        cls.engine = LiveEngine(*cls.paths)

    def start(self, st=None):
        return self.engine.session(st or state(), version=VERSION, opening=True)

    def test_resume_from_json_with_positions_only(self):
        st = state()
        del st['self']['shop']['freeRefreshes']
        st['self']['shop']['slots'].append(dict(kind='item', id=ITEM, price=1))
        s = self.start(st)
        tile = dict(row=9, col=3)
        for action in [
            dict(op='choice', card=dict(kind='tactic', id='allybuff_select_4')),
            {'op': 'buy', 'from': dict(area='shop', slot=0)},
            {'op': 'move', 'from': dict(area='hand', slot=9), 'to': tile, 'dir': 'RIGHT'},
            dict(op='buy', area='shop', slot=3),
            {'op': 'equip', 'from': dict(area='temp', slot=4), 'target': tile},
            {'op': 'sell', 'from': tile},
            dict(op='refresh', price=0),
        ]:
            checkpoint = json.loads(json.dumps(s.save()))
            self.assertTrue({'hand', 'temp', 'board'}.isdisjoint(checkpoint['screen']['context']['self']))
            s = self.engine.restore_session(checkpoint)
            view = s.view()
            self.assertEqual(view['enemyScale'], self.engine.enemy_scale(view['state']['match']['round']))
            self.assertTrue(s.inputs('econ')[1])
            self.assertEqual(s.save(), checkpoint)
            result = s.issue(view['seq'] + 1, action)
            self.assertTrue(result['applied'], (action, result))
        self.assertEqual(s.view()['state']['self']['shop']['freeRefreshes'], 1)
        self.assertEqual(s.view()['state']['self']['temp'][4]['id'], ITEM)
        self.assertEqual(self.engine.enemy_scale(14), [12.28, 1.3, 2.14, 30])
        self.assertIsNone(self.engine.enemy_scale(16))

    def test_policy_reads_game_after_restore(self):
        from unittest.mock import patch
        s = self.start()
        s.issue(1, BUY)
        s = self.engine.restore_session(json.loads(json.dumps(s.save())))
        with patch.object(s, 'view', side_effect=AssertionError), patch.object(self.engine, 'inputs', side_effect=AssertionError):
            _, actions = s.inputs('econ')
        self.assertEqual([a['idx'] for a in actions if a['kind'] == 'buy'], [1, 2])
        v = s.view()
        uid = v['state']['self']['hand'][9]['uid']
        self.assertTrue(s.issue(v['seq'] + 1, dict(op='sell', uid=uid))['applied'])

    def test_inputs_before_the_first_round(self):
        st = state()
        st['match']['round'] = 0
        for phase in ('diy', 'econ'):
            arrays, _ = self.engine.inputs(st, phase)
            # The global token: its round column and the round's share of the match.
            self.assertEqual((arrays['ti'][0, 3], arrays['tf'][0, 0]), (0, 0), phase)
        for bad in (-1, 16):
            st['match']['round'] = bad
            with self.assertRaisesRegex(RuntimeError, 'match[.]round'):
                self.engine.inputs(st, 'econ')

    def test_checkpoint_and_correction(self):
        s = self.start()
        for i in range(2):
            self.assertTrue(s.issue(i + 1, dict(BUY, slot=i))['applied'])
        saved = json.loads(json.dumps(s.save()))
        self.assertEqual(saved['engine']['stats']['buys'], 2)
        self.assertNotIn('anchor', saved)
        self.assertNotIn('pending', saved)
        restored = self.engine.restore_session(saved)
        self.assertEqual(restored.issue(3, dict(BUY, slot=2)), s.issue(3, dict(BUY, slot=2)))
        self.assertEqual(restored.view(), s.view())
        s.observe(1, {'self': {'funds': 10}})
        self.assertEqual(s.view()['state']['self']['funds'], 10)
        self.assertEqual(s.view()['stats']['buys'], 3)
        self.assertEqual(s.save()['engine']['stats']['buys'], 3)
        self.assertEqual(s.view()['state']['self']['hand'], restored.view()['state']['self']['hand'])
        self.assertEqual(s.observe(1, {'self': {'funds': 4}})['status'], 'duplicate')
        s.observe(2, {'self': {'shop': {'rewardOffer': None}}})
        self.assertEqual(s.issue(4, dict(op='refresh'))['patch']['funds'], 9)

    @unittest.skipUnless(os.getenv('ACT3_FORMATION'), 'set ACT3_FORMATION to a direct layout bundle')
    def test_formation_layout_rehearses(self):
        formation = Formation(os.environ['ACT3_FORMATION'])
        waves = {9: ['enemy_1148_dssbr', 'enemy_1148_dssbr_2', 'enemy_1439_dslntf'],
                 14: ['enemy_1251_lysyta', 'enemy_1006_shield_2', 'enemy_9013_acstmk']}
        tiles = {9: [(9, 3), (9, 5), (10, 3), (9, 4)], 14: [(11, 7), (10, 7), (11, 6), (10, 8)]}
        ids = ['chess_char_4_03_a', 'chess_char_5_03_a', 'chess_char_3_03_a', 'chess_char_5_05_a']
        for number, kinds in waves.items():
            st = state()
            st['match'].update(round=number, stageId='act3autochess_m10', bossId='boss_1')
            st['self'].update(lp=20, deployCap=8, nextEnemies=kinds, shop=dict(slots=[], level=5), board=[
                dict(kind='chess', id=i, uid=n + 1, row=r, col=c, dir='RIGHT') for n, (i, (r, c)) in enumerate(zip(ids, tiles[number]))])
            with self.subTest(round=number):
                plain = self.engine.layout(st, formation, fill=True)
                self.assertIsNone(plain['fallback'])
                self.assertEqual(dict(self.engine.layout(st, formation, fill=True, rehearse=(16, 6), seconds=0)), plain)
                fought = self.engine.layout(st, formation, fill=True, rehearse=(16, 6), enemyScale=[12.28, 1.3, 2.14, 30])
                self.assertTrue(fought['source'].startswith('rehearsal:'))
                self.assertGreaterEqual(fought['gain'], 0)
                self.assertEqual(sorted(row[0] for row in fought['plan']), [1, 2, 3, 4])

    @unittest.skipUnless(os.getenv('ACT3_FORMATION'), 'set ACT3_FORMATION to a direct layout bundle')
    def test_coop_leader_layouts_rehearse_on_both_halves(self):
        formation = Formation(os.environ['ACT3_FORMATION'])
        engine = LiveEngine(*self.paths, mode='mode_multi_abyss')
        waves = {14: ['enemy_1005_yokai', 'enemy_1006_shield_2', 'enemy_9013_acstmk'],
                 15: ['enemy_1005_yokai', 'enemy_1111_ucommd_2', 'enemy_9029_acfnc_2']}
        ids = ['chess_char_4_03_a', 'chess_char_5_03_a', 'chess_char_3_03_a', 'chess_char_5_05_a']
        tiles = [(11, 7), (10, 7), (11, 6), (10, 8)]  # own-board coordinates on both halves
        for number, kinds in waves.items():
            for field in ('bossLeft', 'bossRight'):
                st = state()
                st['match'].update(round=number, stageId='act3autochess_m10', bossId='boss_1', hiddenBossId='boss_14')
                st['self'].update(lp=20, deployCap=8, deployField=field, nextEnemies=kinds, shop=dict(slots=[], level=5), board=[
                    dict(kind='chess', id=i, uid=n + 1, row=r, col=c, dir='RIGHT') for n, (i, (r, c)) in enumerate(zip(ids, tiles))])
                with self.subTest(round=number, field=field):
                    self.assertIsNone(engine.layout(st, formation, fill=True)['fallback'])
                    fought = engine.layout(st, formation, fill=True, rehearse=(16, 6))
                    self.assertTrue(fought['source'].startswith('rehearsal:'))
                    self.assertGreaterEqual(fought['gain'], 0)
                    self.assertEqual(sorted(row[0] for row in fought['plan']), [1, 2, 3, 4])

    @unittest.skipUnless(os.getenv('ACT3_FORMATION'), 'set ACT3_FORMATION to a direct layout bundle')
    def test_unknown_leader_keeps_direct_layout(self):
        formation = Formation(os.environ['ACT3_FORMATION'])
        st = state()
        st['match'].update(round=14, stageId='act3autochess_m10', bossId='unknown')
        # These enemies still match the first template, even with an unread boss ID.
        st['self'].update(nextEnemies=['enemy_1251_lysyta', 'enemy_1006_shield_2', 'enemy_9013_acstmk'],
                          board=[dict(kind='chess', id='chess_char_4_05_a', uid=1, row=11, col=7, dir='RIGHT')])
        plain = self.engine.layout(st, formation, fill=True)
        self.assertIsNone(plain['fallback'])
        self.assertEqual(self.engine.layout(st, formation, fill=True, rehearse=(8, 3)), plain)

    @unittest.skipUnless(os.getenv('ACT3_FORMATION'), 'set ACT3_FORMATION to a direct layout bundle')
    def test_formation_summons_stay_on_usable_tiles(self):
        formation = Formation(os.environ['ACT3_FORMATION'])
        st = state()
        st['match'].update(round=9, stageId='act3autochess_m10')
        st['self'].update(lp=20, deployCap=8, nextEnemies=['enemy_1148_dssbr', 'enemy_1148_dssbr_2', 'enemy_1439_dslntf'],
                          shop=dict(slots=[], level=5), board=[dict(kind='chess', id='chess_char_4_05_a', uid=1, row=9, col=3, dir='RIGHT')])
        st['self']['hand'][0] = dict(SUMMON, uid=2, ownerUid=1)
        # The bundle may keep the summon in hand. What it fields must stand on a tile the caller can use.
        for tiles in ([], ['9,3'], ['9,3', '9,4', '9,5'], ['10,4', '10,5']):
            st['self']['deployTiles'] = {k: {} for k in tiles}
            for options in ({}, dict(rehearse=(8, 3))):
                with self.subTest(tiles=tiles, **options):
                    out = self.engine.layout(st, formation, fill=True, **options)
                    self.assertEqual([row[0] for row in out['plan']], [1])
                    self.assertLessEqual(len(out['summons']), 1)
                    used = {row[1] for row in out['plan']}
                    for name, owner, tile, _ in out['summons']:
                        self.assertEqual((name, owner), (SUMMON['id'], 1))
                        self.assertNotIn(tile, used)
                        self.assertIn(tile, tiles)
                    if not tiles or tiles == ['9,3']:
                        self.assertEqual(out['summons'], [])

        # With an unread wave the engine fills the board itself, without a model proposal.
        own = st['self']
        own['nextEnemies'] = []
        own['hand'][1] = dict(kind='chess', id='chess_char_4_03_a', uid=3)
        own['deployTiles'] = {}
        blocked = self.engine.layout(st, formation, fill=True)
        self.assertEqual(blocked['plan'], [[1, '9,3', 'RIGHT']])
        self.assertEqual(blocked['summons'], [])
        del own['deployTiles']
        open_board = self.engine.layout(st, formation, fill=True)
        self.assertEqual(sorted(row[0] for row in open_board['plan']), [1, 3])
        self.assertTrue(open_board['summons'])

    @unittest.skipUnless(os.getenv('ACT3_FORMATION'), 'set ACT3_FORMATION to a direct layout bundle')
    def test_fielded_summons_free_their_hand_slot_for_the_next_round(self):
        formation = Formation(os.environ['ACT3_FORMATION'])
        bird = dict(kind='token', id='token_10003_cgbird_bird', count=2)
        st = state()
        st['match'].update(round=9, stageId='act3autochess_m10')
        own = st['self']
        own.update(lp=20, deployCap=8, uidBase=14,
                   nextEnemies=['enemy_1148_dssbr', 'enemy_1148_dssbr_2', 'enemy_1439_dslntf'],
                   board=[dict(kind='chess', id='chess_char_4_22_a', uid=1, row=10, col=3, dir='RIGHT'),
                          dict(kind='chess', id='chess_char_4_03_a', uid=2, row=9, col=3, dir='RIGHT')])
        own['hand'][0] = dict(bird, uid=14, ownerUid=1)
        out = self.engine.layout(st, formation)
        self.assertIsNone(out['fallback'])
        self.assertEqual([row[:2] for row in out['summons']], [[bird['id'], 1]] * 2)

        s = self.engine.session(st, version=VERSION, stats=dict(steps=0, buys=0, sells=0, refreshes=0, extra={}, counters={}))
        where = {row[0]: row[1:] for row in out['plan']}
        def issue(source, tile, facing):
            row, col = map(int, tile.split(','))
            result = s.issue(s.view()['seq'] + 1, {'op': 'move', **source, 'to': dict(row=row, col=col), 'dir': facing})
            self.assertTrue(result['applied'], result)
        for uid, (tile, facing) in where.items():
            issue(dict(uid=uid), tile, facing)
        for _, _, tile, facing in out['summons']:
            issue({'from': dict(area='hand', slot=0)}, tile, facing)
        self.assertEqual(s.view()['state']['self']['hand'], [None] * 10)
        s.observe(1, {'match': dict(round=10)}, round_start=True)
        own = s.view()['state']['self']
        self.assertFalse(any(p and p['kind'] == 'token' for p in own['hand'] + own['temp']))
        self.assertEqual(sum(p['kind'] == 'token' for p in own['board']), 2)

    @unittest.skipUnless(os.getenv('ACT3_FORMATION'), 'set ACT3_FORMATION to a direct layout bundle')
    def test_layout_without_fill_keeps_roster_and_equipment_while_placing_summons(self):
        formation = Formation(os.environ['ACT3_FORMATION'])
        st = state()
        st['match'].update(round=9, stageId='act3autochess_m10')
        own = st['self']
        own.update(deployCap=8, nextEnemies=['enemy_1148_dssbr', 'enemy_1148_dssbr_2', 'enemy_1439_dslntf'],
                   board=[dict(kind='chess', id='chess_char_4_05_a', uid=1, row=9, col=3, dir='RIGHT', items=[ITEM]),
                          dict(SUMMON, uid=2, ownerUid=1, row=9, col=4, dir='RIGHT')])
        own['hand'][0] = dict(CARD, uid=3)
        own['temp'][0] = dict(kind='item', id='chess_item_1_02_e_a', uid=4)
        result = self.engine.evaluate(st, formation, fill=False)
        self.assertEqual([(p[0], p[4]) for p in result['board']], [(1, [ITEM])])
        for known, options in [(True, {}), (True, dict(rehearse=(4, 1))), (False, {})]:
            if not known:
                own['nextEnemies'] = []
                own['deployTiles'] = {'9,3': {}, '9,5': {}, '10,4': {}, '10,5': {}}
            out = self.engine.layout(st, formation, fill=False, **options)
            self.assertNotIn('equips', out)
            self.assertEqual([p[0] for p in out['plan'] if p[0] != 2], [1])
            tiles = [p[1] for p in out['plan']] + [p[2] for p in out['summons']]
            self.assertEqual(len(tiles), len(set(tiles)))
            if not known:
                self.assertEqual([p[:2] for p in out['summons']], [[SUMMON['id'], 1]])

    def arranged(self, st, plan, summons=()):
        """A session of `st`, its moves to {plan, summons}, and the board after issuing each of them."""
        s = self.engine.session(st, version=VERSION, stats={})
        s = self.engine.restore_session(json.loads(json.dumps(s.save())))
        before = s.save()
        out = s.arrange(plan, summons)
        self.assertEqual(s.save(), before)
        self.assertEqual(out['status'], 'ok', out)
        for action in out['steps']:
            result = s.issue(s.view()['seq'] + 1, action)
            self.assertTrue(result['applied'], (action, result))
        own = s.view()['state']['self']
        board = {f"{p['row']},{p['col']}": (p['uid'] if p['kind'] == 'chess' else p['ownerUid'], p['kind'], p['dir'])
                 for p in own['board']}
        return out['steps'], board, own

    def field(self, *pieces, cap=8, hand=()):
        st = state()
        st['match'].update(round=9, stageId='act3autochess_m10')
        st['self'].update(deployCap=cap, shop=dict(slots=[], level=5), board=[
            dict(p, row=int(t.split(',')[0]), col=int(t.split(',')[1]), dir='RIGHT') for t, p in pieces])
        st['self']['hand'][:len(hand)] = hand
        return st

    def test_arrange_swaps_operators_and_their_summons(self):
        vigil, wolf = dict(kind='chess', id='chess_char_3_14_a'), dict(kind='token', id='token_10028_vigil_wolf')
        pieces = [('9,3', dict(vigil, uid=1)), ('10,3', dict(vigil, uid=2)),
                  ('9,4', dict(wolf, uid=3, ownerUid=1)), ('10,4', dict(wolf, uid=4, ownerUid=2))]
        swapped = [[1, '10,3', 'RIGHT'], [2, '9,3', 'RIGHT']]
        wolves = [[wolf['id'], 1, '10,4', 'RIGHT'], [wolf['id'], 2, '9,4', 'RIGHT']]
        # Identical copies trade nothing, and a summon follows the tile rather than the uid.
        steps, board, _ = self.arranged(self.field(*pieces), swapped, wolves)
        self.assertEqual(steps, [])
        self.assertEqual((board['10,4'][0], board['9,4'][0]), (2, 1))
        # Equipment tells them apart: now one drag swaps the operators and the wolves follow.
        pieces[0][1].update(items=[ITEM], itemUids=[9])
        steps, board, _ = self.arranged(self.field(*pieces), swapped, wolves)
        self.assertTrue(steps)
        self.assertEqual({t: p[:2] for t, p in board.items()},
                         {'10,3': (1, 'chess'), '9,3': (2, 'chess'), '10,4': (1, 'token'), '9,4': (2, 'token')})

    def test_arrange_with_hand_and_field_full(self):
        wolf = dict(kind='token', id='token_10028_vigil_wolf')
        pieces = [('9,3', dict(kind='chess', id='chess_char_3_14_a', uid=1)),
                  ('10,3', dict(CARD, uid=2)), ('9,4', dict(wolf, uid=3, ownerUid=1))]
        hand = [dict(kind='chess', id='chess_char_4_03_a', uid=4)] + [
            dict(kind='item', id=ITEM, uid=10 + i) for i in range(9)]
        # The operator coming on wants the tile the wolf stands on, and the wolf moves over.
        _, board, own = self.arranged(self.field(*pieces, cap=2, hand=hand),
                                      [[1, '9,3', 'RIGHT'], [4, '9,4', 'LEFT']],
                                      [[wolf['id'], 1, '10,4', 'RIGHT']])
        self.assertEqual({t: p[0] for t, p in board.items()}, {'9,3': 1, '9,4': 4, '10,4': 1})
        self.assertEqual(board['9,4'][2], 'LEFT')
        self.assertFalse(any(own['temp']))

    def test_arrange_places_summons_after_their_owner_turns(self):
        wolf = dict(kind='token', id='token_10028_vigil_wolf')
        st = self.field(('9,3', dict(kind='chess', id='chess_char_3_14_a', uid=1)),
                        ('9,4', dict(wolf, uid=2, ownerUid=1)))
        for plan, summons in [([[1, '9,3', 'UP']], [[wolf['id'], 1, '9,4', 'RIGHT']]),
                              ([[1, '10,5', 'LEFT']], [[wolf['id'], 1, '9,4', 'RIGHT']])]:
            with self.subTest(plan=plan):
                _, board, _ = self.arranged(st, plan, summons)
                self.assertEqual(board['9,4'], (1, 'token', 'RIGHT'))
                self.assertEqual(board[plan[0][1]], (1, 'chess', plan[0][2]))

    def test_arrange_withdraws_operators_before_unmentioned_summons(self):
        wolf = dict(kind='token', id='token_10028_vigil_wolf')
        st = self.field(('9,3', dict(wolf, uid=3, ownerUid=1)),
                        ('10,3', dict(kind='chess', id='chess_char_3_14_a', uid=1)), ('10,4', dict(CARD, uid=2)),
                        hand=[dict(kind='item', id=ITEM, uid=10 + i) for i in range(9)])
        steps, board, _ = self.arranged(st, [[1, '10,3', 'RIGHT']])
        self.assertEqual([(a['uid'], a['to']['idx']) for a in steps], [(2, 9)])
        self.assertEqual(sorted(board), ['10,3', '9,3'])
        s = self.engine.session(st, version=VERSION, stats={})
        self.assertEqual(s.arrange([[1, '10,3', 'RIGHT']])['left'], 1)

    def test_arrange_uses_only_the_deploy_tiles(self):
        st = self.field(('9,3', dict(CARD, uid=1)), ('10,3', dict(CARD, id='chess_char_4_03_a', uid=2)))
        s = self.engine.session(st, version=VERSION, stats={})
        swap = [[1, '10,3', 'RIGHT'], [2, '9,3', 'RIGHT']]
        out = s.arrange(swap, deploy_tiles={'9,3': {}, '10,3': {}})
        self.assertEqual(out['status'], 'ok', out)
        self.assertTrue(all(f"{a['to']['row']},{a['to']['col']}" in ('9,3', '10,3') for a in out['steps']))
        self.assertEqual(s.arrange(swap, deploy_tiles={'9,3': {}})['status'], 'unsolvable')

    def test_arrange_turns_an_unread_facing_once(self):
        st = self.field(('9,3', dict(CARD, uid=1)))
        del st['self']['board'][0]['dir']
        s = self.engine.session(st, version=VERSION, stats={})
        out = s.arrange([[1, '9,3', 'RIGHT']])
        self.assertEqual(len(out['steps']), 1, out)
        self.assertTrue(s.issue(1, out['steps'][0])['applied'])
        self.assertEqual(s.arrange([[1, '9,3', 'RIGHT']])['steps'], [])

    def test_arrange_moves_from_the_temp_row_and_waits_for_a_choice(self):
        st = self.field()
        st['self']['temp'][0] = dict(CARD, uid=5)
        steps, board, _ = self.arranged(st, [[5, '9,3', 'RIGHT']])
        self.assertEqual((steps[0]['from']['area'], board['9,3'][0]), ('temp', 5))
        st = self.field(('9,3', dict(CARD, uid=1)))
        st['match']['bondChoice'] = dict(groups=[['yanShip'], ['investShip']], picked=None)
        out = self.engine.session(st, version=VERSION, stats={}).arrange([[1, '10,3', 'RIGHT']])
        self.assertEqual((out['status'], out['observe']), ('partial', ['bonds']), out)

    def test_arrange_takes_the_owner_through_a_waypoint(self):
        # Moving the owner straight there would overflow the wolf, and the wolf cannot get there first.
        wolf = dict(kind='token', id='token_10028_vigil_wolf')
        st = self.field(('9,3', dict(kind='chess', id='chess_char_3_14_a', uid=1)), ('9,4', dict(wolf, uid=2, ownerUid=1)),
                        hand=[dict(kind='item', id=ITEM, uid=10 + i) for i in range(10)])
        steps, board, own = self.arranged(st, [[1, '10,7', 'RIGHT']], [[wolf['id'], 1, '9,7', 'RIGHT']])
        self.assertEqual({t: p[:2] for t, p in board.items()}, {'10,7': (1, 'chess'), '9,7': (1, 'token')})
        self.assertFalse(any(own['temp']))

    def test_arrange_fields_a_held_summon_to_free_a_slot(self):
        cannon = dict(kind='token', id='token_10009_weedy_cannon')
        hand = [dict(kind='chess', id='chess_char_3_14_a', uid=3), dict(cannon, uid=4, ownerUid=1)] + [
            dict(kind='item', id=ITEM, uid=10 + i) for i in range(8)]
        st = self.field(('9,3', dict(kind='chess', id='chess_char_4_05_a', uid=1)), ('10,3', dict(CARD, uid=2)),
                        cap=2, hand=hand)
        # Vigil brings a wolf that needs a slot of its own: the cannon goes out first.
        steps, board, own = self.arranged(st, [[1, '9,3', 'RIGHT'], [3, '10,3', 'RIGHT']],
                                          [[cannon['id'], 1, '9,4', 'RIGHT']])
        self.assertEqual([a['uid'] for a in steps], [4, 3])
        self.assertEqual({t: p[0] for t, p in board.items()}, {'9,3': 1, '10,3': 3, '9,4': 1})
        self.assertFalse(any(own['temp']))

    def test_arrange_leaves_the_hidden_queue_alone(self):
        wolf = dict(kind='token', id='token_10028_vigil_wolf')
        st = self.field(('9,3', dict(kind='chess', id='chess_char_3_14_a', uid=1)),
                        hand=[dict(kind='item', id=ITEM, uid=10 + i) for i in range(10)])
        st['self']['temp'] = [dict(kind='item', id=ITEM, uid=30 + i) for i in range(5)] + [dict(wolf, uid=2, ownerUid=1)]
        s = self.engine.session(st, version=VERSION, stats={})
        out = s.arrange([[1, '9,3', 'RIGHT']], [[wolf['id'], 1, '9,4', 'RIGHT']])
        self.assertEqual(out['status'], 'unsolvable', out)

    def test_arrange_keeps_summons_on_the_deploy_tiles(self):
        wolf = dict(kind='token', id='token_10028_vigil_wolf')
        st = self.field(('9,3', dict(kind='chess', id='chess_char_3_14_a', uid=1)))
        st['self']['hand'][0] = dict(wolf, uid=2, ownerUid=1)
        s = self.engine.session(st, version=VERSION, stats={})
        target = ([[1, '9,3', 'RIGHT']], [[wolf['id'], 1, '9,4', 'RIGHT']])
        self.assertEqual(s.arrange(*target, deploy_tiles={'9,3': {}})['status'], 'unsolvable')
        self.assertEqual(s.arrange(*target, deploy_tiles={'9,3': {}, '9,4': {}})['status'], 'ok')

    def test_arrange_says_why_it_cannot(self):
        s = self.engine.session(self.field(('9,3', dict(CARD, uid=1)), hand=[dict(CARD, uid=2)], cap=1),
                                version=VERSION, stats={})
        out = s.arrange([[1, '9,3', 'RIGHT'], [2, '9,4', 'RIGHT']])
        self.assertEqual(out['status'], 'unsolvable')
        self.assertIn('deployment limit', out['reason'])
        out = s.arrange([[1, '0,0', 'RIGHT']])
        self.assertEqual((out['status'], '0,0' in out['reason']), ('unsolvable', True))

    def test_issued_turn_records_an_unread_facing(self):
        st = state()
        st['self']['board'] = [dict(CARD, uid=1, row=9, col=3)]
        s = self.engine.session(st, version=VERSION, stats={})
        tile = dict(area='board', row=9, col=3)
        self.assertTrue(s.issue(1, dict(op='move', uid=1, to=tile, dir='RIGHT'))['applied'])
        self.assertEqual(s.view()['state']['self']['board'][0]['dir'], 'RIGHT')

    def test_explicit_observation_overrides_prediction(self):
        s = self.start()
        s.issue(1, BUY)
        s.observe(1, {'self': dict(funds=10, hand=[None]*10, shop=dict(slots=[CARD]*3))},
                  stats=dict(buys=0, spent=0, gold=0))
        self.assertEqual(s.view()['stats']['buys'], 0)
        self.assertEqual(s.issue(1, BUY)['status'], 'duplicate')
        self.assertEqual(s.issue(2, BUY)['patch']['hand'][9]['uid'], 2)
        self.assertTrue(s.inputs('econ')[1])

    def test_merge_and_multi_pick(self):
        s = self.start()
        for i in range(3):
            result = s.issue(i+1, dict(BUY, slot=i))
            self.assertTrue(result['applied'], result)
        self.assertEqual(result['patch']['merges']['chess'], 1)
        self.assertTrue(s.view()['state']['self']['shop']['rewardQueue'])
        offer = dict(slots=[dict(CARD, price=0)]*2, picks=2, taken=0)
        s.observe(1, {'self': {'shop': {'rewardOffer': offer}}})
        for i in range(2):
            self.assertIn(i, [a['idx'] for a in s.inputs('offer')[1]])
            a = dict(BUY, op='reward', price=0, slot=i)
            r = s.issue(4+i, a)
            self.assertEqual(r['patch']['rewards']['consumed'], bool(i))
            s = self.engine.restore_session(s.save())
            self.assertEqual(s.issue(4+i, a)['status'], 'duplicate')
        self.assertEqual(s.view()['state']['self']['funds'], 4)
        self.assertIn('/self/shop/rewardOffer', s.view()['needs'])

    def test_merge_of_two_deployed_copies_gives_its_tile(self):
        st = state()
        st['self']['board'] = [dict(CARD, uid=1, row=9, col=3, dir='DOWN'), dict(CARD, uid=2, row=10, col=5, dir='UP')]
        s = self.start(st)
        r = s.issue(1, BUY)
        self.assertNotIn('boardSlots', r)
        self.assertEqual(list(r['needs']), ['/self/shop/rewardOffer'])
        s = self.engine.restore_session(s.save())
        self.assertEqual([(p['id'], p['row'], p['col'], p['dir']) for p in s.view()['state']['self']['board']],
                         [(CARD['id'][:-1] + 'b', 10, 5, 'UP')])

    def test_reward_merge_rereads_both_tiles_and_saves_the_position(self):
        elite, tiles = CARD['id'][:-1] + 'b', [(9, 3), (10, 5)]
        for actual in tiles:
            st = state()
            st['self']['board'] = [dict(CARD, uid=1, row=9, col=3, dir='DOWN', items=[ITEM], itemUids=[3]),
                                   dict(CARD, uid=2, row=10, col=5, dir='UP')]
            s = self.start(st)
            s.observe(1, {'self': {'shop': {'rewardOffer': dict(slots=[dict(CARD, price=0)], picks=1, taken=0)}}})
            r = s.issue(1, dict(BUY, op='reward', price=0))
            self.assertTrue(r['applied'], r)
            self.assertEqual(sorted(map(tuple, r['boardSlots'])), tiles)
            self.assertNotIn('board', r['patch'])
            s = self.engine.restore_session(s.save())
            self.assertLessEqual({'/self/board/9,3', '/self/board/10,5'}, set(s.view()['needs']))
            self.assertEqual(s.view()['state']['self']['board'], [])
            s.observe(2, {}, board={t: dict(kind='chess', id=elite, dir='LEFT') if t == actual else None for t in tiles})
            s = self.engine.restore_session(s.save())
            view = s.view()
            self.assertEqual(list(view['needs']), ['/self/shop/rewardOffer'])
            self.assertEqual([(p['id'], p['row'], p['col'], p['dir']) for p in view['state']['self']['board']],
                             [(elite, *actual, 'LEFT')])
            uids = [p['uid'] for a in ('hand', 'temp', 'board') for p in view['state']['self'][a] if p]
            self.assertIn(3, uids)
            row, col = actual
            r = s.issue(2, {'op': 'move', 'from': dict(row=row, col=col), 'to': dict(area='hand', slot=0)})
            self.assertTrue(r['applied'], r)

    def test_return_equipment_and_keep_high_water(self):
        st = state()
        st['self']['hand'][0] = dict(CARD, uid=9, items=[ITEM], itemUids=[6])
        s = self.start(st)
        sale = dict(BUY, op='sell', area='hand', uid=9, price=1)
        r = s.issue(1, sale)
        self.assertEqual(r['patch']['temp'][4]['uid'], 6)
        self.assertEqual(s.issue(2, BUY)['patch']['hand'][9]['uid'], 10)
        s.observe(1, {'self': {'funds': 10}})
        self.assertEqual(s.view()['state']['self']['temp'][4]['uid'], 6)

    def test_shop_and_round(self):
        st = state()
        st['self']['shop']['freeRefreshes'] = 1
        s = self.start(st)
        self.assertTrue(s.issue(1, dict(op='freeze'))['patch']['frozen'])
        self.assertEqual(s.issue(2, dict(op='upgrade', price=5))['patch']['level'], 2)
        self.assertEqual(s.issue(3, dict(op='refresh', price=0))['status'], 'partial')
        own = s.view()['state']['self']
        self.assertEqual(own['funds'], 5)
        self.assertEqual(own['shop']['freeRefreshes'], 0)
        self.assertFalse(own['shop']['frozen'])
        self.assertNotIn('slots', own['shop'])
        self.assertEqual(s.issue(4, dict(op='refresh', price=1))['patch']['funds'], 4)
        s.observe(1, {'self': {'shop': {'slots': [CARD]}}})
        self.assertEqual(s.issue(5, BUY)['patch']['funds'], 2)
        s.observe(2, {'match': {'round': 2}}, round_start=True)
        self.assertEqual(s.view()['stats']['buys'], 0)
        self.assertEqual(s.view()['stats']['gold'], 8)
        self.assertNotIn('funds', s.view()['state']['self'])

    def test_takeover_and_modes(self):
        s = self.engine.session(state(), version=VERSION)
        self.assertFalse(s.issue(1, BUY)['applied'])
        s.observe(1, {'self': {'uidBase': 30}}, stats={'extra': {}, 'counters': {}})
        self.assertEqual(s.issue(1, BUY)['patch']['hand'][9]['uid'], 31)
        self.assertNotIn('buys', s.view()['stats'])
        with self.assertRaises(RuntimeError):
            self.engine.restore_session(dict(s.save(), schema=99))
        multi = LiveEngine(*self.paths, mode='mode_multi_abyss')
        with self.assertRaises(RuntimeError):
            multi.restore_session(s.save())
        st = state()
        st['self'].update(bandId='band_protect', command={'effectId': 'aceffect_band_93'})
        st['match']['stageId'] = 'act3autochess_m02'
        self.assertEqual(multi.session(st, version=VERSION, opening=True).issue(1, BUY)['status'], 'exact')

    def test_reward_overlay_does_not_clear_paid_shop(self):
        s = self.start()
        s.issue(1, dict(op='freeze'))
        overlay = dict(frozen=False, slots=[], rewardPending=True, rewardOffer={'slots': [dict(CARD, price=0)]})
        s.observe(1, {'self': {'shop': overlay}})
        shop = s.view()['state']['self']['shop']
        self.assertTrue(shop['frozen'])
        self.assertEqual(len(shop['slots']), 3)

    def test_observed_grants_and_consumed_target(self):
        s = self.start()
        grant = dict(op='gain', source='prep', grants=[dict(kind='item', id=ITEM, slot=4, golden=False)])
        self.assertTrue(s.issue(1, grant)['applied'])
        self.assertEqual(s.view()['stats']['steps'], 0)
        self.assertEqual(s.issue(1, grant)['status'], 'duplicate')
        r = s.issue(2, dict(op='gain', source='choice', grants=[CARD]))
        uid = r['patch']['hand'][9]['uid']
        s.observe(1, {'self': {'shop': {'rewardOffer': {'slots': [dict(CARD, price=0)]}}}})
        r = s.issue(3, dict(BUY, op='reward', price=0, consumeUid=uid))
        self.assertTrue(r['applied'], r)
        self.assertNotEqual(s.view()['state']['self']['hand'][9]['uid'], uid)
        self.assertEqual(s.view()['state']['self']['funds'], 10)

    def test_expansion_then_buy_before_first_shelf_read(self):
        st = state()
        item = dict(kind='item', id=ITEM, price=1)
        st['self']['shop']['slots'] = [CARD, None, CARD, item]
        st['unread'] = ['self.shop.slots[1]']
        s = self.start(st)
        s.issue(1, dict(op='upgrade'))
        s.observe(1, {'unread': [], 'self': {'funds': 5}})
        s.issue(2, dict(BUY, slot=1))
        s = self.engine.restore_session(s.save())
        slots = [item, None, CARD, CARD, None]
        r = s.observe(2, {'self': {'shop': {'slots': slots}}})
        self.assertEqual(r['status'], 'observed')
        own = s.view()['state']['self']
        self.assertEqual((own['shop']['level'], own['funds'], own['hand'][9]['id']), (2, 3, CARD['id']))
        self.assertNotIn('self.shop.slots[2]', s.view()['state']['unread'])

    def test_layout_preserves_stats(self):
        s = self.start()
        s.issue(1, BUY)
        own = s.view()['state']['self']
        piece = own['hand'][9]
        own['hand'][9] = None
        s.observe(1, {'self': dict(hand=own['hand'], board=[dict(piece, row=1, col=2, dir=1)])})
        s.observe(2, {'self': {'funds': 8}})
        self.assertEqual(s.view()['stats']['gold'], 2)
        self.assertEqual(s.view()['state']['self']['board'][0]['id'], CARD['id'])

    def test_issued_summon_keeps_owner_through_observations_and_restore(self):
        st = state()
        st['self']['hand'][0] = dict(kind='chess', id='chess_char_3_14_a', uid=7)
        s = self.start(st)
        s.observe(1, {'match': {'round': 12}})
        tile = dict(row=9, col=3)
        result = s.issue(1, {'op': 'move', 'from': dict(area='hand', slot=0), 'to': tile, 'dir': 'RIGHT'})
        self.assertTrue(result['applied'], result)
        hand = s.view()['state']['self']['hand']
        slot = next(i for i, p in enumerate(hand) if p and p['kind'] == 'token')
        wolf = dict(kind='token', id='token_10028_vigil_wolf')
        self.assertEqual((hand[slot]['id'], hand[slot]['ownerUid']), (wolf['id'], 7))
        s.observe(2, {}, hand={slot: wolf})
        self.assertEqual(s.view()['state']['self']['hand'][slot]['ownerUid'], 7)
        s.observe(3, {}, hand={slot: None}, board={(9, 4): wolf})
        s.observe(4, {}, board={(9, 4): None, (9, 5): wolf})
        s = self.engine.restore_session(json.loads(json.dumps(s.save())))
        own = s.view()['state']['self']
        moved = next(p for p in own['board'] if p['kind'] == 'token')
        self.assertEqual((moved['col'], moved['uid'], moved['ownerUid']), (5, hand[slot]['uid'], 7))
        result = s.issue(2, {'op': 'move', 'from': tile, 'to': dict(area='hand', slot=0)})
        self.assertTrue(result['applied'], result)
        own = s.view()['state']['self']
        self.assertEqual(own['board'], [])
        self.assertEqual(own['hand'][0]['uid'], 7)
        self.assertFalse(any(p and p['kind'] == 'token' for p in own['hand'] + own['temp']))

    def test_takeover_does_not_infer_summon_owner(self):
        st = state()
        st['match']['round'] = 12
        wolf = dict(kind='token', id='token_10028_vigil_wolf')
        st['self']['board'] = [dict(kind='chess', id='chess_char_3_14_a', uid=7, row=9, col=3),
                               dict(wolf, uid=8, row=9, col=4)]
        s = self.engine.session(st, version=VERSION, stats={})
        for frame, read, owner in [(0, None, None), (1, wolf, None), (2, dict(wolf, ownerUid=7), 7)]:
            if read:
                s.observe(frame, {}, board={(9, 4): read})
            token = next(p for p in s.view()['state']['self']['board'] if p['kind'] == 'token')
            self.assertEqual(token['ownerUid'], owner)

    def test_departing_holder_returns_unique_equipment(self):
        st = state()
        passbook = 'chess_item_3_15_e_a'
        st['self']['uidBase'] = 21
        st['self']['hand'][0] = dict(CARD, uid=6)
        st['self']['board'] = [dict(CARD, row=9, col=3, uid=7, items=[passbook], itemUids=[9])]
        s = self.start(st)
        s.observe(1, {}, board={(9, 3): None}, rack={4: dict(kind='item', id=passbook)},
                  stats={'counters': {'passbook:9': 4}})
        s = self.engine.restore_session(s.save())
        self.assertEqual(s.view()['state']['self']['temp'][4]['uid'], 9)
        self.assertTrue(s.issue(1, dict(op='equip', itemUid=9, targetUid=6))['applied'])
        self.assertEqual(s.view()['state']['self']['funds'], 15)  # 10 + base 1 + saved 4

    def test_equipment_requires_unique_departure_and_destination(self):
        for old, new, moved in [(2, 1, False), (1, 2, False), (1, 1, True)]:
            with self.subTest(old=old, new=new, moved=moved):
                st = state()
                for i in range(old):
                    st['self']['hand'][i] = dict(CARD, uid=i+1, items=[ITEM], itemUids=[9+i])
                s = self.start(st)
                s.observe(1, {}, hand={i: None for i in range(old)}, board={(9, 3): CARD} if moved else {},
                          rack={i: dict(kind='item', id=ITEM) for i in range(new)})
                own = s.view()['state']['self']
                self.assertTrue(all(p['uid'] >= 9+old for p in own['temp'] if p))
                if moved:
                    self.assertEqual(own['board'][0]['itemUids'], [9])

    def test_same_frame_moves_and_uid_reservations(self):
        st = state()
        st['self']['hand'][1] = dict(CARD, uid=1, items=[ITEM], itemUids=[6])
        s = self.start(st)
        s.observe(1, {}, hand={1: None}, board={(2, 3): dict(CARD, uid=1, items=[ITEM])})
        self.assertEqual(s.view()['state']['self']['board'][0]['itemUids'], [6])
        s.observe(2, {'self': {'board': [dict(CARD, row=1, col=2, uid=7, items=[ITEM], itemUids=[8])]}},
                  hand={0: CARD, 1: dict(CARD, uid=9, items=[ITEM], itemUids=[10])})
        self.assertEqual(s.view()['state']['self']['hand'][0]['uid'], 11)

    def replay(self, events):
        import runpy
        import tempfile
        audit = runpy.run_path(str(Path(__file__).resolve().parents[1] / 'tools/live_replay.py'))['Audit']()
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / 'decisions.jsonl'
            log.write_text(''.join(json.dumps(event)+'\n' for event in events))
            return audit, audit.replay(self.paths, log)

    def test_replay_uses_supplied_observation(self):
        st = dict(state(), config=dict(modeId='mode_single_20'))
        audit, view = self.replay([dict(state=st, action='refresh', result=dict(clicked=True)),
                                   dict(state=st, action='buy0', result=dict(submitted=True, **CARD))])
        self.assertEqual(view['state']['self']['funds'], 8)
        self.assertEqual(view['stats']['refreshes'], 1)
        self.assertEqual(audit.counts['actions']['buy'], 1)

    def test_same_card_swap_preserves_equipment(self):
        for full in (False, True):
            for left, right in ((0, 1), (1, 0)):
                with self.subTest(full=full, left=left):
                    st = state()
                    hand = st['self']['hand']
                    hand[left] = dict(CARD, uid=7, items=[ITEM], itemUids=[8])
                    hand[right] = dict(CARD, uid=9, items=[ITEM], itemUids=[10])
                    s = self.start(st)
                    hand[left] = dict(CARD, uid=9, items=[ITEM])
                    hand[right] = dict(CARD, items=[ITEM])
                    if full:
                        s.observe(1, {'self': {'hand': hand}})
                    else:
                        s.observe(1, {}, hand={left: hand[left], right: hand[right]})
                    row = s.view()['state']['self']['hand']
                    self.assertEqual([row[i]['uid'] for i in (left, right)], [9, 7])
                    self.assertEqual([row[i]['itemUids'] for i in (left, right)], [[10], [8]])
                    self.assertEqual(s.view()['highWater'], 10)
                    self.assertTrue(s.issue(1, BUY)['applied'])

    def test_explicit_move_wins_over_same_slot_guess(self):
        for full in (False, True):
            st = state()
            st['self']['hand'][1] = dict(CARD, uid=7, items=[ITEM], itemUids=[8])
            s = self.start(st)
            old = dict(CARD, uid=7, items=[ITEM])
            if full:
                s.observe(1, {'self': {'board': [dict(old, row=2, col=3)]}}, hand={1: CARD})
            else:
                s.observe(1, {}, hand={1: CARD}, board={(2, 3): old})
            own = s.view()['state']['self']
            self.assertEqual(own['board'][0]['itemUids'], [8])
            self.assertEqual(own['hand'][1]['uid'], 9)
            self.assertNotIn('itemUids', own['hand'][1])

    def test_full_and_sparse_move_share_identity(self):
        for reverse in (False, True):
            views = []
            for full_source in (False, True):
                for full_target in (False, True):
                    st = state()
                    piece = dict(CARD, uid=7, items=[ITEM], itemUids=[8])
                    if reverse:
                        st['self']['board'] = [dict(piece, row=2, col=3)]
                    else:
                        st['self']['hand'][1] = piece
                    s = self.start(st)
                    own, partial = {}, {}
                    observed = dict(CARD, items=[ITEM])
                    hand = observed if reverse else None
                    board = None if reverse else observed
                    full_hand, full_board = (full_target, full_source) if reverse else (full_source, full_target)
                    if full_hand:
                        own['hand'] = [None, hand]+[None]*8
                    else:
                        partial['hand'] = {1: hand}
                    if full_board:
                        own['board'] = [] if reverse else [dict(board, row=2, col=3)]
                    else:
                        partial['board'] = {(2, 3): board}
                    s.observe(1, {'self': own}, **partial)
                    views.append(s.view())
                    held = s.view()['state']['self']
                    moved = held['hand'][1] if reverse else held['board'][0]
                    self.assertEqual((moved['uid'], moved['itemUids']), (7, [8]))
                    self.assertEqual(s.view()['highWater'], 8)
                    self.assertTrue(s.issue(1, BUY)['applied'])
            self.assertTrue(all(v == views[0] for v in views))

    def test_active_investor_gain_multiplier(self):
        s = self.start()
        self.assertEqual(s.invest_repeat(99), 2)
        self.assertEqual(s.invest_repeat(100), 3)

    def test_pager_frees_rack_before_merge(self):
        st = state()
        own = st['self']
        own['temp'][4] = dict(kind='item', id='chess_item_4_01_e_a', uid=4)
        own['hand'][8] = dict(CARD, uid=1, items=[ITEM], itemUids=[3])
        own['hand'][9] = dict(CARD, uid=2)
        own['shop']['rewardOffer'] = dict(slots=[dict(CARD, price=0)])
        s = self.start(st)
        reward = dict(BUY, op='reward', price=0)
        self.assertFalse(s.issue(1, dict(reward, sourceItemUid=3))['applied'])
        r = s.issue(1, dict(reward, sourceItemUid=4))
        self.assertTrue(r['applied'], r)
        self.assertEqual([p and p['uid'] for p in r['patch']['temp']], [None]*4+[3])

    def test_tactic_is_consumed_once(self):
        s = self.start()
        for seq, card in enumerate(('allybuff_select_4', 'allybuff_select_6'), 1):
            self.assertTrue(s.issue(seq, dict(op='choice', card=dict(kind='tactic', id=card)))['applied'])
        s = self.engine.restore_session(s.save())
        self.assertEqual(s.view()['state']['self']['tacticUpgrades'], {'chess': 1})
        self.assertEqual(s.view()['state']['self']['shop']['freeRefreshes'], 2)
        r = s.issue(3, dict(op='buy', slot=0))
        self.assertNotEqual(r['patch']['hand'][9]['id'], CARD['id'])
        self.assertEqual(s.view()['state']['self']['tacticUpgrades'], {})
        s = self.engine.restore_session(s.save())
        self.assertEqual(s.issue(4, dict(op='buy', slot=1))['patch']['hand'][8]['id'], CARD['id'])
        self.assertEqual(s.issue(5, dict(op='refresh'))['patch']['freeRefreshes'], 1)

    def test_expanded_shop_maps_device_order(self):
        st = state()
        item = dict(kind='item', id=ITEM, price=1)
        st['self']['shop']['slots'].append(item)
        s = self.start(st)
        r = s.issue(1, dict(op='upgrade'))
        self.assertNotIn('slots', r['observe'])
        self.assertEqual([p and p['id'] for p in r['patch']['slots']], [ITEM] + [CARD['id']]*3 + [None])
        s = self.engine.restore_session(s.save())
        observed = {'self': {'shop': {'slots': [item, CARD, CARD, CARD, None]}}}
        s.observe(1, observed)
        self.assertEqual(s.view()['stats']['gold'], 5)
        self.assertEqual(s.issue(2, dict(BUY, slot=1))['patch']['funds'], 3)

    def test_second_expansion_preserves_sold_and_frozen_positions(self):
        st = state()
        shop = st['self']['shop']
        shop.update(level=3, frozen=True, slots=[CARD, None, CARD, CARD, dict(kind='item', id=ITEM, price=1)])
        s = self.start(st)
        slots = s.issue(1, dict(op='upgrade'))['patch']['slots']
        self.assertEqual([p and p['id'] for p in slots], [ITEM, CARD['id'], None, CARD['id'], CARD['id'], None])
        self.assertEqual(s.issue(2, dict(op='buy', slot=0, id=ITEM, price=1))['patch']['soldSlot'], 0)

    def test_resolve_random_equipment_from_identified_roster(self):
        st = state()
        st['self']['shop']['slots'] = [dict(CARD, id='chess_char_2_14_a'), CARD]
        s = self.start(st)
        s.issue(1, dict(BUY, id='chess_char_2_14_a'))
        own = s.view()['state']['self']
        own['temp'][4] = dict(kind='item', id=ITEM, uid=7)
        s.observe(1, {'self': {'temp': own['temp']}})
        self.assertEqual(s.view()['state']['self']['uidBase'], 7)
        self.assertEqual(s.issue(2, dict(BUY, slot=1))['patch']['uidBase'], 8)

    def test_unknown_equipment_does_not_block_refresh(self):
        st = state()
        st['self']['hand'][0] = dict(CARD, uid=1, items=[ITEM])
        s = self.engine.session(st, version=VERSION)
        r = s.issue(1, dict(op='refresh'))
        self.assertTrue(r['applied'], r)
        self.assertEqual(s.view()['state']['self']['funds'], 9)
        self.assertNotIn('itemUids', s.view()['state']['self']['hand'][0])
        self.assertNotIn('uidBase', s.view()['state']['self'])

    def test_order_and_single_field_update(self):
        s = self.start()
        self.assertEqual(s.issue(1, dict(BUY, price=0))['status'], 'rejected')
        with self.assertRaises(RuntimeError):
            s.issue(2, BUY)
        s.issue(1, BUY)
        s.issue(2, dict(BUY, slot=1))
        s.observe(1, {'self': {'funds': 8}})
        self.assertEqual(s.view()['stats']['buys'], 2)
        self.assertEqual(s.issue(2, BUY)['status'], 'duplicate')
        self.assertTrue(s.view()['state']['self']['shop']['slots'][1]['sold'])

    def test_refresh_between_draw_and_observation(self):
        for raw in (True, False):
            st = state()
            st['self']['shop']['slots'] = [dict(CARD, id='chess_char_2_14_a')]
            s = self.start(st)
            s.issue(1, dict(BUY, id='chess_char_2_14_a'))
            r = s.issue(2, dict(op='refresh'))
            self.assertTrue(r['applied'], r)
            self.assertEqual(r['patch']['funds'], 7)
            self.assertIn('/self/temp/4', r['needs'])
            self.assertIn('/self/shop/slots', r['needs'])
            self.assertNotIn('slots', s.view()['state']['self']['shop'])
            s = self.engine.restore_session(s.save())
            item = dict(kind='item', id=ITEM)
            if raw:
                a = dict(op='gain', source='prep', grants=[item])
                self.assertTrue(s.issue(3, a)['applied'])
                self.assertEqual(s.issue(3, a)['status'], 'duplicate')
            else:
                s.observe(1, {}, rack={4: item})
                self.assertEqual(s.observe(1, {}, rack={4: item})['status'], 'duplicate')
            own = s.view()['state']['self']
            self.assertEqual(own['uidBase'], 2)
            self.assertEqual([p['uid'] for p in own['temp'] if p], [2])
            self.assertEqual(list(s.view()['needs']), ['/self/shop/slots'])
            self.assertFalse(s.issue(s.view()['seq']+1, BUY)['applied'])

    def test_unconfirmed_buy_invalidates_counters(self):
        s = self.start()
        first = s.view()
        s.issue(1, BUY)
        s.observe(1, {'self': {k: first['state']['self'][k]
                               for k in ('hand', 'board', 'temp', 'shop', 'funds')}},
                  stats=dict(buys=None, spent=None, gold=None, gainedChess=None))
        self.assertNotIn('buys', s.view()['stats'])
        self.assertIn('/stats/spent', s.view()['needs'])
        s = self.engine.restore_session(s.save())
        s.observe(2, {}, stats=first['stats'])
        self.assertTrue(s.issue(2, BUY)['applied'])
        self.assertEqual(s.view()['stats']['buys'], 1)
        self.assertEqual(s.view()['stats']['spent'], 2)

    def test_merge_raw_or_final_gift(self):
        for raw in (True, False):
            st = state()
            st['self']['temp'][4] = dict(kind='item', id=ITEM, uid=5)
            st['self']['shop']['slots'] = [dict(CARD, id='chess_char_2_14_a')]
            s = self.start(st)
            s.issue(1, dict(BUY, id='chess_char_2_14_a'))
            self.assertTrue(s.issue(2, dict(op='refresh'))['applied'])
            s = self.engine.restore_session(s.save())
            self.assertFalse(any(s.view()['state']['self']['temp']))
            if raw:
                a = dict(op='gain', source='prep', grants=[dict(kind='item', id=ITEM)])
                self.assertTrue(s.issue(3, a)['applied'])
                self.assertEqual(s.issue(3, a)['status'], 'duplicate')
            else:
                s.observe(1, {}, rack={3: None, 4: dict(kind='item', id=ITEM[:-1]+'b')})
            self.assertEqual([p['id'] for p in s.view()['state']['self']['temp'] if p], [ITEM[:-1]+'b'])
            self.assertEqual(list(s.view()['needs']), ['/self/shop/slots'])

    def test_prep_batch_needs_all_raw_items_or_sparse_final_cells(self):
        st = state()
        st['self']['board'] = [dict(CARD, id='chess_char_4_24_b', uid=1, row=9, col=3, dir='RIGHT')]
        s = self.start(st)
        r = s.observe(1, {'match': dict(round=2)}, round_start=True)
        self.assertEqual(r['prep']['randomItems'], 2)
        saved = s.save()
        a = dict(kind='item', id=ITEM)
        b = dict(kind='item', id='chess_item_1_02_e_a')
        gain = dict(op='gain', source='prep', grants=[a])
        self.assertFalse(s.issue(1, gain)['applied'])
        self.assertEqual(s.save(), saved)
        self.assertTrue(s.issue(1, dict(gain, grants=[a, b]))['applied'])
        self.assertEqual([p['id'] for p in s.view()['state']['self']['temp'] if p], [b['id'], a['id']])
        s = self.engine.restore_session(saved)
        s.observe(2, {}, rack={4: a})
        self.assertIn('/self/temp/3', s.view()['needs'])
        self.assertFalse(s.issue(1, gain)['applied'])
        s.observe(3, {}, rack={3: b})
        self.assertNotIn('/self/temp/3', s.view()['needs'])

    def test_round_command_uses_survive_corrections(self):
        st = state()
        st['self'].update(bandId='band_price', command=dict(effectId='aceffect_band_73', usesLeft=0))
        for observed in (False, True):
            s = self.start(st)
            self.assertEqual(s.view()['command']['usesLeft'], 0)
            delta = {'match': dict(round=2)}
            if observed:
                delta['self'] = dict(command=st['self']['command'])
            s.observe(1, delta, round_start=True)
            s.observe(2, {}, hand={2: CARD})
            self.assertEqual(self.engine.restore_session(s.save()).view()['command']['usesLeft'], int(not observed))

    def test_random_item_merge_reward_needs_screen(self):
        item = 'chess_item_1_04_e_a'
        st = state()
        st['self']['bandId'] = 'band_equipment'
        st['self']['temp'][4] = dict(kind='item', id=item, uid=1)
        st['self']['shop']['slots'] = [dict(CARD, id='chess_char_2_14_a')]
        s = self.start(st)
        r = s.issue(1, dict(BUY, id='chess_char_2_14_a'))
        self.assertIn('/self/shop/rewardOffer', r['needs'])
        raw = self.engine.restore_session(s.save())
        raw.issue(2, dict(op='gain', source='prep', grants=[dict(kind='item', id=ITEM)]))
        self.assertTrue(raw.issue(3, dict(op='refresh'))['applied'])
        s.observe(1, {}, rack={3: None, 4: dict(kind='item', id=item[:-1]+'b')})
        self.assertFalse(s.issue(2, dict(op='refresh'))['applied'])
        s.observe(2, {'self': dict(shop=dict(rewardOffer=None))})
        self.assertTrue(s.issue(2, dict(op='refresh'))['applied'])

    def test_refresh_grant_only_once_in_round(self):
        for raw in (False, True):
            st = state()
            st['self']['bandId'] = 'band_bond'
            s = self.start(st)
            for i in range(1, 9):
                r = s.issue(s.view()['seq']+1, dict(op='refresh'))
                self.assertTrue(r['applied'], r)
                self.assertEqual(r.get('randomChess', 0), int(i == 4))
                if i == 4:
                    if raw:
                        self.assertTrue(s.issue(5, dict(op='gain', source='choice', grants=[CARD]))['applied'])
                    else:
                        s.observe(1, {}, hand={9: CARD})
                    s = self.engine.restore_session(s.save())

    def test_prep_gift_once_and_takeover(self):
        st = state()
        st['self']['board'] = [dict(CARD, id='chess_char_4_24_a', uid=1, row=9, col=3, dir='RIGHT')]
        s = self.start(st)
        frame = {'match': dict(round=2)}
        r = s.observe(1, frame, round_start=True)
        self.assertEqual(r['prep']['randomItems'], 1)
        self.assertIn('/self/temp/4', r['needs'])
        s = self.engine.restore_session(s.save())
        self.assertEqual(s.observe(1, frame, round_start=True)['status'], 'duplicate')
        self.assertNotIn('prep', s.observe(2, frame, round_start=True))
        s.observe(3, {}, rack={4: dict(kind='item', id=ITEM)})
        self.assertEqual(s.view()['state']['self']['uidBase'], 2)
        s = self.start(st)
        self.assertNotIn('/self/temp/4', s.observe(1, frame)['needs'])
        s = self.start(st)
        self.assertNotIn('/self/temp/4', s.observe(1, frame, round_start=True, rack={4: None})['needs'])

    def test_move_rotate_equip_and_destroy(self):
        st = state()
        own = st['self']
        own['hand'][0] = CARD
        own['temp'][4] = dict(kind='item', id=ITEM)
        own['temp'][3] = dict(kind='item', id='chess_item_1_02_e_a')
        s = self.start(st)
        hand = dict(area='hand', idx=0)
        self.assertTrue(s.issue(1, {'op':'equip', 'from':dict(area='temp', idx=4), 'target':hand})['applied'])
        tile = dict(area='board', row=9, col=3)
        for seq, direction in enumerate(('RIGHT', 'LEFT'), 2):
            s = self.engine.restore_session(s.save())
            r = s.issue(seq, {'op':'move', 'from':hand if seq == 2 else tile, 'to':tile, 'dir':direction})
            self.assertTrue(r['applied'], r)
            self.assertEqual(r['patch']['board'][0]['dir'], direction)
        self.assertFalse(s.issue(4, {'op':'move', 'from':tile, 'to':dict(area='hand', idx=20)})['applied'])
        self.assertEqual(s.view()['state']['self']['board'][0]['items'], [ITEM])
        self.assertTrue(s.issue(4, {'op':'destroy', 'from':dict(area='temp', idx=3)})['applied'])
        self.assertFalse(any(s.view()['state']['self']['temp']))

    def test_withdraw_then_hand_only_next_round(self):
        for rnd, count in ((6, 1), (9, 2)):
            st = state()
            st['self']['hand'][:4] = [dict(CARD, uid=20+i) for i in range(4)]
            st['self']['board'] = [dict(CARD, uid=i+1, row=9+i//5, col=1+i%5, dir='RIGHT',
                                         items=[(ITEM, 'chess_item_1_02_e_a')[i]] if i < count else [],
                                         itemUids=[30+i] if i < count else []) for i in range(8+count)]
            st['match']['round'] = rnd-1
            st['self']['uidBase'] = 40
            s = self.engine.session(st, version=VERSION)
            for i in range(count):
                r = s.issue(i+1, dict(op='move', uid=i+1, to=dict(area='hand', idx=i+4)))
                self.assertTrue(r['applied'], r)
            s = self.engine.restore_session(s.save())
            hand = [dict(CARD) if v else None for v in s.view()['state']['self']['hand']]
            s.observe(1, {'match': dict(round=rnd), 'self': dict(hand=hand)}, round_start=True)
            own = s.view()['state']['self']
            self.assertEqual(len(own['board']), 8)
            pieces = own['board'] + list(filter(None, own['hand']))
            self.assertEqual(len(set(p['uid'] for p in pieces)), 12+count)
            for i in range(count):
                self.assertEqual(own['hand'][4+i]['itemUids'], [30+i])

    def test_random_command_and_known_targets(self):
        st = state()
        st['self']['bandId'] = 'band_transfer'
        s = self.start(st)
        self.assertEqual(s.view()['command']['currentCost'], 0)
        r = s.issue(1, dict(op='command', target=dict(slot=0)))
        self.assertEqual(list(r['needs']), ['/self/shop/slots/0'])
        for _ in range(2):
            self.assertNotIn(dict(slot=0), s.view()['command']['targets'])
            self.assertFalse(s.issue(2, BUY)['applied'])
            s = self.engine.restore_session(s.save())
        self.assertTrue(s.issue(2, dict(BUY, slot=1))['applied'])
        self.assertIsNone(s.view()['state']['self']['shop']['slots'][0])
        st['self']['bandId'] = 'band_support'
        s = self.start(st)
        self.assertEqual(s.issue(1, dict(op='command'))['patch']['funds'], 9)
        self.assertFalse(any(a['kind'] == 'buy' for a in s.inputs('econ')[1]))
        self.assertEqual(s.view()['command']['usesLeft'], 2)

    def test_consume_item_and_read_random_recruit(self):
        st = state()
        st['self']['hand'][0] = dict(CARD, uid=1)
        st['self']['temp'][4] = dict(kind='item', id='chess_item_5_03_e_a', uid=2)
        s = self.start(st)
        r = s.issue(1, dict(op='equip', itemUid=2, targetUid=1))
        self.assertIn('/self/hand/9', r['needs'])
        self.assertFalse(any(s.view()['state']['self']['temp']))
        s = self.engine.restore_session(s.save())
        s.observe(1, {}, hand={9: CARD})
        self.assertEqual(s.view()['state']['self']['hand'][9]['uid'], 3)
        self.assertFalse(s.view()['needs'])

    def test_r14_item_candidate_executes_with_unknown_hand(self):
        st = state()
        st['match']['round'] = 14
        st['self']['shop']['slots'] = [CARD, dict(kind='item', id=ITEM, price=1, sold=False)]
        s = self.engine.session(st, version=VERSION, stats=dict(extra={}, counters={}))
        s.observe(1, {}, hand={2: dict(occupied=True)})
        buys = [a['idx'] for a in s.inputs('econ')[1] if a['kind'] == 'buy']
        self.assertEqual(buys, [1])
        r = s.issue(1, dict(op='buy', slot=buys[0], id=ITEM, price=1))
        self.assertTrue(r['applied'], r)
        own = s.view()['state']['self']
        self.assertEqual(own['funds'], 9)
        self.assertTrue(own['shop']['slots'][1]['sold'])
        self.assertIsNone(own['temp'][4])
        self.assertIn('/self/temp/4', r['needs'])
        self.assertNotIn('temp', r['patch'])
        self.assertIsNone(s.save()['engine']['temp'][4])
        self.assertEqual(own['hand'][2], dict(occupied=True))
        self.assertIn('/self/hand/2', s.view()['needs'])

        s.observe(2, {}, rack={4: None}, hand={2: dict(CARD, items=[ITEM[:-1]+'b'], itemUids=[8])})
        self.assertFalse(s.view()['needs'])
        self.assertFalse(any(s.view()['state']['self']['temp']))

    def test_replace_selected_attachment(self):
        st = state()
        st['self']['hand'][0] = dict(CARD, uid=1, items=[ITEM, 'chess_item_1_02_e_a'], itemUids=[2, 3])
        st['self']['temp'][4] = dict(kind='item', id='chess_item_1_05_e_a', uid=4)
        equip = dict(op='equip', itemUid=4, targetUid=1)
        for selector, kept in (({}, 3), (dict(replaceSlot=1), 2), (dict(replaceUid=3), 2),
                               (dict(replace=3), 2)):
            s = self.start(st)
            r = s.issue(1, dict(equip, **selector))
            self.assertTrue(r['applied'], r)
            own = self.engine.restore_session(s.save()).view()['state']['self']
            self.assertEqual(own['hand'][0]['itemUids'], [kept, 4])
            self.assertFalse(any(own['temp']))
        s = self.start(st)
        for bad in (dict(replaceUid=99), dict(replaceSlot=2), dict(replaceSlot=0, replaceUid=3)):
            self.assertFalse(s.issue(1, dict(equip, **bad))['applied'])
            self.assertEqual(s.view()['state']['self']['hand'][0]['itemUids'], [2, 3])
        st['self']['temp'][4]['id'] = 'chess_item_1_03_e_a'
        s = self.start(st)
        self.assertTrue(s.issue(1, dict(equip, replaceUid=3))['applied'])
        self.assertEqual(s.view()['state']['self']['hand'][0]['itemUids'], [2])

    def test_deferred_prep_after_hand_read(self):
        for same_frame in (False, True):
            st = state()
            st['self']['board'] = [dict(CARD, id='chess_char_4_24_a', uid=1, row=9, col=3, dir='RIGHT')]
            s = self.start(st)
            s.observe(1, {}, hand={2: dict(occupied=True)})
            hand = [None]*10
            hand[2] = CARD
            delta = {'match': dict(round=2)}
            if same_frame:
                delta['self'] = dict(hand=hand)
            result = s.observe(2, delta, round_start=True)
            if not same_frame:
                self.assertIn('/self/hand/2', result['prep']['observe'])
                s = self.engine.restore_session(s.save())
                result = s.observe(3, {}, hand={2: CARD})
            self.assertEqual(result['prep']['randomItems'], 1)
            self.assertIn('/self/temp/4', s.view()['needs'])
            s = self.engine.restore_session(s.save())
            self.assertNotIn('prep', s.observe(4, {}, hand={2: CARD}, round_start=True))
            self.assertNotIn('/self/temp/4', s.observe(5, {}, rack={4: None})['needs'])

    def test_occupied_unknown_is_not_an_empty_target(self):
        s = self.start()
        s.observe(1, {}, hand={9: dict(occupied=True)})
        self.assertNotIn('buy', {a['kind'] for a in s.inputs('econ')[1]})
        self.assertIn('/self/hand/9', s.issue(1, BUY)['observe'])
        self.assertTrue(s.issue(1, dict(op='refresh'))['applied'])
        self.assertEqual(s.view()['state']['self']['hand'][9], dict(occupied=True))
        self.assertNotIn('buy', {a['kind'] for a in s.inputs('econ')[1]})
        s.observe(2, {'self': {'shop': {'slots': [CARD]}}}, hand={9: None})
        self.assertTrue(s.issue(2, BUY)['applied'])

    def test_r15_reward_physical_slots(self):
        st = state()
        st['match']['round'] = 15
        st['self']['uidBase'] = 0
        s = self.engine.session(st, version=VERSION, stats=dict(extra={}, counters={}))
        def show(frame, cards):
            s.observe(frame, {'self': dict(shop=dict(rewardOffer=dict(slots=cards)))})
        a = dict(CARD, price=0)
        b = dict(a, id='chess_char_1_02_a')
        show(1, [a, None])
        self.assertIsNone(s.view()['state']['self']['shop']['rewardOffer']['slots'][1])
        take = dict(BUY, op='reward', price=0)
        self.assertTrue(s.issue(1, take)['applied'])
        s = self.engine.restore_session(s.save())
        # A complementary partial observation cannot confirm the next group.
        s.observe(2, {'self': dict(shop=dict(rewardPending=True))})
        self.assertFalse(s.issue(2, dict(take, slot=1, id=b['id']))['applied'])
        show(3, [b, None])
        self.assertTrue(s.issue(2, dict(take, id=b['id']))['applied'])
        self.assertEqual([p['id'] for p in s.view()['state']['self']['hand'] if p], [b['id'], a['id']])

    def test_random_equipment(self):
        st = state()
        st['self']['shop']['slots'] = [dict(CARD, id='chess_char_2_14_a')]
        s = self.start(st)
        r = s.issue(1, dict(BUY, id='chess_char_2_14_a'))
        self.assertEqual(r['rackSlots'], [4])
        own = s.view()['state']['self']
        self.assertEqual(own['funds'], 8)
        self.assertNotIn('uidBase', own)
        self.assertFalse(any(own['temp']))
        s.observe(1, {'self': {'uidBase': 3}}, rack={4: dict(kind='item', id=ITEM, uid=3)})
        self.assertFalse(s.view()['needs'])


def load_tests(loader, tests, pattern):
    # Exercise the bench against the same live tables in the live-only CI process.
    from tests import bench_suite
    tests.addTests(loader.loadTestsFromModule(bench_suite))
    return tests


if __name__ == '__main__':
    unittest.main()
