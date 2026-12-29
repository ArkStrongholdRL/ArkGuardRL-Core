"""Offline audit of Harness decisions.jsonl and *-trajectory.jsonl. No device calls or local draws."""
import argparse
from collections import Counter, defaultdict, deque
from dataclasses import dataclass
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
    # Shop.Submitted synthesizes after.funds, level and frozen. A buy may
    # also carry a projected fundsAfter. Require a separate UI observation.
    if op == 'reward':
        return receipt.get('rewardClaimed') is True
    if op == 'buy':
        return receipt.get('sold') is True or receipt.get('rewardOpened') is True
    return False


@dataclass
class SubmittedInput:
    line: int
    action: dict
    own: dict
    rnd: int

    def gained_slot(self, rnd, cells):
        """A change of location alone is not evidence of an acquisition."""
        card = self.action.get('id')
        if self.rnd != rnd or self.action['op'] not in ('reward', 'buy') or not card:
            return None
        held = [p for area in ('hand', 'board', 'temp') for p in self.own[area] if p]
        known = {p.get('uid') for p in held}
        seen = {i: p for i, p in cells.items() if p and p.get('id') == card}
        increased = len(seen) > sum(p.get('id') == card for p in held)
        matches = []
        for i, piece in seen.items():
            if piece.get('uid') is not None:
                if piece['uid'] not in known:
                    matches.append(i)
            elif increased and (self.own['hand'][i] or {}).get('id') != card:
                matches.append(i)
        return matches[0] if len(matches) == 1 else None


def complete_snapshot(st):
    """A new replay segment requires a readable paid shop and a full roster."""
    own = st['self']
    shop = own['shop']
    unread = (key.replace('/', '.').lstrip('.') for key in st.get('unread') or [])
    required = ('self.hand', 'self.temp', 'self.board', 'self.funds', 'self.shop.slots', 'self.shop.level')
    return (not any(key.startswith(required) for key in unread)
            and not shop.get('rewardOffer') and not shop.get('rewardPending')
            and bool(shop.get('slots')) and isinstance(own.get('funds'), int)
            and len(own['hand']) == 10 and len(own['temp']) >= 5
            and all(p is None or (p.get('uid') and p.get('id'))
                    for area in ('hand', 'board', 'temp') for p in own[area]))


def observed_control(view, previous, receipt):
    """Use the next independent target recognition, never the requested outcome."""
    op = previous.action['op']
    if op not in ('refresh', 'freeze', 'upgrade') or receipt.get('estimated'):
        return False
    before = receipt.get('before') or {}
    own = view['state']['self']
    if op == 'freeze':
        return isinstance(before.get('frozen'), bool) and before['frozen'] == own['shop'].get('frozen')
    if op == 'upgrade':
        return before.get('level') is not None and before['level'] == own['shop'].get('level')
    funds = receipt.get('fundsBefore', before.get('funds'))
    initial = previous.own.get('funds')
    return funds is not None and funds == own.get('funds') and initial is not None and funds < initial


