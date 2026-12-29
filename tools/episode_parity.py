"""Record or compare CPU-only, full Act3Env episodes with scripted legal choices.

    python tools/episode_parity.py record before.json.gz --data DATA [--leaders] [--placement default]
    python tools/episode_parity.py check before.json.gz --data DATA

--leaders adds two fixed seed-137 matches from Final Assault through Hidden Core,
keeping or rearranging the imported board, plus a direct Hidden Core start.
Check reuses the recorded cases and
candidate indices, including for baselines recorded without --leaders.

The default test policy is builtin. --placement default uses Core's normal
reset path with its native model and records the weight digest too. An explicit
--model NAME.genrs selects a bundle under DATA/models. Check follows the header.

Version 2 checks the SHA-256 of each input file before replay. Use
--allow-data-change on check to compare across known data changes.

Use a fresh Python process per build. Keep the data, host architecture and Python
version fixed. This compares engine versions, not the reference JS server.
"""
import argparse
from collections import Counter
import gzip
import hashlib
import inspect
import io
import json
import os
from pathlib import Path
import random
import sys
import time

from arkguardrl_core.act3 import Act3Env, load


def data_digests(root):
    """Follow the paths configured by act3.load, retaining bundle-relative names for symlinks."""
    root = root.resolve()
    game = Path(os.environ['SH_DATA_DIR'])
    paths = [p for p in game.iterdir() if p.is_file() and p.suffix.lower() == '.json'
             and p.name.lower() != 'local-fx.json']
    paths.extend(Path(os.environ[k]) for k in (
        'SH_SIMDATA', 'SH_LOADOUT', 'SH_TABLES', 'SH_DIY', 'ECON_DIY_POOL', 'SH_ENEMY_BUFFS'))
    if os.environ.get('ECON_GEN_RS'):
        paths.append(Path(os.environ['ECON_GEN_RS']))
    # version::econ_path and econ/{tabs,score,gains}.rs. SH_LOADOUT overrides
    # the versioned loadout. The builtin placement path reads no model files.
    version = os.environ['ECON_VERSION']
    econ = Path(os.environ['SH_ECON_DIR'])
    if version != 'act3autochess@V3_1':
        econ = econ / 'versions' / version.split('@')[1].lower()
    paths.extend(econ / name for name in (
        'cycle_dps2.json', 'full/vocab.json', 'zones.json',
        'rates.json', 'rates_user.json', 'rates_skillref.json'))
    return {path.relative_to(root).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in sorted(paths)}


def check_data(header, actual, allow_change):
    if header.get('version') == 1:
        print('warning: v1 baseline has no data digests, replaying without data verification',
              file=sys.stderr)
        return
    require(2, header.get('version'), 'baseline format')
    if 'game_version' in header and not allow_change:
        require(header['game_version'], os.environ['ECON_VERSION'], 'game data version')
    expected = header.get('data_sha256')
    if not isinstance(expected, dict) or not expected:
        raise ValueError('v2 baseline requires data_sha256 digests')
    changed = [path for path in sorted(expected.keys() | actual.keys())
               if expected.get(path) != actual.get(path)]
    if changed:
        message = 'simulation data differs from baseline:\n  ' + '\n  '.join(changed)
        if not allow_change:
            raise ValueError(message + '\nUse --allow-data-change to replay anyway.')
        print('warning: ' + message + '\nReplaying with --allow-data-change.', file=sys.stderr)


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


def configure_placement(ext, root, policy, model):
    if policy == 'builtin' and model is None:
        os.environ.pop('ECON_GEN_RS', None)
        os.environ['ECON_CMD_CAND'] = '1'
        return
    if policy != 'default':
        raise ValueError('expected builtin or default placement; --model requires default')
    if not getattr(ext, 'HAS_NATIVE_PLACEMENT', True):
        raise ValueError('default placement requires native-placement')
    if model is not None:
        if (not isinstance(model, str) or Path(model).name != model
                or not model.endswith('.genrs') or '\\' in model or ':' in model):
            raise ValueError('model must be a .genrs filename under DATA/models')
        os.environ['ECON_GEN_RS'] = str(root.resolve() / 'models' / model)
    if not os.environ.get('ECON_GEN_RS'):
        raise ValueError('default placement has no native model configured')
    if not Path(os.environ['ECON_GEN_RS']).is_file():
        raise ValueError(f"missing placement model {os.environ['ECON_GEN_RS']}")


