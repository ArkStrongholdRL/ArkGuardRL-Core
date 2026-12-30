"""Harness evidence → immutable, round-scoped StrongholdBench records."""
from collections import defaultdict
from copy import deepcopy
from hashlib import sha256
import json
import math
import re

from arkguardrl_core.live import VERSION

if __package__:
    from .live_replay import Audit
else:
    from live_replay import Audit

SCHEMA = 1
TOLERANCE = dict(loss=1, leaks=0, leaked=0, cleared=0, progress=.05, killSeconds=3, layers=2)
STOP = {'stop', 'prep cutoff', 'ready unverified', 'layout interrupted', 'interrupted action',
        'discard stale withdrawal', 'layout recovery', 'layout step recovery', 'sale skipped',
        'ready with unresolved equipment', 'card not taken'}
VISION = {'field pending', 'calibration', 'shop observation warning', 'discard holdings scan'}
ERRORS = (ValueError, RuntimeError, KeyError, TypeError, IndexError, AttributeError, OverflowError)


def digest(value):
    return sha256(json.dumps(value, sort_keys=True, allow_nan=False).encode()).hexdigest()[:24]


def read_rows(path):
    with path.open(encoding='utf-8-sig') as stream:
        for n, line in enumerate(stream, 1):
            try:
                obj = json.loads(line)
                if not isinstance(obj, dict):
                    raise ValueError('expected object')
                yield obj
            except ValueError as e:
                raise ValueError(f'line {n}: {e}') from e


def write_rows(path, rows):
    with path.open('w', encoding='utf-8') as f:
        for row in rows:
            print(json.dumps(row, ensure_ascii=False, allow_nan=False), file=f)


def tags(state):
    own, match = state['self'], state['match']
    board = own['board']
    ids = {p['id'].rsplit('_', 1)[0] for p in board}
    names = {p['bondId'] for p in own.get('bonds') or [] if p.get('active') or p.get('layers')}
    result = names & {'siracusaShip', 'swiftShip'}
    for tag, group in [('suzuran-vulpis-lappland', ('5_12', '3_13', '1_18')),
                       ('saria-w', ('5_17', '4_17')), ('vigil', ('3_22',))]:
        if all('chess_char_' + key in ids for key in group):
            result.add(tag)
    if sum(p['kind'] == 'token' for p in board) >= 2:
        result.add('multi-summon')
    if match['round'] >= 14:
        result.add('boss')
    return sorted(result)


def failed_input(data):
    if isinstance(data, list):
        return any(map(failed_input, data))
    if not isinstance(data, dict):
        return False
    return (any(data.get(k) is False for k in ('clicked', 'submitted', 'success', 'ok'))
            or any(data.get(k) for k in ('retryFailed', 'retriesExhausted', 'retryExhausted', 'touchFailed'))
            or data.get('status') in ('failed', 'timeout', 'retry_failed')
            or any(map(failed_input, data.values())))


def number(x):
    return type(x) in (float, int) and math.isfinite(x)


