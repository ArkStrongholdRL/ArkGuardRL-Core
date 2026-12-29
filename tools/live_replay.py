"""Offline audit of Harness decisions.jsonl and *-trajectory.jsonl. No device calls or local draws."""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re
from statistics import median
from time import perf_counter_ns

from arkguardrl_core.live import LiveEngine, VERSION, resource_paths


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


def calibration(result):
    """Read only the physical slots actually examined, even after a failed scan."""
    cells = {}
    for row in result.get('hand') or []:
        if not row or 'screenSlot' not in row:
            continue
        slot = row['screenSlot']
        if row.get('status') == 'empty':
            cells[slot] = None
        elif row.get('status') == 'occupied':
            cells[slot] = (dict(id=row['id'], kind=row.get('kind') or 'chess')
                           if row.get('id') else dict(occupied=True))
    return cells


def apply_layout(session, actions):
    """Use completed move receipts, never a desired layout or deferred command."""
    view = session.view()
    own = view['state']['self']
    if not all(k in own for k in ('hand', 'board', 'temp', 'uidBase')):
        return 0
    hand = own['hand']
    board = {(p['row'], p['col']): p for p in own['board']}
    count = 0
    for step in actions:
        r = step.get('receipt') or {}
        if r.get('deferred') or r.get('submitted') is False or not {'row', 'col'} <= r.keys():
            continue
        uid, op = step.get('uid'), step.get('op')
        dest = r['row'], r['col']
        slot = r.get('handSlot')
        if op == 'deploy' and slot is not None:
            piece = hand[slot]
            if not piece or piece.get('uid') != uid or dest in board:
                continue
            hand[slot] = None
        elif op == 'bench' and slot is not None:
            if board.get(dest, {}).get('uid') != uid or hand[slot]:
                continue
            hand[slot] = board.pop(dest)
            for k in ('row', 'col', 'dir'):
                hand[slot].pop(k, None)
            count += 1
            continue
        elif op == 'move':
            src = r.get('fromRow'), r.get('fromCol')
            if src not in board or board[src].get('uid') != uid:
                continue
            piece = board.pop(src)
            if dest in board:
                board[src] = dict(board.pop(dest), row=src[0], col=src[1])
        else:
            continue
        board[dest] = dict(piece, row=dest[0], col=dest[1], dir=r.get('facing'))
        count += 1
    if count:
        session.sync_layout(view['frame']+1, hand=hand, temp=own['temp'], board=list(board.values()),
                            uidBase=own['uidBase'])
    return count


