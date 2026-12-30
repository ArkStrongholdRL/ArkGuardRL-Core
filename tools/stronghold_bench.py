"""Audit a Harness match, compare observed outcomes with repeated Rust battles and export one start."""
import argparse
from collections import defaultdict
from copy import deepcopy
import json
import math
from pathlib import Path
import re
import sys

from arkguardrl_core.live import LiveEngine, VERSION, resource_paths
if __package__:
    from .live_replay import Audit
else:
    from live_replay import Audit

TOLERANCE = dict(loss=1, leaks=0, leaked=0, died=0, cleared=0, progress=.05, killSeconds=3, layers=2)


def issue(row, rnd):
    name = row.get('decision')
    result = row.get('result') or {}
    if not isinstance(result, dict):
        result = {}
    receipts = [row.get('receipt'), result.get('receipt'), result]
    receipts.extend(x.get('receipt') for x in (result.get('layout') or {}).get('actions', []))
    if (name in ('stop', 'ready unverified', 'layout interrupted', 'interrupted action', 'prep cutoff')
            or row.get('error') or any(isinstance(x, dict) and (
                x.get('submitted') is False or x.get('clicked') is False or x.get('retryFailed')
                or x.get('retriesExhausted') or x.get('touchFailed')) for x in [row, *receipts])):
        return 'execution', name or 'failed input'
    if name == 'unresolved simulation':
        return 'ledger', name
    check = row.get('fieldCheck') or {}
    if (name in ('calibration', 'shop observation warning') or check.get('diffs') or check.get('unsure')
            or row.get('unknownCells') or row.get('unrecognizedTiles')):
        return 'vision', name or 'unknown cells'
    if name not in ('prep', 'starting battle'):
        return
    state, ledger = row.get('state') or {}, row.get('ledger') or {}
    if row.get('gameData') != VERSION or state.get('config', {}).get('modeId') != 'mode_single_20':
        return 'evidence', 'missing state or unsupported version/mode'
    if (state['match']['round'] != rnd or ledger.get('ledgerRound') != rnd or ledger.get('dirty') != []
            or ledger.get('needs') not in ({}, [])):
        return 'ledger', f"stale state or pending observations: {ledger.get('needs')}"
    own = state['self']
    slots = own['shop'].get('slots')
    if slots is None or any(not p or (p.get('sold') is not True and
                                      (not p.get('id') or p.get('price') is None)) for p in slots):
        return 'vision', 'unknown offer'
    for key in state.get('unread') or []:
        match = re.fullmatch(r'self\.shop\.slots\[(\d+)\]\.(?:id|price)', key)
        if match and int(match[1]) < len(slots) and slots[int(match[1])].get('sold') is True:
            continue
        if (match or key in ('self.shop.slots', 'self.lp', 'self.funds')
                or re.search(r'(?:board|hand|temp|slots)\[\d+\](?:\.id)?$', key)):
            return 'vision', key
    if (own.get('lp') is None or own['lp'] <= 0 or own.get('funds') is None or own['funds'] < 0
            or any(not p or not p.get('id') or p.get('uid') is None
                   for area in ('board', 'hand', 'temp') for p in own[area] if p is not None or area == 'board')):
        return 'vision', 'incomplete holdings, LP or funds'
    if name == 'starting battle' and any(p.get('dir') not in ('UP', 'RIGHT', 'DOWN', 'LEFT') for p in own['board']):
        return 'evidence', 'missing or invalid board direction'


def outcome(rnd, state, events, following, measured):
    actual = {}
    read = next((e for e in following if e.get('decision') == 'screen read' and not e.get('lpCarried')), {})
    lp = state['self']['lp']
    if read.get('lp') is not None and 0 <= read['lp'] <= lp:
        actual['loss'] = lp - read['lp']
    for event in events:
        result = event.get('result') or {}
        if event.get('decision') == 'match end' and result.get('passedRounds') == rnd - 1:
            actual['died' if rnd < 14 else 'cleared'] = rnd < 14
        if rnd >= 14 and event.get('decision') == 'boss timing' and result.get('phase') == 'end':
            if result.get('outcome') in ('cleared', 'failed'):
                actual['cleared'] = result['outcome'] == 'cleared'
                if actual['cleared'] and result.get('killRemaining') is not None and result.get('countdownSeconds') is not None:
                    actual['killSeconds'] = result['countdownSeconds']
    for k, v in measured.items():
        valid = type(v) is bool if k in ('died', 'leaked', 'cleared') else type(v) in (int, float) and math.isfinite(v)
        if k not in TOLERANCE or not valid or actual.get(k, v) != v:
            raise ValueError(f'invalid or conflicting measurement: {k}')
        actual[k] = v
    return actual