def inspect(event, rnd):
    """One bad event vetoes every decision in the round, including earlier ones."""
    name = event.get('decision')
    result = event.get('result')
    if (name in STOP or event.get('error') or failed_input(result) or failed_input(event.get('receipt'))
            or event.get('retryFailed') or event.get('retriesExhausted')):
        return 'execution', name or 'failed input'
    if name == 'unresolved simulation':
        return 'ledger', name
    field = event.get('fieldCheck') or {}
    if (name in VISION or field.get('diffs') or field.get('unsure')
            or event.get('unknownCells') or event.get('unrecognizedTiles')):
        return 'vision', name or 'field mismatch'
    if name == 'screen read':
        funds = event.get('funds')
        expected = event.get('projectedFunds')
        if expected is not None and funds is not None and funds != expected:
            return 'ledger', f'funds expected {expected}, read {funds}'
    if name in ('prep', 'starting battle') and not event.get('state'):
        return 'incomplete', 'no decision snapshot'
    if not event.get('state'):
        return
    if event.get('gameData') != VERSION:
        return 'version', 'missing or mismatched gameData'
    state = event['state']
    if state['match']['round'] != rnd or state['config']['modeId'] != 'mode_single_20':
        return 'ledger', 'unsupported mode or inconsistent round'
    seat = state['self']
    for area in ('board', 'hand', 'temp'):
        for p in seat[area]:
            if p is None and area != 'board':
                continue
            if not p or not p.get('id') or p.get('uid') is None or p.get('kind') not in ('token', 'chess', 'item'):
                return 'vision', 'unidentified ' + area
    if name not in ('starting battle', 'prep'):
        return
    ledger = event.get('ledger') or {}
    needs = ledger.get('needs')
    if ledger.get('ledgerRound') != rnd or not isinstance(needs, (dict, list)) or ledger.get('dirty') != []:
        return 'ledger', 'missing or stale ledger'
    if needs:
        return 'ledger', 'needs ' + ', '.join(sorted(needs))
    shop = seat['shop']
    if not number(seat.get('funds')) or seat['funds'] < 0 or not number(seat.get('lp')) or seat['lp'] <= 0:
        return 'vision', 'invalid LP or funds'
    if any(k in (state.get('unread') or []) for k in ('self.shop.slots', 'self.funds', 'self.lp')):
        return 'vision', 'unread shop, funds or LP'
    if any(re.search(r'(?:board|hand|temp|slots)\[\d+\](?:\.id)?$', k)
           for k in state.get('unread') or [] if isinstance(k, str)):
        return 'vision', 'unidentified cell'
    if any(p is not None and not p.get('sold') and (not p.get('id') or not number(p.get('price')))
           for p in shop.get('slots') or []):
        return 'vision', 'unread offer'
    pieces = [p for area in ('board', 'hand', 'temp') for p in seat[area] if p]
    ids = {p['uid'] for p in pieces}
    board = seat['board']
    if len(ids) != len(pieces) or len({(p['row'], p['col']) for p in board}) != len(board):
        return 'ledger', 'duplicate uid or tile'
    owners = {p['uid'] for p in board if p['kind'] == 'chess'}
    if any(p['kind'] == 'token' and p.get('ownerUid') not in owners for p in board):
        return 'ledger', 'orphan summon'
    if any(p.get('dir') not in ('UP', 'RIGHT', 'DOWN', 'LEFT') for p in board):
        return 'vision', 'unread direction'


def validate_truth(values):
    for k, v in values.items():
        if k not in TOLERANCE:
            raise ValueError(f'unknown metric {k}')
        if k in ('cleared', 'leaked'):
            ok = type(v) is bool
        else:
            ok = number(v) and (k == 'layers' or v >= 0) and (k != 'progress' or v <= 1)
        if not ok:
            raise ValueError(f'invalid measurement {k}')
    if 'killSeconds' in values and values.get('cleared') is not True:
        raise ValueError('kill time without confirmed kill')
    return values


def outcome(rnd, battle, events, following, measured):
    own = battle['state']['self']
    truth = {}
    # Only an independent, consecutive preparation read can supply an LP endpoint.
    read = next((e for _, e in following if e.get('decision') == 'screen read'), {})
    if number(read.get('lp')) and 0 <= read['lp'] <= own['lp']:
        truth['loss'] = own['lp'] - read['lp']
    timing = next((e['result'] for _, e in reversed(events) if e.get('decision') == 'boss timing'
                   and e['result'].get('phase') == 'end'), {})
    if rnd >= 14 and timing.get('outcome') in ('cleared', 'failed'):
        truth['cleared'] = timing['outcome'] == 'cleared'
        if truth['cleared'] and timing.get('killRemaining') is not None and number(timing.get('countdownSeconds')):
            truth['killSeconds'] = timing['countdownSeconds']
    for k, v in measured.items():
        if k in truth and v != truth[k]:
            raise ValueError(f'conflicting truth for {k}')
        truth[k] = v
    return validate_truth(truth)


