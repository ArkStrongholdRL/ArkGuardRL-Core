"""Record or compare CPU-only, full Act3Env episodes with scripted legal choices.

    python tools/episode_parity.py record before.json.gz --data DATA
    python tools/episode_parity.py check before.json.gz --data DATA

Use a fresh Python process per build. Keep the data, host architecture and Python
version fixed. This compares engine versions, not the reference JS server.
"""
import argparse
from collections import Counter
import gzip
import hashlib
import json
import os
from pathlib import Path
import random
import sys
import time

from arkguardrl_core.act3 import Act3Env, load


def choose(state, rng, used):
    """Cycle targets within legal candidate kinds, prioritizing field and command."""
    kinds = [row[0] for row in state['candidates']]
    if state['phase'] != 'econ':
        return rng.randrange(len(kinds))
    order = ['field', 'equip']
    if used['command'] < 3:
        order.append('command')
    if used['link'] < 1:
        order.append('link')
    if state['r'] >= 3 and not used['level']:
        order.append('level')
    if state['r'] >= 3 and not used['refresh'] and rng.random() < .18:
        order.append('refresh')
    if state['r'] >= 4 and not used['sell'] and state['hand'] and rng.random() < .12:
        order.append('sell')
    order.extend(['buy', 'level'])
    if not used['freeze'] and rng.random() < .22:
        order.append('freeze')
    order.append('end')
    if sum(used.values()) >= 25:
        order = ['end']
    for kind in order:
        if kind in kinds:
            return rng.choice([i for i, k in enumerate(kinds) if k == kind])
    return rng.randrange(len(kinds))


def observe(obs):
    """Keep small arrays legible. Compare every larger tensor byte-for-byte."""
    result = {}
    for key, value in obs.items():
        data = (value.tolist() if value.size <= 16 else
                hashlib.blake2b(value.tobytes(), digest_size=16).hexdigest())
        result[key] = [value.dtype.str, list(value.shape), data]
    return result


def difference(a, b, path=''):
    if type(a) is type(b):
        if isinstance(a, dict):
            for k in sorted(a.keys() | b.keys()):
                if k not in a or k not in b:
                    return f'{path}.{k} missing in {"expected" if k not in a else "actual"}'
                diff = difference(a[k], b[k], f'{path}.{k}')
                if diff:
                    return diff
            return
        if isinstance(a, list):
            for i, (x, y) in enumerate(zip(a, b)):
                diff = difference(x, y, f'{path}[{i}]')
                if diff:
                    return diff
            a, b, path = len(a), len(b), path + '.length'
        if a == b:
            return
    return f'{path} expected {str(a)[:160]}, got {str(b)[:160]}'


def require(expected, actual, label):
    if expected != actual:
        raise ValueError(difference(expected, actual, label))


def play(env, case, expected):
    rng = random.Random(f"{case['band']}-{case['seed']}")
    args = {k: case[k] for k in ('band', 'seed', 'core', 'start')}
    obs, game = env.reset(**args, placement='builtin')
    steps, used, saved = [], Counter(), None
    rd = None
    while obs is not None:
        i = len(steps)
        if i >= 1000:
            raise ValueError('episode exceeds decision limit')
        state = env.describe()
        if rd != state['r']:
            rd = state['r']
            used.clear()
        if case['restore'] and saved is None and rd >= 2 and used and state['phase'] == 'econ':
            saved = i, env.save()
        index = choose(state, rng, used)
        action = state['candidates'][index]
        used[action[0]] += 1
        step = dict(round=rd, phase=state['phase'], inputs=observe(obs),
                    index=index, action=action, state=state)
        if expected is not None:
            prev = [s['action'] for s in steps[-4:]]
            label = f"R{rd} step {i} after {prev}"
            if i >= len(expected['steps']):
                raise ValueError(f'{label} unexpected decision')
            require(expected['steps'][i], step, label)
        steps.append(step)
        obs, game = env.step(index)
    if not game['rounds'] or not game['placements'] or not game['result']:
        raise ValueError('missing round details, placements or final result')
    strip_timing(game)
    run = dict(steps=steps, game=game)
    if expected is not None:
        require(len(expected['steps']), len(steps), 'decision count')
        require(expected['game'], game, 'game')
    if case['restore']:
        if saved is None:
            raise ValueError('missing mid-prep checkpoint')
        pos, checkpoint = saved
        replay(env, env.load(checkpoint), steps[pos:], game, 'load')
        start = env.reset(**args, placement='recorded', layouts=game['placements'])
        run['recorded_picks'] = replay(env, start, steps, game, 'recorded')
        if expected is not None:
            require(expected['recorded_picks'], run['recorded_picks'], 'recorded picks')
    return run


