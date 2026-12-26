"""Run in a fresh Python process because live and training configure different tables."""
import json
import os
from pathlib import Path
import unittest

from arkguardrl_core.live import LiveEngine


VERSION = 'act3autochess@V3_1_2'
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
        cls.paths = d, d / 'data/stronghold-protocol/act3autochess-v3_1_2'
        cls.engine = LiveEngine(*cls.paths)

    def start(self, st=None):
        return self.engine.session(st or state(), version=VERSION, opening=True)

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

    def test_expanded_shop_waits_for_device_order(self):
        st = state()
        item = dict(kind='item', id=ITEM, price=1)
        st['self']['shop']['slots'].append(item)
        s = self.start(st)
        r = s.issue(1, dict(op='upgrade'))
        self.assertIn('slots', r['observe'])
        self.assertNotIn('slots', s.view()['state']['self']['shop'])
        observed = {'self': {'shop': {'slots': [item, CARD, CARD, CARD, None]}}}
        self.assertIsNone(s.observe(1, observed, confirm=True)['divergence'])
        self.assertEqual(s.view()['stats']['gold'], 5)
        self.assertEqual(s.issue(2, dict(BUY, slot=1))['patch']['funds'], 3)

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
