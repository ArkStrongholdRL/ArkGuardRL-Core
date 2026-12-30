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
            action = dict(op='upgrade' if name == 'level' else name)
            if name != 'freeze' and receipt.get('price') is not None:
                action['price'] = receipt['price']
            return action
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
            if row.get('id') and row.get('uid') is not None:
                cells[slot]['uid'] = row['uid']
    return cells


def apply_layout(session, actions):
    """Use completed move receipts, never a desired layout or deferred command."""
    view = session.view()
    own = view['state']['self']
    if not all(k in own for k in ('hand', 'board')):
        return 0
    hand = own['hand'].copy()
    previous = {(p['row'], p['col']): p for p in own['board']}
    board = previous.copy()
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
            hand[slot] = board.pop(dest).copy()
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
        session.observe(view['frame']+1, {},
                        hand={i: p for i, p in enumerate(hand) if p != own['hand'][i]},
                        board={k: board.get(k) for k in previous.keys() | board.keys() if board.get(k) != previous.get(k)})
    return count


def measured_effect(op, receipt):
    """Older logs include measured results. A submitted click alone proves nothing."""
    if receipt.get('estimated') or receipt.get('pendingConfirmation'):
        return False
    # Shop.Submitted synthesizes after.funds, level and frozen. A buy may
    # also carry a projected fundsAfter. Require a separate UI observation.
    if op == 'reward':
        return receipt.get('rewardClaimed') is True
    if op == 'buy':
        return receipt.get('sold') is True or receipt.get('rewardOpened') is True
    return False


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

    def replay(self, paths, file, *, rows=None):
        engine = session = None
        attachments = {}

        def observe(snapshot, **options):
            session.observe(session.view()['frame'] + 1, snapshot, **options)

        if rows is None:
            rows = (json.loads(raw) for raw in file.read_text(encoding='utf-8-sig').splitlines())
        for line, event in enumerate(rows, 1):
            result = event['result'] if isinstance(event.get('result'), dict) else {}
            receipt = result.get('receipt', result)
            if session and event.get('decision') == 'calibration':
                if hand := calibration(result):
                    observe({}, hand=hand)
                continue
            if session and event.get('decision') == 'equip income doll' and receipt.get('sourceCleared'):
                slot, after = receipt['itemSlot'], receipt['slotAfter']
                if after['screenSlot'] == slot and after['status'] == 'empty':
                    observe({}, rack={slot: None})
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
                    observe(st)
                    self.counts['observations']['before_layout'] += 1
                    actions = (result.get('layout') or {}).get('actions') or []
                    self.counts['observations']['moves'] += apply_layout(session, actions)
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
                # Only the beacon also consumes its carrier. Other equipment
                # receipts name a target that stays in the roster.
                if result.get('effect') == 'equip_tier_recr_gift' and result.get('target') is not None:
                    action['consumeUid'] = result['target']
            if session is None:
                engine = LiveEngine(*paths, mode=st['config']['modeId'])
                session = engine.session(st, version=VERSION, opening=st['match']['round'] == 1,
                                         stats=(event.get('ledger') or {}).get('stats'))
            else:
                observe(st)
            if receipt.get('submitted') is False or receipt.get('clicked') is False:
                continue
            self.counts['actions'][action['op']] += 1
            trade = action['op'] in ('buy', 'sell', 'reward')
            if trade:
                self.measure('transaction', engine.transaction, st, action, version=VERSION)
            seq = session.view()['seq'] + 1
            projection = self.measure('trades' if trade else 'shop', session.issue, seq, action)
            if not projection.get('applied'):
                self.counts['unapplied'][projection['reason']] += 1
                self.problems.append(dict(file=str(file), line=line, action=action, reason=projection['reason'],
                                          missing=projection.get('observe', [])))
                continue
            if not measured_effect(action['op'], receipt):
                continue
            after = receipt.get('after') or {}
            view = session.view()
            current = view['state']['self']
            for key in ('funds', 'level', 'frozen'):
                actual = after.get(key, receipt.get(key+'After'))
                predicted = (current if key == 'funds' else current['shop']).get(key)
                if actual is None or predicted is None:
                    continue
                self.counts['compared'][key] += 1
                if actual != predicted:
                    self.counts['receipt_conflicts'][key] += 1
                    self.first.setdefault('receipt', [file.name, line, seq, key, predicted, actual])
                    self.problems.append(dict(file=str(file), line=line, reason=f'conflict: {key}',
                                              predicted=predicted, actual=actual))

        if session:
            return session.view()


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
