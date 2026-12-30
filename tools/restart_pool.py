"""Serializable real and simulated failure prefixes. Never deserialize a Python checkpoint."""
import argparse
from importlib import import_module
import json
from pathlib import Path

from arkguardrl_core.act3 import Act3Env
from arkguardrl_core.live import VERSION
if __package__:
    from .bench_cases import SCHEMA, TOLERANCE, digest, read_rows, write_rows
    from . import prepare_data
    from .stronghold_bench import parity
else:
    from bench_cases import SCHEMA, TOLERANCE, digest, read_rows, write_rows
    import prepare_data
    from stronghold_bench import parity


FORMATION_SHA = prepare_data.PINS['formation_sha256']


def formation(root):
    """Use the same weights as prepare_data. The legacy filename does not identify V3."""
    from arkguardrl_core._act3 import Act3Formation
    path = root / prepare_data.FORMATION
    if prepare_data.digest(path) != FORMATION_SHA:
        raise ValueError(f'{path} does not match the pinned Formation V3 weights, rebuild with prepare_data.py')
    return Act3Formation(str(path))


def entry(source, task, game, rnd, start, tags, **extra):
    return dict(schema=SCHEMA, gameData=VERSION, source=source, split='train', task=task,
                game=game, round=rnd, reset=start, tags=tags, **extra)


def live_entries(cases):
    """No eval games, no high-score imitation, no unobserved failure targets."""
    cases = list(cases)
    if any(c['schema'] != SCHEMA or c['gameData'] != VERSION for c in cases):
        raise ValueError('unsupported case version')
    held = {c['game'] for c in cases if c['split'] != 'train'}
    measured = {(c['game'], c['round']): c['truth'] for c in cases if c['kind'] == 'B'}
    defeats = set()
    for c in cases:
        key = c['game'], c['round']
        if c['kind'] == 'A' and c['failed']:
            if key not in measured or not parity(measured[key], c['baseline'], TOLERANCE)[1]:
                defeats.add(key)
    for c in cases:
        r, game, kind = c['round'], c['game'], c['kind']
        if game in held or kind not in ('A', 'C'):
            continue
        if kind == 'A' and (game, r) not in defeats:
            continue
        if kind == 'C' and not (10 <= r <= 13 and any((game, r+i) in defeats for i in (1, 2))):
            continue
        screen = c['state']
        reset = dict(seed=1, band=screen['self']['bandId'],
                     start=dict(round=r, mid=True, screen=screen, st=c['stats']))
        yield entry('live', 'placement' if kind == 'A' else 'econ', game, r, reset, c['tags'], case=c['id'])


def signature(env):
    state = env.describe()
    state.pop('request_id', None)
    return digest(state)


def advance(env, obs, action):
    if 'placement' in obs:
        return env.place(action, obs['placement']['request_id'])
    return env.step(action)


def replay(env, item):
    if (item['split'] != 'train' or item['schema'] != SCHEMA or item['gameData'] != VERSION
            or item['task'] not in ('econ', 'placement') or item['source'] not in ('sim', 'live')):
        raise ValueError('unsupported restart')
    obs, done = env.reset(**item['reset'], placement='external')
    for act in item.get('prefix', []):
        if done is not None:
            raise ValueError('trajectory ended before checkpoint')
        obs, done = advance(env, obs, act)
    if item['task'] == 'placement' and item['source'] == 'live':
        while obs is not None and 'placement' not in obs:
            choices = env.describe()['candidates']
            end = next((i for i, c in enumerate(choices) if c[0] == 'end'), None)
            if end is None:
                raise ValueError('battle snapshot has pending choice')
            obs, done = env.step(end)
    if obs is None or ('placement' in obs) != (item['task'] == 'placement'):
        raise ValueError('restart phase mismatch')
    view = env.describe()
    if view.get('r', view.get('round')) != item['round'] or (
            item['task'] == 'econ' and view.get('phase') != 'econ') or (
            item.get('signature') and item['signature'] != signature(env)):
        raise ValueError('restart state drift')
    return obs


def collect(env, reset, actor, formation):
    """Collect at actual decision boundaries. Prefixes include previous external layouts."""
    obs, done = env.reset(**reset, placement='external')
    prefix, points = [], {}
    while obs is not None:
        view = env.describe()
        if 'placement' in obs:
            r = view['round']
            if r >= 10:
                points['placement', r] = len(prefix), signature(env)
            act = json.loads(formation.place(json.dumps(obs['placement'])))['plan']
        else:
            r = view['r']
            if 10 <= r <= 13 and view['phase'] == 'econ' and ('econ', r) not in points:
                points['econ', r] = len(prefix), signature(env)
            act = int(actor(obs, view))
        prefix.append(act)
        obs, done = advance(env, obs, act)
    result = done['result']
    r = result['round']
    if done.get('placement_fallbacks') or r < 10 or not (
            result['dead'] or r == 14 and not result['win'] or r == 15 and not result['hcl']):
        return
    game = digest([reset, prefix])
    for key in [('placement', r), ('econ', r-1), ('econ', r-2)]:
        if key not in points:
            continue
        index, state = points[key]
        yield entry('sim', key[0], game, key[1], reset, ['boss'] if r >= 14 else [],
                    prefix=prefix[:index], signature=state, failureRound=r)


def sample(pool, task, rng, live_weight=2., focus_weight=2.):
    if live_weight <= 0 or focus_weight <= 0:
        raise ValueError('weights must be positive')
    choices, weights = [], []
    for item in pool:
        if item['task'] != task or item['split'] != 'train':
            continue
        focus = set(item['tags']) - {'failure'}
        choices.append(item)
        weights.append((live_weight if item['source'] == 'live' else 1.) * (focus_weight if focus else 1.))
    if not choices:
        raise ValueError(f'no training restarts for {task}')
    return rng.choices(choices, weights=weights)[0]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('data', type=Path, help='Core bundle')
    p.add_argument('out', type=Path, help='new directory')
    p.add_argument('--cases', nargs='+', type=Path, default=[])
    p.add_argument('--seeds', nargs='+', type=int)
    p.add_argument('--actor', help='trusted Python module with act(obs, description) -> index')
    p.add_argument('--band', default='band_bonus')
    p.add_argument('--core')
    p.add_argument('--start', type=Path)
    args = p.parse_args()
    if (not args.cases and not args.seeds) or (args.seeds and not args.actor):
        p.error('provide --cases and/or --seeds with --actor')
    env = Act3Env(args.data)
    items = list(live_entries(r for f in args.cases for r in read_rows(f)))
    if args.seeds:
        model = formation(args.data)
        actor = import_module(args.actor).act
        start = json.loads(args.start.read_bytes()) if args.start else None
        for seed in args.seeds:
            items.extend(collect(env, dict(seed=seed, band=args.band, core=args.core, start=start), actor, model))
    args.out.mkdir(parents=True)
    pool, rejected = {}, []
    for item in items:
        try:
            replay(env, item)
            item['signature'] = signature(env)
            pool.setdefault((item['task'], item['signature']), item)
        except (RuntimeError, ValueError) as e:
            rejected.append(dict(game=item['game'], round=item['round'], reason=str(e)))
    write_rows(args.out / 'pool.jsonl', pool.values())
    write_rows(args.out / 'rejected.jsonl', rejected)
    print(json.dumps(dict(accepted=len(pool), rejected=len(rejected))))
    return 0 if pool else 2


if __name__ == '__main__':
    raise SystemExit(main())
