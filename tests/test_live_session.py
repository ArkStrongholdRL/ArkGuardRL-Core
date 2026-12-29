"""Run in a fresh Python process because live and training configure different tables."""
import json
import os
from pathlib import Path
import unittest

from arkguardrl_core.live import LiveEngine, VERSION, resource_paths


CARD = dict(kind='chess', id='chess_char_1_07_a', price=2, sold=False)
BUY = dict(op='buy', slot=0, id=CARD['id'], price=2)
ITEM = 'chess_item_1_01_e_a'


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

    def test_single_batch_checkpoint(self):
        s = self.start()
        for i in range(2):
            self.assertTrue(s.issue(i + 1, dict(BUY, slot=i))['applied'])
        saved = json.loads(json.dumps(s.save()))
        self.assertEqual(saved['schema'], 2)
        self.assertEqual(saved['engine']['stats']['buys'], 2)
        self.assertIsNotNone(saved['anchor'])
        self.assertEqual(saved['pending'], [dict(seq=i + 1, action=dict(BUY, slot=i)) for i in range(2)])
        restored = self.engine.restore_session(saved)
        self.assertEqual(restored.issue(3, dict(BUY, slot=2)), s.issue(3, dict(BUY, slot=2)))
        self.assertEqual(restored.view(), s.view())
        restored.observe(1, {}, confirm=True)
        self.assertIsNone(restored.save()['anchor'])
        self.assertFalse(restored.save()['pending'])
        with self.assertRaises(RuntimeError):
            self.engine.restore_session(dict(saved, schema=1))

    def test_confirmed_prefix_survives_restart(self):
        s = self.start()
        s.issue(1, BUY)
        s.issue(2, dict(BUY, slot=1))
        s.observe(1, {}, confirm_through=1)
        s = self.engine.restore_session(s.save())
        self.assertEqual(s.observe(2, {}, missed=2)['rolledBack'], [2])
        self.assertEqual(s.view()['stats']['buys'], 1)
        self.assertEqual(s.view()['state']['self']['funds'], 8)
        self.assertEqual(s.issue(3, dict(BUY, slot=1))['patch']['hand'][8]['uid'], 3)

    def test_checkpoint_miss_and_retry(self):
        s = self.start()
        self.assertEqual(s.issue(1, BUY)['status'], 'exact')
        s = self.engine.restore_session(json.loads(json.dumps(s.save())))
        self.assertEqual(s.issue(1, BUY)['status'], 'duplicate')
        self.assertEqual(s.view()['state']['self']['funds'], 8)
        r = s.observe(1, {'self': {'funds': 10}})
        self.assertEqual(r['divergence']['field'], '/self/funds')
        self.assertEqual(r['rolledBack'], [1])
        self.assertEqual(s.view()['stats']['buys'], 0)
        self.assertEqual(s.issue(2, BUY)['patch']['hand'][9]['uid'], 2)
        self.assertEqual(s.observe(1, {}, missed=2)['status'], 'duplicate')
        s.observe(2, {}, confirm=True)
        self.assertFalse(s.view()['pending'])
        self.assertTrue(s.inputs('econ')[1])
        self.assertEqual(self.start().view()['seq'], 0)

    def test_merge_and_multi_pick(self):
        s = self.start()
        for i in range(3):
            result = s.issue(i+1, dict(BUY, slot=i))
            self.assertTrue(result['applied'], result)
        self.assertEqual(result['patch']['merges']['chess'], 1)
        self.assertTrue(s.view()['state']['self']['shop']['rewardQueue'])
        offer = dict(slots=[dict(CARD, price=0)]*2, picks=2, taken=0)
        s.observe(1, {'self': {'shop': {'rewardOffer': offer}}}, confirm=True)
        for i in range(2):
            a = dict(BUY, op='reward', price=0, slot=i)
            r = s.issue(4+i, a)
            self.assertEqual(r['patch']['rewards']['consumed'], bool(i))
            s = self.engine.restore_session(s.save())
            self.assertEqual(s.issue(4+i, a)['status'], 'duplicate')
        self.assertEqual(s.view()['state']['self']['funds'], 4)
        self.assertIn('/self/shop/rewardOffer', s.view()['needs'])

    def test_return_equipment_and_keep_high_water(self):
        st = state()
        st['self']['hand'][0] = dict(CARD, uid=9, items=[ITEM], itemUids=[6])
        s = self.start(st)
        sale = dict(BUY, op='sell', area='hand', uid=9, price=1)
        r = s.issue(1, sale)
        self.assertEqual(r['patch']['temp'][4]['uid'], 6)
        self.assertEqual(s.issue(2, BUY)['patch']['hand'][9]['uid'], 10)
        self.assertEqual(s.observe(1, {}, missed=2)['rolledBack'], [2])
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
        s.observe(1, {'self': {'shop': {'slots': [CARD]}}}, confirm=True)
        self.assertEqual(s.issue(5, BUY)['patch']['funds'], 2)
        s.observe(2, {'match': {'round': 2}}, confirm=True, round_start=True)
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
        self.assertIsNone(s.observe(1, {'self': {'shop': overlay}}, confirm=True)['divergence'])
        shop = s.view()['state']['self']['shop']
        self.assertTrue(shop['frozen'])
        self.assertEqual(len(shop['slots']), 3)

    def test_observed_grants_and_consumed_target(self):
        s = self.start()
        grant = dict(op='gain', source='prep', grants=[dict(kind='item', id=ITEM, slot=4, golden=False)])
        self.assertTrue(s.issue(1, grant)['applied'])
        self.assertFalse(s.view()['pending'])
        self.assertEqual(s.view()['stats']['steps'], 0)
        self.assertEqual(s.issue(1, grant)['status'], 'duplicate')
        r = s.issue(2, dict(op='gain', source='choice', grants=[CARD]))
        uid = r['patch']['hand'][9]['uid']
        s.observe(1, {'self': {'shop': {'rewardOffer': {'slots': [dict(CARD, price=0)]}}}})
        r = s.issue(3, dict(BUY, op='reward', price=0, consumeUid=uid))
        self.assertTrue(r['applied'], r)
        self.assertNotEqual(s.view()['state']['self']['hand'][9]['uid'], uid)
        self.assertEqual(s.view()['state']['self']['funds'], 10)

    def test_grant_waits_for_pending_input_without_consuming_sequence(self):
        s = self.start()
        s.issue(1, dict(op='freeze'))
        gain = dict(op='gain', source='prep', grants=[dict(kind='item', id=ITEM, slot=4)])
        self.assertFalse(s.issue(2, gain)['applied'])
        self.assertEqual(s.observe(1, {}, missed=1)['rolledBack'], [1])
        self.assertTrue(s.issue(2, gain)['applied'])
        self.assertEqual(s.view()['state']['self']['temp'][4]['id'], ITEM)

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
        r = s.observe(2, {'self': {'shop': {'slots': slots}}}, confirm=True)
        self.assertFalse(r['rolledBack'])
        own = s.view()['state']['self']
        self.assertEqual((own['shop']['level'], own['funds'], own['hand'][9]['id']), (2, 3, CARD['id']))
        self.assertNotIn('self.shop.slots[2]', s.view()['state']['unread'])

    def test_sparse_rack_does_not_reinstall_missed_item(self):
        st = state()
        st['self']['shop']['slots'].append(dict(kind='item', id=ITEM, price=1))
        s = self.start(st)
        s.issue(1, dict(op='buy', slot=3, id=ITEM, price=1))
        self.assertEqual(s.view()['state']['self']['temp'][4]['id'], ITEM)
        r = s.observe(1, {'self': {'funds': 10}}, rack={0: None})
        self.assertEqual(r['rolledBack'], [1])
        self.assertEqual(s.view()['state']['self']['temp'], [None]*5)

    def test_layout_is_not_purchase_receipt(self):
        s = self.start()
        s.issue(1, BUY)
        own = s.view()['state']['self']
        piece = own['hand'][9]
        own['hand'][9] = None
        s.sync_layout(1, hand=own['hand'], temp=own['temp'], board=[dict(piece, row=1, col=2, dir=1)],
                      uidBase=own['uidBase'])
        self.assertEqual(s.view()['pending'], [1])
        s.observe(2, {'self': {'funds': 8}}, confirm=True)
        self.assertEqual(s.view()['stats']['gold'], 2)
        self.assertEqual(s.view()['state']['self']['board'][0]['id'], CARD['id'])

    def test_settlement_waits_for_accepted_holdings(self):
        s = self.start()
        s.issue(1, BUY)
        own = s.view()['state']['self']
        piece = own['hand'].pop()
        s.sync_layout(1, hand=own['hand']+[None], temp=own['temp'],
                      board=[dict(piece, row=1, col=2)], uidBase=own['uidBase'])
        s.observe(2, {}, missed=1)
        self.assertIn('/self/hand', s.view()['needs'])
        self.assertFalse(s.issue(2, BUY)['applied'])
        before = s.save()
        card = dict(CARD, uid=15)
        result = s.observe(3, {}, settled_seq=2, hand={5: card})
        self.assertEqual(result['status'], 'unapplied')
        self.assertEqual(before, s.save())
        s = self.engine.restore_session(json.loads(json.dumps(before)))
        hand = [None]*10
        hand[5] = card
        s.observe(3, {'self': {'hand': hand, 'board': []}}, settled_seq=2)
        view = s.view()
        self.assertEqual(view['seq'], 2)
        self.assertEqual(view['state']['self']['hand'][5], card)
        self.assertTrue({'/self/funds', '/self/shop/slots'} <= view['needs'].keys())
        self.assertFalse(s.issue(3, BUY)['applied'])
        self.assertEqual(s.observe(4, {}, settled_seq=2)['status'], 'duplicate')
        self.assertEqual(view, s.view())

    def test_same_frame_moves_and_uid_reservations(self):
        st = state()
        st['self']['hand'][1] = dict(CARD, uid=1, items=[ITEM], itemUids=[6])
        s = self.start(st)
        s.observe(1, {}, hand={1: None}, board={(2, 3): dict(CARD, uid=1, items=[ITEM])})
        self.assertEqual(s.view()['state']['self']['board'][0]['itemUids'], [6])
        s.observe(2, {'self': {'board': [dict(CARD, row=1, col=2, uid=7, items=[ITEM], itemUids=[8])]}},
                  hand={0: CARD, 1: dict(CARD, uid=9, items=[ITEM], itemUids=[10])})
        self.assertEqual(s.view()['state']['self']['hand'][0]['uid'], 11)

    def test_layout_replacement_does_not_restore_destroyed_item(self):
        st = state()
        own = st['self']
        own['board'] = [dict(CARD, row=1, col=2, uid=1, items=[ITEM], itemUids=[6])]
        own['temp'][4] = dict(kind='item', id=ITEM, uid=7)
        s = self.start(st)
        s.issue(1, BUY)
        moved = s.view()['state']['self']
        moved['hand'][9] = None
        moved['board'][0]['itemUids'] = [7]
        s.sync_layout(1, hand=moved['hand'], temp=[None]*5, board=moved['board'], uidBase=moved['uidBase'])
        s.observe(2, {}, missed=1)
        del moved['board'][0]['itemUids']
        s.observe(3, {'self': {'board': moved['board'], 'hand': moved['hand'], 'temp': [None]*5}})
        self.assertNotIn('itemUids', s.view()['state']['self']['board'][0])
        self.assertIn('/self/board', s.issue(2, BUY)['observe'])

    def replay(self, events):
        import runpy
        import tempfile
        audit = runpy.run_path(str(Path(__file__).resolve().parents[1] / 'tools/live_replay.py'))['Audit']()
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / 'decisions.jsonl'
            log.write_text(''.join(json.dumps(event)+'\n' for event in events))
            return audit, audit.replay(self.paths, log)

    def test_replay_shop_submission_is_not_confirmation(self):
        st = dict(state(), config=dict(modeId='mode_single_20'))
        for action, key, before, after in [('freeze', 'frozen', False, True), ('refresh', 'funds', 10, 9),
                                            ('level', 'level', 1, 2)]:
            receipt = dict(clicked=True, before={key: before}, after={key: after})
            event = dict(state=st, action=action, result=receipt)
            audit, view = self.replay([event])
            self.assertEqual(view['pending'], [1], audit.summary())
            self.assertFalse(audit.counts['observations']['measured_receipts'])
            self.assertFalse(audit.counts['compared'])
            audit, view = self.replay([event, dict(state=st, action='end')])
            self.assertEqual(audit.first['snapshot'][2], 1)

    def test_replay_next_read_confirms_refresh(self):
        st = dict(state(), config=dict(modeId='mode_single_20'))
        after = dict(state(), config=st['config'])
        after['self']['funds'] = 9
        events = [dict(state=st, action='refresh', result=dict(clicked=True, before=dict(funds=10),
                                                                after=dict(funds=9))),
                  dict(state=after, action='buy0', result=dict(submitted=True, fundsBefore=9, **CARD))]
        audit, view = self.replay(events)
        self.assertEqual(audit.counts['observations']['confirmed_by_next_read'], 1, audit.summary())
        self.assertEqual(view['pending'], [2])

    def test_settlement_requires_tactic_read_after_unprojected_purchase(self):
        st = state()
        own = st['self']
        own['tacticUpgrades'] = {'chess': 1}
        own['hand'][0] = dict(CARD, uid=1, items=[ITEM])
        s = self.start(st)
        self.assertFalse(s.issue(1, BUY)['applied'])
        s = self.engine.restore_session(s.save())
        own['hand'][0]['itemUids'] = [2]
        own['hand'][9] = dict(CARD, uid=3, id='chess_char_1_07_b')
        own['shop']['slots'][0] = None
        s.observe(1, {'self': dict(hand=own['hand'], funds=8, shop=own['shop'])}, settled_seq=1)
        s = self.engine.restore_session(s.save())
        self.assertIn('/self/tacticUpgrades', s.view()['needs'])
        self.assertIn('/self/tacticUpgrades', s.issue(2, dict(BUY, slot=1))['observe'])
        s.observe(2, {'self': {'tacticUpgrades': {}}}, stats={'extra': {}, 'counters': {}, 'gold': 2})
        self.assertNotIn('/self/tacticUpgrades', s.view()['needs'])
        result = s.issue(2, dict(BUY, slot=1))
        self.assertTrue(result['applied'], result)
        self.assertEqual(result['patch']['hand'][8]['id'], CARD['id'])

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

    def test_replay_old_copy_is_not_a_purchase(self):
        for uid in ({'uid': 7}, {}):
            st = dict(state(), config=dict(modeId='mode_single_20'))
            st['self']['hand'][0] = dict(CARD, uid=7)
            event = dict(state=st, action='buy0', result=dict(submitted=True, **CARD))
            scan = dict(round=1, decision='calibration', result=dict(hand=[
                dict(screenSlot=0, status='empty'), dict(screenSlot=9, status='occupied', id=CARD['id'], **uid)]))
            audit, view = self.replay([event, scan])
            self.assertFalse(audit.counts['observations']['confirmed_by_hand'])
            self.assertFalse(audit.settlements)
            self.assertEqual(view['state']['self']['funds'], 10)
            self.assertEqual(view['stats']['buys'], 0)
            self.assertEqual(view['state']['self']['hand'][9]['uid'], 7)
            # The same move cannot settle a rejected projection either.
            event['result']['price'] = 99
            audit, view = self.replay([event, scan])
            self.assertFalse(audit.settlements)
            self.assertEqual(view['seq'], 0)
            self.assertEqual(view['state']['self']['hand'][9]['uid'], 7)

    def test_replay_resumes_after_unprojected_shop_or_sale(self):
        for action, receipt in [('refresh', dict(clicked=True, price=99)),
                                ('sell0', dict(submitted=True, handSlot=0, price=99))]:
            st = dict(state(), config=dict(modeId='mode_single_20'))
            st['self']['hand'][0] = dict(CARD, uid=7)
            after = dict(state(), config=st['config'])
            after['self']['funds'] = 9
            after['self']['shop']['slots'][0] = None
            events = [dict(state=st, action=action, result=receipt),
                      dict(state=dict(after, unread=['self.hand']), action='refresh', result=dict(clicked=True)),
                      dict(state=dict(after, unread=['match.bossId']), action='freeze', result=dict(clicked=True))]
            audit, view = self.replay(events)
            self.assertEqual(sum(audit.counts['isolated_after_gap'].values()), 1)
            self.assertEqual(audit.counts['observations']['resumed_from_snapshot'], 1, audit.summary())
            self.assertEqual(len(audit.gaps), 1)
            self.assertTrue(view['state']['self']['shop']['frozen'])
            self.assertEqual(view['highWater'], 7)

    def test_replay_two_rewards_then_calibration(self):
        def reward(card, hand, base):
            st = dict(state(), config=dict(modeId='mode_multi_abyss'))
            st['match']['round'] = 15
            st['self'].update(hand=hand, uidBase=base, bandId='band_fang')
            st['self']['shop']['rewardOffer'] = dict(slots=[dict(card, price=0)])
            return dict(state=st, action='reward0', result=dict(receipt=dict(id=card['id'], price=0, submitted=True)))

        first = dict(CARD, id='chess_char_6_11_a', uid=97)
        second = dict(CARD, id='chess_char_6_18_a')
        held = [dict(CARD, id=f'chess_char_2_{n:02}_a', uid=uid) if uid else None
                for n, uid in enumerate([92, 11, 12, 13, None, 37, 16, 17, 18, 66], 5)]
        events = [reward(first, held, 96), reward(second, held[:4]+[first]+held[5:], 97)]
        scan = dict(round=15, decision='calibration', result=dict(hand=[
            dict(screenSlot=0, status='occupied', id='chess_char_5_04_a'),
            dict(screenSlot=4, status='empty'), dict(screenSlot=5, status='occupied', id=second['id']),
            dict(screenSlot=9, status='occupied', id=first['id'])]))
        audit, view = self.replay(events+[scan, scan])
        self.assertEqual(view['seq'], 2, audit.summary())
        self.assertFalse(view['pending'], audit.summary())
        own = view['state']['self']
        self.assertEqual([own['hand'][i] and own['hand'][i]['uid'] for i in (0, 4, 5, 9)], [99, None, 98, 97])
        self.assertEqual(view['highWater'], 99)
        self.assertEqual(len(own['temp']), 5)
        self.assertEqual(len(audit.settlements), 1, audit.summary())
        self.assertEqual(audit.settlements[0]['slot'], 5)
        self.assertEqual(audit.settlements[0]['hand'], {i: own['hand'][i] for i in (0, 4, 5, 9)})
        engine = LiveEngine(*self.paths, mode='mode_multi_abyss')
        s = engine.session(events[1]['state'], version=VERSION)
        action = dict(op='reward', id=second['id'], price=0, slot=0)
        self.assertFalse(s.issue(1, action)['applied'])
        cells = {r['screenSlot']: dict(id=r['id'], kind='chess') if r.get('id') else None
                 for r in scan['result']['hand']}
        s.observe(1, {}, hand=cells, settled_seq=1)
        original = s.view()['state']['self']['hand']
        self.assertEqual([original[i] and original[i]['uid'] for i in (0, 4, 5, 9)], [99, None, 98, 97])
        s = engine.restore_session(json.loads(json.dumps(s.save())))
        self.assertEqual(s.observe(2, {}, hand=cells, settled_seq=1)['status'], 'duplicate')
        s.observe(2, {}, hand=cells)
        self.assertEqual(s.view()['state']['self']['hand'], original)
        self.assertEqual(s.view()['highWater'], 99)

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

    def test_settlement_requires_consumed_source_to_leave_holdings(self):
        for area in ('temp', 'hand', 'board'):
            st = state()
            own = st['self']
            action = dict(BUY, op='reward', price=0)
            if area == 'temp':
                own['temp'][4] = dict(kind='item', id=ITEM, uid=4)
                action['sourceItemUid'] = 4
                cleared = dict(rack={4: None})
            else:
                piece = dict(CARD, id='chess_char_2_05_a', uid=4)
                action['consumeUid'] = 4
                if area == 'hand':
                    own['hand'][0] = piece
                    cleared = dict(hand={0: None})
                else:
                    own['board'] = [dict(piece, row=2, col=3)]
                    cleared = dict(board={(2, 3): None})
            s = self.start(st)
            self.assertFalse(s.issue(1, action)['applied'])
            before = s.save()
            report = s.observe(1, {}, hand={5: CARD}, settled_seq=1)
            self.assertEqual(report['status'], 'unapplied', area)
            self.assertEqual(before, s.save())
            s = self.engine.restore_session(s.save())
            cleared.setdefault('hand', {})[5] = CARD
            self.assertEqual(s.observe(1, {}, settled_seq=1, **cleared)['status'], 'observed')
            self.assertEqual(s.observe(2, {}, settled_seq=1)['status'], 'duplicate')
            held = s.view()['state']['self']
            self.assertEqual([p['uid'] for a in ('hand', 'temp', 'board') for p in held[a] if p], [5])

    def test_beacon_same_operator_receives_new_uid(self):
        st = state()
        st['self']['hand'][0] = dict(CARD, uid=4)
        st['self']['temp'][2] = dict(kind='item', id='chess_item_5_02_e_a', uid=5)
        s = self.start(st)
        action = dict(BUY, op='reward', price=0, consumeUid=4, sourceItemUid=5)
        self.assertFalse(s.issue(1, action)['applied'])
        self.assertEqual(s.observe(1, {}, hand={0: None, 5: CARD}, settled_seq=1)['sourceUid'], 5)
        self.assertEqual(s.observe(1, {}, hand={5: CARD}, rack={2: None}, settled_seq=1)['sourceUid'], 4)
        result = s.observe(1, {}, hand={0: None, 5: CARD}, rack={2: None}, settled_seq=1)
        self.assertEqual(result['status'], 'observed')
        self.assertEqual(s.view()['state']['self']['hand'][5]['uid'], 6)

    def test_freeze_rollback_retains_measured_tactic(self):
        st = state()
        st['self']['tacticUpgrades'] = {'chess': 1}
        s = self.start(st)
        self.assertFalse(s.issue(1, dict(BUY, price=99))['applied'])
        s.observe(1, {'self': dict(funds=8, shop=st['self']['shop'])},
                  hand={9: dict(CARD, id='chess_char_1_07_b')}, settled_seq=1,
                  stats={'extra': {}, 'counters': {}, 'gold': 2})
        self.assertIn('/self/tacticUpgrades', s.view()['needs'])
        self.assertTrue(s.issue(2, dict(op='freeze'))['applied'])
        s.observe(2, {'self': {'tacticUpgrades': {}}})
        s = self.engine.restore_session(s.save())
        self.assertEqual(s.observe(3, {}, missed=2)['rolledBack'], [2])
        self.assertEqual(s.view()['state']['self']['tacticUpgrades'], {})
        self.assertNotIn('/self/tacticUpgrades', s.view()['needs'])
        self.assertTrue(s.issue(3, dict(BUY, slot=1))['applied'])

    def test_replay_repeated_sighting_only_settles_once(self):
        for uid in ({'uid': 7}, {}):
            st = dict(state(), config=dict(modeId='mode_single_20'))
            st['self']['shop'].update(rewardOffer=dict(slots=[dict(CARD, price=0)]), freeRefreshes=None)
            event = dict(state=st, action='reward0', result=dict(submitted=True, id=CARD['id'], price=0))
            def scan(i, old):
                return dict(round=1, decision='calibration', result=dict(hand=[
                    dict(screenSlot=old, status='empty'),
                    dict(screenSlot=i, status='occupied', id=CARD['id'], **uid)]))
            audit, view = self.replay([event, event, scan(5, 4), scan(5, 4), scan(6, 5)])
            self.assertEqual(view['seq'], 1, audit.summary())
            self.assertEqual(len(audit.settlements), 1)
            self.assertEqual(len(audit.gaps), 1)
            two = scan(5, 4)
            two['result']['hand'].append(dict(screenSlot=6, status='occupied', id=CARD['id'],
                                              **({'uid': 8} if uid else {})))
            audit, view = self.replay([event, event, scan(5, 4), two, two])
            self.assertEqual(view['seq'], 2, audit.summary())
            self.assertEqual(len(audit.settlements), 2)
            self.assertFalse(audit.gaps)

    def test_unconfirmed_purchase_at_round_boundary(self):
        s = self.start()
        s.issue(1, BUY)
        s.observe(1, {'self': {'funds': 8}}, confirm=True)
        s.issue(2, dict(BUY, slot=1))
        r = s.observe(2, {'match': {'round': 2}}, round_start=True)
        self.assertEqual(r['unconfirmed'], [2])
        self.assertFalse(r['rolledBack'])
        self.assertFalse(s.view()['pending'])
        self.assertEqual(s.view()['stats']['gold'], 2)
        self.assertEqual(sum(bool(p) for p in s.view()['state']['self']['hand']), 1)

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
        st = state()
        st['self']['tacticUpgrades'] = {'chess': 1}
        s = self.start(st)
        r = s.issue(1, BUY)
        self.assertNotEqual(r['patch']['hand'][9]['id'], CARD['id'])
        self.assertEqual(s.view()['state']['self']['tacticUpgrades'], {})
        s = self.engine.restore_session(s.save())
        self.assertEqual(s.issue(2, dict(BUY, slot=1))['patch']['hand'][8]['id'], CARD['id'])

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
        self.assertIsNone(s.observe(1, observed, confirm=True)['divergence'])
        self.assertEqual(s.view()['stats']['gold'], 5)
        self.assertEqual(s.issue(2, dict(BUY, slot=1))['patch']['funds'], 3)

    def test_expansion_tracks_unread_card_without_masking_other_changes(self):
        st = state()
        st['unread'] = ['self.shop.slots[1]']
        item = dict(kind='item', id=ITEM, price=1)
        st['self']['shop']['slots'] = [CARD, None, CARD, item]
        for changed in (False, True):
            s = self.start(st)
            s.issue(1, dict(op='upgrade'))
            slots = [item, None if changed else CARD, CARD, CARD, None]
            report = s.observe(1, {'self': {'shop': {'slots': slots}}}, confirm=True)
            self.assertEqual(bool(report['divergence']), changed)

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
        s.observe(1, {'self': {'temp': own['temp']}}, confirm=True)
        self.assertNotIn('uidBase', s.view()['state']['self'])
        s.observe(2, {'self': {k: own[k] for k in ('temp','board','hand')}})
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

    def test_order_and_first_divergence(self):
        s = self.start()
        self.assertEqual(s.issue(1, dict(BUY, price=0))['status'], 'rejected')
        with self.assertRaises(RuntimeError):
            s.issue(2, BUY)
        s.issue(1, BUY)
        s.issue(2, dict(BUY, slot=1))
        r = s.observe(1, {'self': {'funds': 8}}, confirm=True)
        self.assertEqual(r['divergence']['seq'], 2)
        self.assertEqual(s.view()['stats']['buys'], 1)
        self.assertEqual(s.issue(2, BUY)['status'], 'duplicate')
        self.assertFalse(s.view()['state']['self']['shop']['slots'][1]['sold'])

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
        s.observe(1, {'self': {'uidBase': 3}}, rack={4: dict(kind='item', id=ITEM, uid=3)}, confirm=True)
        self.assertFalse(s.view()['needs'])


if __name__ == '__main__':
    unittest.main()
