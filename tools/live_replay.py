"""Offline audit of Harness *-trajectory.jsonl. No device calls or local draws."""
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
    own = state['own']
    shop = own['shop']
    shop['slots'] = [s if s and s.get('id') and s.get('price') is not None else None
                     for s in shop.get('slots') or []]
    if (shop.get('refreshPrice') or 0) > 0:
        shop['freeRefreshes'] = 0
    return {'match': state['public'], 'self': own, 'config': state['config']}


class Audit:
    def __init__(self):
        self.counts = defaultdict(Counter)
        self.times = defaultdict(list)
        self.first = {}

    def measure(self, group, call, *args, **kwargs):
        start = perf_counter_ns()
        result = call(*args, **kwargs)
        self.times[group].append((perf_counter_ns()-start)/1e6)
        self.counts[group][result['status']] += 1
        return result

    def replay(self, source, file):
        session = None
        seq = 0
        for line, raw in enumerate(file.read_text().splitlines(), 1):
            event = json.loads(raw)
            if not event.get('action') or not event.get('state'):
                continue
            st = screen(event['state'])
            own = st['self']
            receipt = event.get('result') or {}
            receipt = receipt.get('receipt', receipt)
            action = decode(event['action'], receipt, own)
            if not action:
                continue
            if session is None:
                data = source / 'data/stronghold-protocol/act3autochess-v3_1_2'
                engine = LiveEngine(source, data, mode=st['config']['modeId'])
                version = json.loads((data / 'config.json').read_text())['version']['id']
                session = engine.session(st, version=version, opening=st['match']['round'] == 1)
            else:
                # Reconcile the previous prediction against the next available snapshot.
                frame = session.observe(line, st, confirm=True, round_start=True)
                if frame['divergence']:
                    field = frame['divergence']['field']
                    self.counts['snapshot_conflicts'][field] += 1
                    self.first.setdefault('snapshot', [file.name, line, frame['divergence']['seq'], field])
            trade = action['op'] in ('buy', 'sell', 'reward')
            if trade:
                self.measure('transaction', engine.transaction, st, action, version=version)
            result = self.measure('trades' if trade else 'shop', session.issue, seq+1, action)
            self.counts['actions'][action['op']] += 1
            if not result.get('applied'):
                self.counts['unapplied'][result['reason']] += 1
                continue
            seq += 1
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
    print(json.dumps(dict(counts=audit.counts, first=audit.first,
                          median_ms={k: median(v) for k, v in audit.times.items()}), indent=2))