def play(env, case, expected, *, placements, baseline_placements, policy):
    rng = random.Random(f"{case['band']}-{case['seed']}")
    args = {k: case[k] for k in ('band', 'seed', 'core', 'start')}
    # Before the placement API, clearing ECON_GEN_RS before pool creation
    # selected the same initial layout. Don't catch reset errors as API probes.
    options = {'placement': 'builtin'} if placements and policy == 'builtin' else {}
    obs, game = env.reset(**args, **options)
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
        if expected is not None:
            prev = [s['action'] for s in steps[-4:]]
            label = f"R{rd} step {i} after {prev}"
            if i >= len(expected['steps']):
                raise ValueError(f'{label} unexpected decision')
            index = expected['steps'][i]['index']
            if type(index) is not int or not 0 <= index < len(state['candidates']):
                raise ValueError(f'{label} recorded index {index} unavailable')
        elif case.get('leader'):
            index = next((j for j, a in enumerate(state['candidates']) if a[0] == 'end'), 0)
        else:
            index = choose(state, rng, used)
        action = state['candidates'][index]
        used[action[0]] += 1
        step = dict(round=rd, phase=state['phase'], inputs=observe(obs),
                    index=index, action=action, state=state)
        if expected is not None:
            require(expected['steps'][i], step, label)
        steps.append(step)
        obs, game = env.step(index)
    if not game['rounds'] or not game['result']:
        raise ValueError('missing round details or final result')
    if placements and not game.get('placements'):
        raise ValueError('missing placements')
    if case.get('leader'):
        require(list(range(case['start']['round'], 16)), [r['r'] for r in game['rounds']], 'leader rounds')
        require(15, game['result']['round'], 'final round')
        require(True, game['result']['hid'], 'reached Hidden Core')
    strip_timing(game)
    run = dict(steps=steps, game=game)
    if expected is not None:
        require(len(expected['steps']), len(steps), 'decision count')
        common = game.copy()
        if not baseline_placements:
            common.pop('placements', None)
        # An older recorder could lack the derived fallback count.
        if 'placement_fallbacks' not in expected['game']:
            common.pop('placement_fallbacks', None)
        require(expected['game'], common, 'game')
    if case['restore']:
        if saved is None:
            raise ValueError('missing mid-prep checkpoint')
        pos, checkpoint = saved
        replay(env, env.load(checkpoint), steps[pos:], game, 'load')
        if placements:
            start = env.reset(**args, placement='recorded', layouts=game['placements'])
            run['recorded_picks'] = replay(env, start, steps, game, 'recorded')
            if expected is not None and baseline_placements:
                require(expected['recorded_picks'], run['recorded_picks'], 'recorded picks')
    return run


def strip_timing(game):
    for field in ('pickMs', 'probeMs'):
        game['result'].pop(field, None)
    for layout in game.get('placements') or ():
        layout.pop('ms', None)
    if 'placement_fallbacks' in game:
        count = None if game.get('placements') is None else sum(
            row['fallback'] is not None for row in game['placements'])
        require(count, game['placement_fallbacks'], 'placement fallback count')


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
    expected = dict(game, decisions=len(steps))
    picks = None
    if label == 'recorded':
        # Replay applies accepted plans directly. Native proposal diagnostics
        # and rejections only belong to the original run, checked separately.
        picks = result['result'].pop('picks', None)
        expected['result'] = game['result'].copy()
        expected['result'].pop('picks', None)
        expected['placements'] = [dict(row, fallback=None) for row in game['placements']]
        if 'placement_fallbacks' in game:
            expected['placement_fallbacks'] = 0
    require(expected, result, label)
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


def leader_cases():
    ids = ('5_02', '5_25', '6_16', '4_03', '4_04', '3_25', '3_03', '2_20')
    start = dict(disabled=[], mid=True, round=14, level=4, deploy=8, funds=0, lp=28,
                 pieces=[dict(id=f'chess_char_{i}_a', at='field', golden=True) for i in ids],
                 layers={'ursusShip': 700, 'arcaneShip': 150, 'swiftShip': 122})
    for keep in (True, False):
        yield dict(seed=137, band='band_bonus', core='ursusShip',
                   start=dict(start, keep=keep), restore=False, leader=True)
    yield dict(seed=137, band='band_bonus', core='ursusShip',
               start=dict(start, round=15, hidden='boss_8'), restore=False, leader=True)