def strip_timing(game):
    for field in ('pickMs', 'probeMs'):
        game['result'].pop(field, None)
    for layout in game['placements']:
        layout.pop('ms', None)


def replay(env, initial, steps, game, label):
    obs, result = initial
    for i, step in enumerate(steps):
        if obs is None:
            raise ValueError(f'{label} ended before step {i}')
        require(step['inputs'], observe(obs), f'{label} inputs[{i}]')
        require(step['state'], env.describe(), f'{label} state[{i}]')
        obs, result = env.step(step['index'])
    if result is None:
        raise ValueError(f'{label} unexpected extra decision')
    strip_timing(result)
    # The extension counts only decisions emitted since load().
    # Only recorded placement reports proposal diagnostics. Keep them in the baseline.
    picks = result['result'].pop('picks', None) if label == 'recorded' else None
    require(dict(game, decisions=len(steps)), result, label)
    return picks


def cases(ext, bands, seeds):
    for seed in seeds:
        for i, band in enumerate(bands):
            yield dict(seed=seed, band=band, core=ext.BONDS[i % 10] if i % 3 else None,
                       start=None, restore=i == 0)
        for i, band in enumerate(('band_bonus', 'band_equipment', 'band_kjerag')):
            if band in bands:
                start = dict(mid=True, round=[3, 7, 14][i], level=3, lp=18, funds=12,
                             st={'steps': 3, 'buys': 1}, shop={'freeRefreshes': 1},
                             offer=['chess_char_1_08_a', 'chess_char_1_20_a'])
                yield dict(seed=seed, band=band, core=None, start=start, restore=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=['record', 'check'])
    parser.add_argument('file', type=Path, help='gzip JSON lines. Record creates a new file.')
    parser.add_argument('--data', type=Path, required=True)
    parser.add_argument('--seeds', type=int, nargs='+', help='record only, default 137')
    parser.add_argument('--bands', nargs='+', help='record only, default all ported bands')
    args = parser.parse_args()
    recording = args.mode == 'record'
    if not recording and (args.seeds or args.bands):
        parser.error('check uses the cases in the baseline')
    os.environ['CUDA_VISIBLE_DEVICES'] = ''
    os.environ.pop('ARK_PLACEMENT_TIMING', None)
    os.environ.pop('ARK_LEGACY_COMMAND_ENCODING', None)
    ext = load(args.data)
    os.environ.pop('ECON_GEN_RS', None)
    os.environ['ECON_CMD_CAND'] = '1'
    env = Act3Env(args.data)
    actions = Counter()
    counts = Counter()
    started = time.monotonic()
    with gzip.open(args.file, 'xt' if recording else 'rt', compresslevel=1) as stream:
        if recording:
            matrix = list(cases(ext, args.bands or ext.BANDS, args.seeds or [137]))
            stream.write(json.dumps(dict(version=1, cases=matrix)) + '\n')
        else:
            header = json.loads(next(stream))
            require(1, header['version'], 'baseline format')
            matrix = header['cases']
        for case in matrix:
            expected = None if recording else json.loads(next(stream))
            try:
                run = play(env, case, expected)
            except Exception as error:
                print(f"{case['band']} seed={case['seed']} start={case['start']}: {error}", file=sys.stderr)
                if recording:
                    raise
                counts['failed'] += 1
                continue
            if recording:
                stream.write(json.dumps(run, separators=(',', ':'), allow_nan=False) + '\n')
            counts['games'] += 1
            counts['rounds'] += len(run['game']['rounds'])
            counts['restore_and_replay'] += case['restore']
            counts['decisions'] += len(run['steps'])
            actions.update(step['action'][0] for step in run['steps'])
        if not recording and stream.read():
            raise ValueError('extra baseline rows')
    print(dict(counts), dict(actions), f'{time.monotonic() - started:.2f}s')
    return int(bool(counts['failed']))


if __name__ == '__main__':
    sys.exit(main())
