"""Online RLOO for an economy action head or a reranker of Formation V3 proposals."""
import argparse
from collections import Counter
from importlib import import_module
import json
from pathlib import Path
import random

import numpy as np

if __package__:
    from .restart_pool import Act3Env, FORMATION_SHA, VERSION, advance, formation, read_rows, replay, sample, signature
else:
    from restart_pool import Act3Env, FORMATION_SHA, VERSION, advance, formation, read_rows, replay, sample, signature


def act(obs, view):
    """Simple collector for smoke runs. Replace with the deployed policy for mining."""
    for kind in ('level', 'buy', 'end'):
        for i, action in enumerate(view['candidates']):
            if action[0] == kind:
                return i
    return 0


def economy_features(obs):
    """Candidate types and bounded dynamic features, also usable on LiveEngine.inputs."""
    return [dict({f'type/{t}': 1.}, **{f'd/{j}': float(x) for j, x in enumerate(np.tanh(d)) if x})
            for t, d in zip(obs['ct'], obs['cd'])]


def layouts(model, request):
    answer = json.loads(model.place(json.dumps(dict(request, alternatives=True))))
    candidates = [(answer['source'], answer['plan']), *(answer['alternatives'] or [])]
    ids = {p['uid']: p['id'] for p in request['state']['pieces']}
    seen = set()
    plans, features = [], []
    for source, plan in candidates:
        key = tuple(sorted(map(tuple, plan)))
        if key in seen:
            continue
        seen.add(key)
        plans.append(plan)
        f = Counter({f'source/{source}': 1., 'first': float(len(plans) == 1)})
        for uid, tile, direction in plan:
            p = ids.get(uid, 'summon')
            f[f'{p}/{tile}'] += 1
            f[f'{p}/{direction}'] += 1
        features.append(f)
    return plans, features


def probabilities(weights, features, prior=None):
    scores = np.array([sum(weights.get(k, 0.) * x for k, x in f.items()) for f in features], dtype=float)
    if prior is not None:
        prior = np.asarray(prior, dtype=float)
        if prior.shape != scores.shape:
            raise ValueError('expected one logit per candidate')
        scores += prior
    if not np.isfinite(scores).all():
        raise ValueError('invalid logits')
    exps = np.exp(scores - scores.max())
    return exps / exps.sum()


def choose(weights, features, rng, gradient, prior=None):
    probs = probabilities(weights, features, prior)
    choice = int(rng.choice(len(probs), p=probs))
    # grad log softmax = chosen features minus their policy expectation.
    for i, f in enumerate(features):
        for key, x in f.items():
            gradient[key] += float(((i == choice) - probs[i]) * x)
    return choice


def reward(done, start):
    result = done['result']
    rounds = [r for r in done['rounds'] if r['r'] >= start]
    lp = rounds[-1]['lpAfter']
    # LP loss is capped. Counted leaks still distinguish two lethal layouts.
    leaks = sum(len(r['fight'].get('leaked', [])) for r in rounds)
    return (float(result['fa']) + float(result['hc']) + .1 * len(rounds) + .01 * lp
            - .002 * leaks - float(done['placement_fallbacks'] or 0))


def rollout(env, saved, item, model, weights, rng, actor, logits=None):
    obs, done = env.load(saved)
    if signature(env) != item['signature']:
        raise ValueError('restore changed the decision')
    gradient = Counter()
    while obs is not None:
        if 'placement' in obs:
            req = obs['placement']
            if item['task'] == 'placement' and req['round'] == item['round']:
                plans, features = layouts(model, req)
                action = plans[choose(weights, features, rng, gradient)]
            else:
                action = json.loads(model.place(json.dumps(req)))['plan']
        else:
            view = env.describe()
            if item['task'] == 'econ' and view['phase'] == 'econ':
                prior = logits(obs, view) if logits else None
                action = choose(weights, economy_features(obs), rng, gradient, prior)
            else:
                action = int(actor(obs, view))
        obs, done = advance(env, obs, action)
    return reward(done, item['round']), gradient


def update(weights, group, rate):
    n = len(group)
    if n < 2:
        raise ValueError('RLOO requires at least two trajectories')
    total = sum(r for r, _ in group)
    for value, grad in group:
        advantage = sum(value - other for other, _ in group) / (n - 1)
        if not advantage:
            continue
        for key, v in grad.items():
            weights[key] = weights.get(key, 0.) + rate * advantage * v / n
    return total / n


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('data', type=Path)
    p.add_argument('pool', type=Path)
    p.add_argument('out', type=Path)
    p.add_argument('--task', required=True, choices=['placement', 'econ'])
    p.add_argument('--steps', type=int, default=1)
    p.add_argument('--group', type=int, default=4)
    p.add_argument('--rate', type=float, default=.01)
    p.add_argument('--seed', type=int, default=137)
    p.add_argument('--init', type=Path, help='continue training an existing JSON head')
    p.add_argument('--live-weight', type=float, default=2.)
    p.add_argument('--focus-weight', type=float, default=2.)
    p.add_argument('--actor', help='trusted module with act(obs, view) and optional logits(obs, view)')
    args = p.parse_args()
    if args.group < 2 or args.steps < 1 or args.rate <= 0:
        p.error('need group >= 2, steps >= 1 and positive rate')
    pool = list(read_rows(args.pool))
    env = Act3Env(args.data)
    model = formation(args.data)
    actor = import_module(args.actor) if args.actor else None
    rng, draws = np.random.default_rng(args.seed), random.Random(args.seed)
    weights = {'first': 1.} if args.task == 'placement' else {}
    if args.init:
        head = json.loads(args.init.read_bytes())
        if head.get('formationSha256') != FORMATION_SHA:
            p.error('initial head requires the pinned Formation V3 weights')
        if (head['gameData'], head['task'], head['actor']) != (VERSION, args.task, args.actor):
            p.error('initial head version, task or actor mismatch')
        weights = head['weights']
    for step in range(args.steps):
        row = sample(pool, args.task, draws, args.live_weight, args.focus_weight)
        replay(env, row)
        saved = env.save()
        group = [rollout(env, saved, row, model, weights, rng, actor.act if actor else act,
                         getattr(actor, 'logits', None)) for _ in range(args.group)]
        value = update(weights, group, args.rate)
        print(json.dumps(dict(step=step, game=row['game'], round=row['round'], mean=value,
                              rewards=[r for r, _ in group])))
    with args.out.open('x', encoding='utf-8') as stream:
        json.dump(dict(gameData=VERSION, formationSha256=FORMATION_SHA, task=args.task,
                       actor=args.actor, seed=args.seed, steps=args.steps,
                       group=args.group, rate=args.rate, weights=weights), stream, allow_nan=False)


if __name__ == '__main__':
    main()