def compare(engine, rnd, events, following, measured, seed, battles):
    starts = [e for e in events if e.get('decision') == 'starting battle']
    if len(starts) != 1:
        raise ValueError('expected one starting battle')
    row = starts[0]
    state, stats = row['state'], row['ledger']['stats']
    m, own = state['match'], state['self']
    preview = next((e['result'] for e in events if e.get('decision') == 'enemy preview'), None)
    if not preview or any(preview.get(k) for k in ('approx', 'partial', 'ambiguousNames')):
        raise ValueError('missing or approximate enemy preview')
    boss = m.get('hiddenBossId' if rnd == 15 else 'bossId') if rnd >= 14 else None
    wave = engine.preview(rnd, preview['kinds'], boss, own.get('bounties') or [], m.get('factions') or [])
    if (wave.get('distinct') != 1 or not wave.get('templateId') or wave['templateId'] != preview.get('template')
            or not m.get('stageId') or not own.get('bandId')):
        raise ValueError('unverified stage, band or wave')
    own['nextEnemies'] = wave['preview']
    actual = outcome(rnd, state, events, following, measured)
    sim = engine.benchmark(state, seed=seed, battles=battles, stats=stats)
    spans = sim['ranges']
    flags = [k for k, v in actual.items() if k not in spans or not
             spans[k]['min'] - TOLERANCE[k] <= v <= spans[k]['max'] + TOLERANCE[k]]
    start = dict(round=rnd, mid=True, keep=True, screen=state, st=stats)
    return dict(wave=wave['templateId'], band=own['bandId'], truth=actual, simulation=sim, flags=flags,
                route='realfix' if flags else 'consistent' if actual else 'replay-only'), start


def inspect(rows, paths, engine, *, selected=None, seed=1, battles=8, truth=None):
    groups, faults, rounds = defaultdict(list), defaultdict(list), []
    for line, row in enumerate(rows, 1):
        rnd = row.get('round') or (rounds[-1] if rounds else None)
        rounds.append(rnd)
        if rnd is None:
            continue
        groups[rnd].append(row)
        try:
            problem = issue(row, rnd)
        except (KeyError, TypeError, AttributeError) as exc:
            problem = 'evidence', str(exc)
        if problem:
            faults[rnd].append(dict(line=line, route=problem[0], reason=problem[1]))
    audit = Audit()
    audit.replay(paths, Path('decisions.jsonl'), rows=deepcopy(rows))
    for error in audit.problems:
        line = error['line']
        faults[rounds[line-1]].append(dict(line=line, route='ledger', reason=error['reason']))
    for rnd, events in groups.items():
        if selected is not None and selected != rnd:
            continue
        if faults[rnd]:
            yield dict(round=rnd, route=faults[rnd][0]['route'], issues=faults[rnd]), None
            continue
        try:
            following = [] if faults.get(rnd+1) else groups.get(rnd+1, [])
            report, start = compare(engine, rnd, events, following, (truth or {}).get(str(rnd), {}), seed, battles)
            yield dict(report, round=rnd), start
        except (RuntimeError, ValueError, KeyError, TypeError, AttributeError, IndexError) as exc:
            yield dict(round=rnd, route='evidence', reason=str(exc)), None


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('data', type=Path)
    p.add_argument('log', type=Path)
    p.add_argument('--round', type=int)
    p.add_argument('--battles', type=int, default=8)
    p.add_argument('--seed', type=int, default=1)
    p.add_argument('--truth', type=Path, help='JSON keyed by round')
    p.add_argument('--export-start', type=Path)
    args = p.parse_args()
    if args.battles < 2 or (args.export_start and args.round is None):
        p.error('use at least two battles and select --round for export')
    if not 1 <= args.seed <= 2**32 - args.battles:
        p.error('battle seeds must stay within 1..4294967295')
    paths = resource_paths(args.data)
    rows = [json.loads(line) for line in args.log.read_text(encoding='utf-8-sig').splitlines()]
    reports = list(inspect(rows, paths, LiveEngine(*paths), selected=args.round, battles=args.battles,
                           seed=args.seed, truth=json.loads(args.truth.read_bytes()) if args.truth else None))
    print(json.dumps([r for r, _ in reports], ensure_ascii=False))
    if args.export_start:
        if reports and reports[0][1] is not None:
            args.export_start.write_text(json.dumps(reports[0][1], ensure_ascii=False), encoding='utf-8')
        else:
            print(f'Round {args.round}: no verified start, did not write {args.export_start}', file=sys.stderr)
    if not reports:
        return 2
    return int(any(r['route'] not in ('consistent', 'replay-only') for r, _ in reports))


if __name__ == '__main__':
    raise SystemExit(main())