def extract(path, paths, engine, truth=None):
    """One input per match. A corrupt stream cannot silently lose an unassigned fault."""
    rows = list(read_rows(path))
    if not rows or not number(rows[0].get('t')):
        raise ValueError('missing match start timestamp')
    game = digest([rows[0]['t'], rows[0].get('mode')])
    split = 'eval' if int(game, 16) % 5 == 0 else 'train'
    groups, faults = defaultdict(list), defaultdict(list)
    passed = None
    previous = None
    if sum(row.get('decision') == 'match start' for row in rows) > 1:
        raise ValueError('multiple matches in one log')
    for line, row in enumerate(rows, 1):
        r = row.get('round') or previous
        if row.get('decision') == 'match end':
            passed = (row.get('result') or {}).get('passedRounds')
        if r is None and not row.get('state'):
            continue
        if type(r) is not int or not 1 <= r <= 15 or (previous and r < previous):
            raise ValueError(f'line {line}: invalid round or concatenated games')
        groups[r].append((line, row))
        previous = r
        if issue := inspect(row, r):
            faults[r].append(dict(line=line, route=issue[0], reason=issue[1]))
    audit = Audit()
    audit.replay(paths, path, rows=deepcopy(rows))
    for issue in audit.problems:
        line = issue['line']
        faults[rows[line-1]['round']].append(dict(line=line, route='ledger', reason=issue['reason']))

    cases, rejects, decisions = [], [], []
    for r, events in groups.items():
        common = dict(schema=SCHEMA, game=game, gameData=VERSION, split=split, round=r)
        battles = [e for _, e in events if e.get('decision') == 'starting battle']
        if len(battles) != 1:
            faults[r].append(dict(route='incomplete', reason='expected one starting battle'))
        if faults[r]:
            rejects.append(dict(common, issues=faults[r]))
            continue
        battle = battles[0]
        state = battle['state']
        m, own = state['match'], state['self']
        try:
            preview = next((e['result'] for _, e in events if e.get('decision') == 'enemy preview'), None)
            if not preview or preview.get('approx') or preview.get('partial') or preview.get('ambiguousNames'):
                raise ValueError('missing or approximate enemy preview')
            boss = m.get('hiddenBossId' if r == 15 else 'bossId') if r >= 14 else None
            wave = engine.preview(r, preview['kinds'], boss, own.get('bounties') or [], m.get('factions') or [])
            if (wave.get('distinct') != 1 or wave.get('approx') or not wave.get('templateId')
                    or wave['templateId'] != preview.get('template') or not m.get('stageId') or not own.get('bandId')):
                raise ValueError('unverified stage, band or wave')
            own['nextEnemies'] = wave['preview']
            measurement = (truth or {}).get(str(r), {})
            following = groups.get(r+1, [])
            if any(i['route'] in ('vision', 'ledger', 'execution') for i in faults.get(r+1, [])):
                following = []
            actual = outcome(r, battle, events, following, measurement)
            stats = battle['ledger']['stats']
            baseline = engine.benchmark(state, stats=stats)['metrics']
        except ERRORS as e:
            rejects.append(dict(common, issues=[dict(route='evidence', reason=str(e))]))
            continue
        failed = (passed == r-1 or actual.get('cleared') is False or actual.get('loss', 0) > 0
                  or actual.get('leaked') is True or actual.get('leaks', 0) > 0)
        focus = tags(state)
        if failed:
            focus.append('failure')
        base = dict(common, tags=focus, failed=failed, wave=wave['templateId'], boss=boss)
        cases.append(dict(base, id=f'{game}-{r}-A', kind='A', state=state, stats=stats, baseline=baseline))
        if actual:
            cases.append(dict(base, id=f'{game}-{r}-B', kind='B', state=state, stats=stats, truth=actual))
        for line, row in events:
            if row.get('decision') != 'prep' or not re.fullmatch(r'buy\d+|sell\d+|level|refresh|freeze|end',
                                                                  str(row.get('action'))):
                continue
            if row.get('decisionSource') == 'deployment reserve':
                continue
            decisions.append(dict(base, id=f'{game}-{r}-C-{line}', kind='C', state=row['state'],
                                  stats=row['ledger']['stats'], command=row.get('command'), action=row['action'],
                                  passed=passed))
            break  # one decision per round, so a long shop does not dominate
    failures = {c['round'] for c in cases if c['failed']}
    for c in decisions:
        near = any(0 <= f - c['round'] <= 2 for f in failures)
        if near or (type(passed) is int and passed >= 14):
            cases.append(dict(c, failed=near and (passed is None or passed < 14 or c['round'] > passed)))
    if not cases and not rejects:
        raise ValueError('no match rounds')
    return cases, rejects
