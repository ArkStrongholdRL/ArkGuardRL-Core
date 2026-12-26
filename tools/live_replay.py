"""Offline audit of Harness decisions.jsonl and *-trajectory.jsonl. No device calls or local draws."""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re
from statistics import median
from time import perf_counter_ns

from arkguardrl_core.live import LiveEngine


def decode(name, receipt, own):
    match = re.fullmatch(r'(buy|sell|reward)(\d+)', name)
    if not match:
        if name in ('freeze', 'refresh', 'level'):
            return dict(op='upgrade' if name == 'level' else name)
        return None
    op, slot = match.groups()
    if op != 'sell':
        return dict(op=op, slot=int(slot), id=receipt.get('id'), price=receipt.get('price'))
    if 'handSlot' in receipt:
        area, index = 'hand', receipt['handSlot']
    else:
        area = 'board'
        index = next((i for i, p in enumerate(own[area])
                      if (p['row'], p['col']) == (receipt.get('row'), receipt.get('col'))), None)
    if index is None or not own[area][index]:
        return None
    p = own[area][index]
    return dict(op=op, slot=index, area=area, id=p['id'], uid=p['uid'], price=receipt.get('price'))


def screen(state):
    own = state.get('self') or state['own']
    shop = own['shop']
    shop['slots'] = [s if s and s.get('id') and s.get('price') is not None else None
                     for s in shop.get('slots') or []]
    if (shop.get('refreshPrice') or 0) > 0:
        shop['freeRefreshes'] = 0
    return {'match': state.get('match') or state['public'], 'self': own, 'config': state['config'],
            'unread': state.get('unread', [])}


class Audit:
    def __init__(self):
        self.counts = defaultdict(Counter)
        self.times = defaultdict(list)
        self.first = {}
        self.problems = []

    def measure(self, group, call, *args, **kwargs):
        start = perf_counter_ns()
        result = call(*args, **kwargs)
        self.times[group].append((perf_counter_ns()-start)/1e6)
        self.counts[group][result['status']] += 1
        return result

    def replay(self, source, file):
        session = None
        seq = 0
        attachments = {}
        previous = None

        def observe(line, snapshot):
            report = session.observe(line * 2, snapshot, confirm=True, round_start=True)
            if difference := report.get('divergence'):
                field = difference['field']
                self.counts['snapshot_conflicts'][field] += 1
                self.first.setdefault('snapshot', [str(file), line, difference['seq'], field])
                self.problems.append(dict(file=str(file), previous=previous, line=line, **difference))

        for line, raw in enumerate(file.read_text().splitlines(), 1):
            event = json.loads(raw)
            result = event['result'] if isinstance(event.get('result'), dict) else {}
            receipt = result.get('receipt', result)
            if session and event.get('decision') == 'equip income doll' and receipt.get('sourceCleared'):
                slot, after = receipt['itemSlot'], receipt['slotAfter']
                if after['screenSlot'] == slot and after['status'] == 'empty':
                    # Separate the pre-use balance from the verified post-use slot.
                    observe(line, {'self': {'funds': receipt['before']['funds']}})
                    session.observe(line * 2 + 1, {}, rack={slot: None})
                    self.counts['observations']['cleared_rack'] += 1
                continue
            if not isinstance(event.get('action'), str) or not event.get('state'):
                continue
            st = screen(event['state'])
            own = st['self']
            # Older logs omit itemUids on worn items. Recover only identities
            # linked by an actual equipment receipt and the pre-layout rack.
            for piece in own['board'] + own['hand']:
                if not piece or not piece.get('items') or 'itemUids' in piece:
                    continue
                ids = [attachments.get((piece['uid'], item)) for item in piece['items']]
                if None not in ids and len(set(ids)) == len(ids):
                    piece['itemUids'] = ids
            if event['action'] == 'end':
                if session:
                    observe(line, st)
                    self.counts['observations']['before_layout'] += 1
                rack = {p['uid']: p['id'] for p in own['temp'] if p}
                for equip in result.get('equipment') or []:
                    if equip.get('item') in rack and equip.get('target'):
                        uid = equip['item']
                        attachments[equip['target'], rack[uid]] = uid
                continue
            action = decode(event['action'], receipt, own)
            if not action:
                continue
            if action['op'] == 'reward' and result.get('item') is not None:
                action['sourceItemUid'] = result['item']
            if session is None:
                data = source / 'data/stronghold-protocol/act3autochess-v3_1_2'
                engine = LiveEngine(source, data, mode=st['config']['modeId'])
                version = json.loads((data / 'config.json').read_text())['version']['id']
                session = engine.session(st, version=version, opening=st['match']['round'] == 1)
            else:
                observe(line, st)
            trade = action['op'] in ('buy', 'sell', 'reward')
            if trade:
                self.measure('transaction', engine.transaction, st, action, version=version)
            result = self.measure('trades' if trade else 'shop', session.issue, seq+1, action)
            self.counts['actions'][action['op']] += 1
            if not result.get('applied'):
                self.counts['unapplied'][result['reason']] += 1
                self.problems.append(dict(file=str(file), line=line, action=action, reason=result['reason'],
                                          missing=result.get('observe', [])))
                continue
            seq += 1
            previous = line
            after = receipt.get('after', {})
            current = session.view()['state']['self']
            for key in ('funds', 'level', 'frozen'):
                actual = after.get(key, receipt.get(key+'After'))
                predicted = (current if key == 'funds' else current['shop']).get(key)
                if actual is None or predicted is None:
                    continue
                self.counts['compared'][key] += 1
                if actual != predicted:
                    self.counts['receipt_conflicts'][key] += 1
                    self.first.setdefault('receipt', [file.name, line, seq, key, predicted, actual])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('logs', nargs='+', type=Path)
    args = parser.parse_args()
    audit = Audit()
    for path in args.logs:
        audit.replay(args.source, path)
    print(json.dumps(dict(counts=audit.counts, first=audit.first, problems=audit.problems,
                          median_ms={k: median(v) for k, v in audit.times.items()}), indent=2))