def measured_effect(op, receipt):
    """Older logs include measured results. A submitted click alone proves nothing."""
    if receipt.get('estimated') or receipt.get('pendingConfirmation'):
        return False
    before, after = receipt.get('before') or {}, receipt.get('after') or {}
    if op == 'reward':
        return receipt.get('rewardClaimed') is True
    if op == 'buy':
        return (receipt.get('sold') is True or receipt.get('rewardOpened') is True) and (
            receipt.get('fundsAfter') is not None)
    key = {'freeze': 'frozen', 'upgrade': 'level'}.get(op, 'funds')
    return before.get(key) is not None and after.get(key) is not None and before[key] != after[key]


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

    def summary(self):
        return dict(counts=self.counts, first=self.first, problems=self.problems,
                    median_ms={k: median(v) for k, v in self.times.items()})

    def replay(self, paths, file):
        session = None
        seq = 0
        attachments = {}
        previous = None

        def observe(line, snapshot, **options):
            before = session.view()
            report = session.observe(before['frame']+1, snapshot, **options)
            self.counts['observations']['unconfirmed'] += len(report.get('unconfirmed', []))
            if difference := report.get('divergence'):
                field = difference['field']
                self.counts['snapshot_conflicts'][field] += 1
                self.first.setdefault('snapshot', [str(file), line, difference['seq'], field])
                self.problems.append(dict(file=str(file), previous=previous, line=line, **difference))

        for line, raw in enumerate(file.read_text().splitlines(), 1):
            event = json.loads(raw)
            result = event['result'] if isinstance(event.get('result'), dict) else {}
            receipt = result.get('receipt', result)
            if session and event.get('decision') == 'calibration':
                hand = calibration(result)
                if hand:
                    observe(line, {'match': {'round': event['round']}}, hand=hand)
                    self.counts['observations']['calibrations'] += 1
                continue
            if session and event.get('action') == 'move':
                if receipt.get('deferred'):
                    self.counts['observations']['deferred'] += 1
                    continue
                command = event.get('command') or {}
                op = 'bench' if (command.get('to') or {}).get('area') == 'hand' else (
                    'deploy' if 'handSlot' in receipt else 'move')
                step = dict(op=op, uid=command.get('uid'), receipt=receipt)
                self.counts['observations']['moves'] += apply_layout(session, [step])
                continue
            if session and event.get('decision') == 'equip income doll' and receipt.get('sourceCleared'):
                slot, after = receipt['itemSlot'], receipt['slotAfter']
                if after['screenSlot'] == slot and after['status'] == 'empty':
                    # Separate the pre-use balance from the verified post-use slot.
                    observe(line, {'self': {'funds': receipt['before']['funds']}})
                    observe(line, {}, rack={slot: None})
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
                    actions = (result.get('layout') or {}).get('actions') or []
                    self.counts['observations']['moves'] += apply_layout(session, actions)
                rack = {p['uid']: p['id'] for p in own['temp'] if p}
                for equip in result.get('equipment') or []:
                    if equip.get('item') in rack and equip.get('target'):
                        uid = equip['item']
                        attachments[equip['target'], rack[uid]] = uid
                continue
            if receipt.get('submitted') is False:
                self.counts['observations']['not_submitted'] += 1
                continue
            action = decode(event['action'], receipt, own)
            if not action:
                continue
            if action['op'] == 'reward' and result.get('item') is not None:
                action['sourceItemUid'] = result['item']
            if session is None:
                engine = LiveEngine(*paths, mode=st['config']['modeId'])
                session = engine.session(st, version=VERSION, opening=st['match']['round'] == 1)
            else:
                observe(line, st)
            trade = action['op'] in ('buy', 'sell', 'reward')
            if trade:
                self.measure('transaction', engine.transaction, st, action, version=VERSION)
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
            view = session.view()
            current = view['state']['self']
            consistent = True
            for key in ('funds', 'level', 'frozen'):
                actual = after.get(key, receipt.get(key+'After'))
                predicted = (current if key == 'funds' else current['shop']).get(key)
                if actual is None or predicted is None:
                    continue
                self.counts['compared'][key] += 1
                if actual != predicted:
                    consistent = False
                    self.counts['receipt_conflicts'][key] += 1
                    self.first.setdefault('receipt', [file.name, line, seq, key, predicted, actual])

            if consistent and view['pending'] == [seq] and measured_effect(action['op'], receipt):
                observe(line, {}, confirm_through=seq)
                self.counts['observations']['measured_receipts'] += 1


def log_version(path):
    """Never attribute unversioned historical observations to the loaded game tables."""
    versions = set()
    with path.open(encoding='utf-8') as stream:
        for line in stream:
            event = json.loads(line)
            if event.get('state') and event.get('action'):
                versions.add(event.get('gameData'))
    if len(versions) > 1:
        return 'mixed'
    return next(iter(versions), None)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path, help='Harness assets/static or Core V3_1_2 bundle')
    parser.add_argument('logs', nargs='+', type=Path)
    args = parser.parse_args()
    paths = resource_paths(args.source)
    current, unversioned = Audit(), Audit()
    skipped = {}
    for path in args.logs:
        version = log_version(path)
        if version is None:
            unversioned.replay(paths, path)
        elif version == VERSION:
            current.replay(paths, path)
        else:
            skipped[str(path)] = version
    print(json.dumps(dict(gameData=VERSION, **current.summary(), unversioned=unversioned.summary(),
                          skipped=skipped), indent=2))