class Audit:
    def __init__(self):
        self.counts = defaultdict(Counter)
        self.times = defaultdict(list)
        self.first = {}
        self.problems = []
        self.settlements = []
        self.gaps = []

    def measure(self, group, call, *args, **kwargs):
        start = perf_counter_ns()
        result = call(*args, **kwargs)
        self.times[group].append((perf_counter_ns()-start)/1e6)
        self.counts[group][result['status']] += 1
        return result

    def summary(self):
        return dict(counts=self.counts, first=self.first, problems=self.problems, gaps=self.gaps,
                    settlements=self.settlements,
                    median_ms={k: median(v) for k, v in self.times.items()})

    def replay(self, paths, file):
        engine = session = None
        seq = 0
        attachments = {}
        previous = None
        waiting = deque()
        gap = False
        projected = {}
        observations = self.counts['observations']

        def record_gap(sent):
            observations['unsettled'] += 1
            self.gaps.append(dict(file=str(file), line=sent.line, action=sent.action))

        def observe(line, snapshot, **options):
            before = session.view()
            report = session.observe(before['frame']+1, snapshot, **options)
            self.counts['observations']['unconfirmed'] += len(report.get('unconfirmed', []))
            if difference := report.get('divergence'):
                field = difference['field']
                self.counts['snapshot_conflicts'][field] += 1
                self.first.setdefault('snapshot', [str(file), line, difference['seq'], field])
                self.problems.append(dict(file=str(file), previous=previous, line=line, **difference))

            return report

        def calibrate(line, rnd, cells):
            nonlocal seq
            view = session.view()
            # Confirm only a contiguous, independently observed prefix. A
            # later reward is not evidence for earlier unrelated clicks.
            if '/self/hand' in view['needs']:
                observe(line, {'match': {'round': rnd}}, hand=cells)
                return
            used = set()
            through = None
            for n in view['pending']:
                slot = projected[n].gained_slot(rnd, cells)
                if slot is None or slot in used:
                    break
                used.add(slot)
                through = n
            if through is not None:
                observe(line, {}, confirm_through=through)
                observations['confirmed_by_hand'] += view['pending'].index(through)+1
            snapshot = {'match': {'round': rnd}}
            recorded = False
            while waiting and not session.view()['pending']:
                sent = waiting[0]
                slot = sent.gained_slot(rnd, cells)
                if slot is None or slot in used:
                    break
                report = observe(line, snapshot, hand=cells, settled_seq=seq+1)
                if report['status'] != 'observed':
                    break
                recorded = True
                waiting.popleft()
                used.add(slot)
                seq += 1
                observations['settled_by_hand'] += 1
                hand = session.view()['state']['self']['hand']
                self.settlements.append(dict(file=str(file), sent=sent.line, line=line, seq=seq, slot=slot,
                                             hand={i: hand[i] for i in cells}))
            if not recorded:
                observe(line, snapshot, hand=cells)

        for line, raw in enumerate(file.read_text().splitlines(), 1):
            event = json.loads(raw)
            result = event['result'] if isinstance(event.get('result'), dict) else {}
            receipt = result.get('receipt', result)
            if session and event.get('decision') == 'calibration':
                hand = calibration(result)
                if hand:
                    calibrate(line, event['round'], hand)
                    self.counts['observations']['calibrations'] += 1
                continue
            if session and not gap and event.get('action') == 'move':
                if receipt.get('deferred'):
                    self.counts['observations']['deferred'] += 1
                    continue
                command = event.get('command') or {}
                op = 'bench' if (command.get('to') or {}).get('area') == 'hand' else (
                    'deploy' if 'handSlot' in receipt else 'move')
                step = dict(op=op, uid=command.get('uid'), receipt=receipt)
                self.counts['observations']['moves'] += apply_layout(session, [step])
                continue
            if session and not gap and event.get('decision') == 'equip income doll' and receipt.get('sourceCleared'):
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
                if session and not gap:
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
            action = decode(event['action'], receipt, own)
            if not action:
                continue
            if action['op'] == 'reward' and result.get('item') is not None:
                action['sourceItemUid'] = result['item']
            rnd = st['match']['round']
            skipped = receipt.get('submitted') is False or receipt.get('clicked') is False
            if skipped:
                observations['not_submitted'] += 1
                if session is None:
                    continue
            trade = action['op'] in ('buy', 'sell', 'reward')
            if not skipped:
                self.counts['actions'][action['op']] += 1
                if engine is None:
                    engine = LiveEngine(*paths, mode=st['config']['modeId'])
                if trade:
                    self.measure('transaction', engine.transaction, st, action, version=VERSION)
            # Only acquisitions can be closed by a hand scan. A different
            # unresolved input breaks continuity. Resume from a complete
            # snapshot without inferring any of the missing counters.
            if waiting and (waiting[0].rnd != rnd or complete_snapshot(st)):
                gap = True
            if gap:
                if not complete_snapshot(st):
                    if not skipped:
                        # Historical logs can contain only cached holdings.
                        # Audit the individual input without carrying its
                        # effects into a later decision or claiming a receipt.
                        isolated = engine.session(st, version=VERSION)
                        self.measure('isolated_after_gap', isolated.issue, 1, action)
                    continue
                view = session.view()
                observations['unconfirmed'] += len(view['pending'])
                for sent in waiting:
                    record_gap(sent)
                waiting.clear()
                own['uidBase'] = max(own.get('uidBase') or 0, view['highWater'])
                session = engine.session(st, version=VERSION)
                projected.clear()
                previous, seq, gap = None, 0, False
                observations['resumed_from_snapshot'] += 1
            elif session is None:
                session = engine.session(st, version=VERSION, opening=st['match']['round'] == 1)
            else:
                view = session.view()
                pending = view['pending']
                confirmed = (len(pending) == 1 and projected[pending[0]].rnd == rnd and not waiting
                             and observed_control(view, projected[pending[0]], receipt))
                report = observe(line, st)
                if confirmed and not report.get('divergence'):
                    observe(line, {}, confirm_through=pending[0])
                    observations['confirmed_by_next_read'] += 1
            if skipped:
                continue
            sent = SubmittedInput(line, action, own, rnd)
            submitted = receipt.get('submitted') or receipt.get('clicked') or measured_effect(action['op'], receipt)
            projection = None
            if waiting:
                isolated = engine.session(st, version=VERSION)
                self.measure('isolated_while_waiting', isolated.issue, 1, action)
            else:
                projection = self.measure('trades' if trade else 'shop', session.issue, seq+1, action)
            if not projection or not projection.get('applied'):
                if submitted:
                    if action['op'] in ('buy', 'reward') and action.get('id'):
                        waiting.append(sent)
                    else:
                        gap = True
                        record_gap(sent)
                if projection:
                    self.counts['unapplied'][projection['reason']] += 1
                    self.problems.append(dict(file=str(file), line=line, action=action, reason=projection['reason'],
                                              missing=projection.get('observe', [])))
                continue
            seq += 1
            previous = line
            projected[seq] = sent
            if not measured_effect(action['op'], receipt):
                observations['without_measured_receipt'] += 1
                continue
            after = receipt.get('after') or {}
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

            if consistent and view['pending'] == [seq]:
                observe(line, {}, confirm_through=seq)
                self.counts['observations']['measured_receipts'] += 1

        for sent in waiting:
            record_gap(sent)
        if session:
            observations['pending_at_end'] += len(session.view()['pending'])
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