def read_row(stream, label):
    line = stream.readline()
    if not line:
        raise ValueError(f'truncated baseline, missing {label}')
    try:
        row = json.loads(line)
    except json.JSONDecodeError as error:
        raise ValueError(f'invalid baseline {label}, {error}') from error
    if not isinstance(row, dict):
        raise ValueError(f'expected an object in baseline {label}')
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=['record', 'check'])
    parser.add_argument('file', type=Path, help='gzip JSON lines. Record creates a new file.')
    parser.add_argument('--data', type=Path, required=True)
    parser.add_argument('--allow-data-change', action='store_true',
                        help='check only, warn and replay even when input digests differ')
    parser.add_argument('--seeds', type=int, nargs='+', help='record only, default 137')
    parser.add_argument('--bands', nargs='+', help='record only, default all ported bands')
    parser.add_argument('--placement', choices=('builtin', 'default'),
                        help='record only, use builtin (no model) or default (native model)')
    parser.add_argument('--model', help='record only, override the default model with NAME.genrs under DATA/models')
    parser.add_argument('--leaders', action='store_true',
                        help='record only, append R14–15 matches and a direct R15 start with layout details')
    args = parser.parse_args()
    recording = args.mode == 'record'
    if recording and args.allow_data_change:
        parser.error('--allow-data-change is only valid for check')
    if not recording and (args.seeds or args.bands or args.leaders or args.placement or args.model is not None):
        parser.error('check uses the cases in the baseline')
    os.environ['CUDA_VISIBLE_DEVICES'] = ''
    os.environ.pop('ARK_PLACEMENT_TIMING', None)
    os.environ.pop('ARK_LEGACY_COMMAND_ENCODING', None)
    ext = load(args.data)
    leader_env = None
    actions = Counter()
    counts = Counter()
    started = time.monotonic()
    # Check the requested model before creating a new output file.
    if recording:
        header = dict(version=2, game_version=os.environ['ECON_VERSION'],
                      placement=args.placement or 'builtin', model=args.model)
        configure_placement(ext, args.data, header['placement'], args.model)
    # Omit the output filename and timestamp from the gzip header as well.
    with (args.file.open('xb' if recording else 'rb') as raw,
          gzip.GzipFile(filename='', mode='wb' if recording else 'rb', fileobj=raw,
                        compresslevel=1, mtime=0) as gz,
          io.TextIOWrapper(gz, encoding='utf-8', newline='\n') as stream):
        if not recording:
            header = read_row(stream, 'header')
            configure_placement(ext, args.data, header.get('placement', 'builtin'), header.get('model'))
        policy = header.get('placement', 'builtin')
        # Different releases of the loader may select different rules even
        # with the same model and data. Only log non-path options.
        settings = {k: os.environ.get(k) for k in (
            'SH_REAL_FIXES', 'SH_LIVE_LAYERS', 'SH_SOLO_MOVE', 'SH_EQUIP_BAN',
            'ECON_GEN_MODE', 'ECON_REAL_PICK', 'ECON_CMD_CAND')}
        # The retired upstream fixes are unconditional. Keep the old baseline
        # spelling for this engine without rewriting the recorded rules.
        settings['SH_DEV_FIXES'] = 'all'
        if recording:
            header['settings'] = settings
        elif 'settings' in header:
            require(header['settings'], settings, 'simulation settings')
        digests = data_digests(args.data)
        fingerprint = hashlib.sha256(json.dumps(digests, sort_keys=True, separators=(',', ':')).encode()).hexdigest()[:12]
        if not recording:
            check_data(header, digests, args.allow_data_change)
        env = Act3Env(args.data)
        if recording:
            # Older builds expose only the frozen module-level V3_1_1 roster.
            roster = args.bands or getattr(env.pool, 'bands', ext.BANDS)
            matrix = list(cases(ext, roster, args.seeds or [137]))
            if args.leaders:
                matrix.extend(leader_cases())
        else:
            matrix = header.get('cases')
        if not isinstance(matrix, list) or not matrix:
            raise ValueError('baseline requires a nonempty list of cases')
        placements = 'placement' in inspect.signature(env.reset).parameters
        if recording:
            header.update(data_sha256=digests, cases=matrix, placements=placements)
            stream.write(json.dumps(header) + '\n')
        # Original v1 and v2 files always contained placements.
        baseline_placements = header.get('placements', True)
        if not isinstance(baseline_placements, bool):
            raise ValueError('baseline placements must be a boolean')
        if baseline_placements and not placements:
            raise ValueError('baseline requires a candidate with placement replay support')
        for i, case in enumerate(matrix, 1):
            expected = None if recording else read_row(stream, f'game {i} of {len(matrix)}')
            # The pool captures the lineup flag at creation. Enable it only for the
            # appended leader cases, leaving ordinary episode records unchanged.
            if case.get('leader') and leader_env is None:
                os.environ.update(ECON_LINEUP14='1', ECON_LAYOUT14='1')
                leader_env = Act3Env(args.data)
            try:
                run = play(leader_env if case.get('leader') else env, case, expected,
                           placements=placements, baseline_placements=baseline_placements, policy=policy)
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
            counts['placements'] += len(run['game'].get('placements') or [])
            counts['restores'] += case['restore']
            counts['recorded_replays'] += 'recorded_picks' in run
            counts['decisions'] += len(run['steps'])
            actions.update(step['action'][0] for step in run['steps'])
        if not recording and stream.read(1):
            raise ValueError('extra baseline rows')
    print(dict(counts), dict(actions), f'placement={policy}', f'data={fingerprint}', f'{time.monotonic() - started:.2f}s')
    return int(bool(counts['failed']))


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (ValueError, EOFError, OSError) as error:
        sys.exit(str(error))
