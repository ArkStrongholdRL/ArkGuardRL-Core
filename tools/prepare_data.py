"""Build a new solo-20 data directory from pinned game data and existing training inputs."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

PINS = json.loads((Path(__file__).resolve().parents[1] / 'crates/act3/data/reference.json').read_bytes())
VERSION = PINS['version']
TAG = VERSION.split('@')[1].lower()
SLUG = VERSION.lower().replace('@', '-')
GAME = Path('data/stronghold-protocol') / SLUG
REFERENCE = PINS['stronghold_protocol']
ALPHA = PINS['alpha_ark']
MANIFEST = Path(__file__).parent / 'reference' / (SLUG + '.sha256')
LOADOUT = f'data/loadout_{TAG}.json'
POOL = 'data/pool/diy_pool.json'
DIY = f'engine/diy_{TAG}.json'
DIY_ALL = f'engine/diy_{TAG}_all.json'
TABLES = f'engine/tables_{TAG}.json'
SIM = f'data/simdata_{TAG}_diy_p1.json'
ECON = f'training/econ/versions/{TAG}/'
FORMATION = 'models/formation-v2.genrs'
BOSS_RULES = {f'mode_multi_{level}': f'data/bossrules_mode_multi_{level}.json'
              for level in ('funny', 'normal', 'hard', 'abyss')}
INPUTS = [LOADOUT, POOL, 'training/econ/full/enemy_buffs_single20.json'] + [
    ECON + name for name in ('cycle_dps2.json', 'full/vocab.json', 'zones.json',
                             'rates.json', 'rates_user.json', 'rates_skillref.json')]


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check_game(folder, source=False):
    expected = {}
    for line in MANIFEST.read_text().splitlines():
        sha, name = line.split()
        if source or '/' not in name:
            expected[name] = sha
    names = {p.name for p in folder.iterdir() if p.suffix.lower() == '.json'}
    bad = names - expected.keys()
    for name, sha in expected.items():
        if not (folder / name).is_file() or digest(folder / name) != sha:
            bad.add(name)
    if bad:
        raise ValueError('Game data differs from reference: ' + ', '.join(sorted(bad)))
    return sorted(names)


def fingerprint(root, *, static=False):
    check_game(root / GAME)
    sim = json.loads((root / SIM).read_bytes())
    definitions = sim['diy']
    for key in battle_picks(root):
        if not definitions.get(key):
            raise ValueError(f'Missing DIY battle definition: {key}')
    files = INPUTS + [ECON + 'loadout.json', TABLES, DIY, DIY_ALL, SIM]
    # Static ships only solo-20. Keep the original exporter's multiplayer checks and manifest.
    files += [FORMATION] if static else list(BOSS_RULES.values())
    hashes = {name: digest(root / name) for name in files}
    info = dict(version=VERSION, reference=REFERENCE, generator=ALPHA, sha256=hashes)
    if static:
        info['profile'] = 'static-solo'
        if hashes[FORMATION] != PINS['formation_v2_sha256']:
            raise ValueError('Unexpected formation-v2.genrs SHA-256')
        rules = sim['game']['bossRules']
        if rules['modeId'] != 'mode_single_20' or not rules['poolHp'] or sim['potential'] != 1:
            raise ValueError(f'Wrong solo battle data in {SIM}')
        table = json.loads((root / TABLES).read_bytes())
        if any(h != hashes[LOADOUT] for h in (table['loadoutSha'], sim['loadoutSha'], hashes[ECON + 'loadout.json'])):
            raise ValueError('Loadout mismatch between training inputs, tables and battle data')
    return info


def copy(src, dst):
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)


def checked_loadout(repo, chess, loadout):
    # Both exporters can hash a rejected input while using default skills.
    script = """
        import { readFileSync } from 'node:fs';
        import { checkLoadout } from './shared/protocol.js';
        const [chess, entries] = process.argv.slice(1).map(p => JSON.parse(readFileSync(p, 'utf8')));
        const result = checkLoadout(entries, id => chess[id]);
        if (!result.ok) {
            console.error(result.detail);
            process.exit(1);
        }
        console.log(JSON.stringify(result.loadout));
    """
    result = subprocess.run(['node', '--input-type=module', '-e', script,
                             chess.resolve(), loadout.resolve()], cwd=repo, capture_output=True, text=True)
    if result.returncode:
        raise ValueError(f'Loadout validation failed: {result.stderr.strip()}')
    return json.loads(result.stdout)


def battle_picks(root):
    # The live roster uses default modules. Training may select another legal
    # module (including none) for the same operator and skill.
    chess = json.loads((root / GAME / 'chess.json').read_bytes())
    picks = {}
    for path in (DIY_ALL, DIY):
        table = json.loads((root / path).read_bytes())
        for tier, group in table['tiers'].items():
            for slot in group['slots'][:table['bringLimits'][tier]]:
                for candidate in group['cands']:
                    pick = candidate['forms'][0]['kept']
                    potential = 6 if candidate['proto'] else 1
                    module = pick.get('uniEquipId') or ''
                    for form in (slot, chess[slot]['goldenId']):
                        key = f"{form}|diy|{pick['charId']}|{pick['skillIndex']}|{module}|p{potential}"
                        picks[key] = dict(pick, chessId=form, potential=potential)
    return picks


def training_table(table, pool):
    """Restrict the published live table to the exact training choices, in pool order."""
    if table['version'] != VERSION or table['pool'] != 'all':
        raise ValueError(f'Expected {VERSION} full DIY table')
    picks = [(p['charId'], p['skill'] - 1) for p in pool]
    if not picks or len(set(picks)) != len(picks):
        raise ValueError('Empty or duplicate DIY pool entries')
    tiers = {}
    for tier, group in table['tiers'].items():
        by_skill = {(c['charId'], c['skillIndex']): c for c in group['cands']}
        if len(by_skill) != len(group['cands']):
            raise ValueError(f'Duplicate DIY candidate in tier {tier}')
        try:
            tiers[tier] = dict(group, cands=[by_skill[key] for key in picks])
        except KeyError as e:
            raise ValueError(f'Missing DIY candidate in tier {tier}: {e}') from e
    return dict(table, tiers=tiers, pool='diy_pool.json', tokens={})


def build_static(root, model, out):
    source = root / 'alpha-ark'
    game = root / 'data' / SLUG
    for name in check_game(game):
        copy(game / name, out / GAME / name)
    for name in [*INPUTS, TABLES, DIY_ALL, SIM]:
        src = ECON + 'loadout.json' if name == LOADOUT else name
        copy(source / src, out / name)
    copy(out / LOADOUT, out / ECON / 'loadout.json')
    copy(model, out / FORMATION)
    if (source / 'NOTICE.md').is_file():
        copy(source / 'NOTICE.md', out / 'NOTICE.md')
    pool = json.loads((out / POOL).read_bytes())['pool']
    table = training_table(json.loads((out / DIY_ALL).read_bytes()), pool)
    (out / DIY).write_text(json.dumps(table, ensure_ascii=False), encoding='utf-8')


def build(source, alpha, repo, out):
    def git(*args):
        return subprocess.check_output(['git', '-C', repo, *args]).strip().decode()

    rel = 'data/versions/' + SLUG
    if (git('rev-parse', 'HEAD') != REFERENCE or git('rev-parse', f'HEAD:{rel}') != PINS['data_tree']
            or git('status', '--porcelain', '--', 'server', 'shared', 'tools/versions', rel)):
        raise ValueError(f'Use a clean Stronghold-Protocol checkout at {REFERENCE}')
    for name in check_game(repo / rel, source=True):
        copy(repo / rel / name, out / GAME / name)
    # AlphaArk v0.3.2 ships V3_1_1 training inputs. Never mix versions within a set.
    source_tag = TAG if (source / LOADOUT).exists() else 'v3_1_1'
    for name in INPUTS:
        copy(source / name.replace(TAG, source_tag), out / name)
    expected = checked_loadout(repo, out / GAME / 'chess.json', out / LOADOUT)
    copy(out / LOADOUT, out / ECON / 'loadout.json')
    for model in (source / 'models').glob('*.genrs'):
        copy(model, out / 'models' / model.name)
    if (source / 'NOTICE.md').is_file():
        copy(source / 'NOTICE.md', out / 'NOTICE.md')

    # Run the original exporters against the selected loadout, never AlphaArk's defaults.
    scripts = ['engine/tools/gen_' + name + '.mjs' for name in ('tables', 'diy', 'simdata')]
    scripts += ['training/econ/' + name + '.mjs' for name in ('version', 'gains', 'full/diy', 'full/cands')]
    for name in scripts:
        path = out / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(subprocess.check_output(['git', '-C', alpha, 'show', f'{ALPHA}:{name}']))
    env = {k: v for k, v in os.environ.items() if not k.startswith(('ECON_', 'SH_'))}
    env.update(SP_REPO=str(repo), SRL=str(out / 'training'), ECON_VERSION=VERSION,
               ECON_DIY_POOL=str(out / POOL))
    for name, target in [('tables', TABLES), ('diy', DIY), ('diy', DIY_ALL), ('simdata', SIM)]:
        args = ['node', f'engine/tools/gen_{name}.mjs', target, '--version', VERSION]
        if name == 'simdata':
            # Only bossRules differs by mode. Reuse the staging file before writing solo defs.
            for mode, filename in BOSS_RULES.items():
                subprocess.run(args + ['--mode', mode], check=True, cwd=out, env=env)
                rules = json.loads((out / target).read_bytes())['game']['bossRules']
                if rules['modeId'] != mode or not rules['poolHpN']:
                    raise ValueError(f'Wrong boss rules for {mode}')
                (out / filename).write_text(json.dumps(rules) + '\n')
            pick_file = out / 'battle_picks.json'
            pick_file.write_text(json.dumps(list(battle_picks(out).values())))
            args.extend(['--diy', pick_file.name, '--potential', '1'])
        subprocess.run(args, check=True, cwd=out, env=env | {'ECON_DIY_POOL': 'all'} if target == DIY_ALL else env)
        if name == 'simdata':
            pick_file.unlink()
        if name == 'diy':
            data = json.loads((out / target).read_bytes())
            if data['version'] != VERSION or (target == DIY_ALL and data['pool'] != 'all'):
                raise ValueError(f'Wrong DIY export in {target}')
    for name in scripts:
        (out / name).unlink()
    (out / 'engine/tools').rmdir()
    for name in (TABLES, SIM):
        export = json.loads((out / name).read_bytes())
        if export['loadoutSha'] != digest(out / LOADOUT):
            raise ValueError(f'Loadout mismatch in {name}')
        if name == TABLES and export.get('loadout') != expected:
            raise ValueError(f'Applied loadout mismatch in {name}')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('output', type=Path)
    mode = p.add_mutually_exclusive_group()
    mode.add_argument('--check', action='store_true', help='verify an existing bundle without rebuilding')
    mode.add_argument('--static', type=Path, help='assemble solo data from a Harness Static checkout')
    p.add_argument('--model', type=Path, help='published formation-v2.genrs for --static')
    mode.add_argument('--alphaark', type=Path, help='AlphaArk Git checkout containing v0.3.2')
    p.add_argument('--source', type=Path, help='training inputs, defaults to --alphaark')
    p.add_argument('--reference', type=Path, default=os.getenv('SP_REPO'))
    args = p.parse_args()
    out = args.output.absolute()
    if args.check:
        manifest = json.loads((out / 'reference.json').read_bytes())
        if fingerprint(out, static=manifest.get('profile') == 'static-solo') != manifest:
            p.error('Training inputs or generated files changed. Rebuild the data directory.')
    else:
        if args.static and not args.model:
            p.error('--static requires --model')
        if not args.static and (not args.alphaark or not args.reference):
            p.error('build requires --alphaark and --reference (or SP_REPO)')
        if out.exists() or out.is_symlink():
            p.error('choose a new output directory')
        out.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
            stage = Path(tmp) / 'bundle'
            if args.static:
                build_static(args.static, args.model, stage)
            else:
                build(args.source or args.alphaark, args.alphaark, args.reference.resolve(), stage)
            info = fingerprint(stage, static=bool(args.static))
            (stage / 'reference.json').write_text(json.dumps(info, indent=2) + '\n')
            stage.rename(out)
    print(f'{out} verified against {REFERENCE[:8]}')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        raise SystemExit(str(exc)) from exc
