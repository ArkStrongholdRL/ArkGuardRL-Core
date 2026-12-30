"""Freeze Harness cases, then score recorded or proposed policies offline."""
import argparse
from collections import Counter, defaultdict
from importlib import import_module
import json
from pathlib import Path
from statistics import mean

from arkguardrl_core.live import Formation, LiveEngine, VERSION, resource_paths

if __package__:
    from . import prepare_data
    from .bench_cases import ERRORS, SCHEMA, TOLERANCE, extract, number, read_rows, validate_truth, write_rows
else:
    import prepare_data
    from bench_cases import ERRORS, SCHEMA, TOLERANCE, extract, number, read_rows, validate_truth, write_rows


def parity(expected, metrics, tolerance):
    errors = {k: abs(v - metrics[k]) if k in metrics else None for k, v in validate_truth(expected).items()}
    return errors, [k for k, v in errors.items() if v is None or v > tolerance[k]]


def macro(engine, case, policy):
    batch, actions = engine.inputs(case['state'], 'econ', stats=case['stats'])
    command = case.get('command') or {}
    matches = []
    for i, a in enumerate(actions):
        name = a['kind']
        if name == 'buy':
            name += str(a['idx'])
        if name == case['action'] or (name == 'sell' and a.get('uid') == command.get('uid')):
            matches.append(i)
    if len(matches) != 1:
        raise ValueError('logged command not uniquely legal')
    if policy is None:
        return {'status': 'unscored', 'legal': len(actions)}
    pick = policy(batch, actions)
    if type(pick) is not int or not 0 <= pick < len(actions):
        raise ValueError('policy returned invalid action index')
    # Divergence from a losing move is not evidence of improvement.
    return dict(status='scored', agreed=pick == matches[0], chosen=actions[pick], failed=case['failed'])


def score(engine, case, model=None, policy=None, tolerance=TOLERANCE, adjust=False):
    if case['gameData'] != VERSION or case['schema'] != SCHEMA:
        raise ValueError('case version mismatch')
    kind = case['kind']
    if kind == 'C':
        return macro(engine, case, policy)
    out = engine.benchmark(case['state'], model if kind == 'A' else None,
                           stats=case['stats'], adjust_positional=adjust and kind == 'A')
    metrics = out['metrics']
    if kind == 'B':
        errors, flags = parity(case['truth'], metrics, tolerance)
        out.update(errors=errors, truth=case['truth'])
    elif kind == 'A':
        base = case['baseline']
        flags = [k for k in ('prepLayers', 'position', 'layers', 'progress', 'cleared')
                 if k in base and metrics[k] < base[k]]
        flags += [k for k in ('leaks', 'loss') if k in base and metrics[k] > base[k]]
        out['baseline'] = base
    else:
        raise ValueError('unknown case class')
    return dict(out, status='alert' if flags else 'pass', flags=flags)


def evaluate(engine, cases, **options):
    for case in cases:
        info = {k: case[k] for k in ('id', 'game', 'kind', 'round', 'wave', 'boss', 'tags', 'split')}
        try:
            yield dict(info, **score(engine, case, **options))
        except ERRORS as e:
            yield dict(info, status='error', reason=str(e))


def summarize(results):
    counts, errors, agreements = Counter(), defaultdict(list), defaultdict(list)
    for row in results:
        counts[row['kind'] + '.' + row['status']] += 1
        for k, v in row.get('errors', {}).items():
            if v is not None:
                errors[k].append(v)
        if 'agreed' in row:
            agreements['failure' if row['failed'] else 'success'].append(row['agreed'])
    def stats(xs):
        return dict(n=len(xs), mean=mean(xs) if xs else None)
    return dict(counts=counts, mae={k: stats(errors[k]) for k in TOLERANCE},
                agreement={k: stats(agreements[k]) for k in ('success', 'failure')})


def freeze(paths, engine, logs, out, truth=None):
    if truth is not None and len(logs) != 1:
        raise ValueError('a measurement file belongs to exactly one match')
    cases, rejects = {}, []
    for path in logs:
        try:
            records, skipped = extract(path, paths, engine, truth and truth['rounds'])
            if truth is not None and any(row['game'] != truth['game'] for row in records + skipped):
                raise ValueError('measurement match id mismatch')
        except ERRORS as e:
            rejects.append(dict(file=path.name, issues=[dict(route='invalid-log', reason=str(e))]))
            continue
        rejects.extend(skipped)
        for row in records:
            if cases.setdefault(row['id'], row) != row:
                raise ValueError('conflicting copies of ' + row['id'])
    write_rows(out / 'cases.jsonl', cases.values())
    write_rows(out / 'rejects.jsonl', rejects)
    return dict(cases=Counter(c['split'] + '.' + c['kind'] for c in cases.values()), rejected=len(rejects))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('data', type=Path)
    parser.add_argument('out', type=Path, help='new directory')
    sub = parser.add_subparsers(required=True, dest='op')
    make = sub.add_parser('extract')
    make.add_argument('logs', nargs='+', type=Path)
    make.add_argument('--truth', type=Path)
    run = sub.add_parser('run')
    run.add_argument('cases', type=Path)
    run.add_argument('--split', default='eval', choices=['eval', 'train', 'all'])
    run.add_argument('--formation', type=Path)
    run.add_argument('--adjust-positional', action='store_true')
    run.add_argument('--policy', help='trusted module with choose(batch, actions) -> int')
    run.add_argument('--min-agreement', type=float, help='successful C cases only')
    run.add_argument('--tolerance', type=json.loads, default={})
    args = parser.parse_args()
    paths = resource_paths(args.data)
    engine = LiveEngine(*paths)
    args.out.mkdir(parents=True, exist_ok=False)
    if args.op == 'extract':
        truth = json.loads(args.truth.read_bytes()) if args.truth else None
        summary = freeze(paths, engine, args.logs, args.out, truth)
        code = 0 if summary['cases'] else 2
    else:
        if (not isinstance(args.tolerance, dict) or args.tolerance.keys() - TOLERANCE.keys()
                or any(not number(v) or v < 0 for v in args.tolerance.values())):
            parser.error('expected non-negative metric tolerances')
        if args.min_agreement is not None and not 0 <= args.min_agreement <= 1:
            parser.error('agreement must be in [0,1]')
        cases = [r for r in read_rows(args.cases) if args.split in ('all', r['split'])]
        results = list(evaluate(engine, cases, model=Formation(args.formation) if args.formation else None,
                                policy=import_module(args.policy).choose if args.policy else None,
                                tolerance=TOLERANCE | args.tolerance, adjust=args.adjust_positional))
        write_rows(args.out / 'results.jsonl', results)
        summary = summarize(results)
        if args.formation:
            sha = prepare_data.digest(args.formation)
            summary['formation'] = dict(sha256=sha, pinned=sha == prepare_data.PINS['formation_sha256'],
                                        adjustPositional=args.adjust_positional)
        code = int(any(r['status'] in ('alert', 'error') for r in results))
        agreement = summary['agreement']['success']['mean']
        if args.min_agreement is not None:
            if agreement is None:
                code = 2
            elif agreement < args.min_agreement:
                code = 1
        if not results or all(r['status'] == 'unscored' for r in results):
            code = 2
    print(json.dumps(summary, ensure_ascii=False))
    (args.out / 'summary.json').write_text(json.dumps(summary, indent=2), encoding='utf-8')
    return code


if __name__ == '__main__':
    raise SystemExit(main())
