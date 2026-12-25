"""Build a new solo-20 data directory from pinned game data and existing training inputs."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

VERSION = 'act3autochess@V3_1_1'
SLUG = VERSION.lower().replace('@', '-')
GAME = Path('data/stronghold-protocol') / SLUG
PINS = json.loads((Path(__file__).resolve().parents[1] / 'crates/act3/data/reference.json').read_bytes())
REFERENCE = PINS['stronghold_protocol']
ALPHA = PINS['alpha_ark']
MANIFEST = Path(__file__).parent / 'reference' / (SLUG + '.sha256')
LOADOUT = 'data/loadout_v3_1_1.json'
POOL = 'data/pool/diy_pool.json'
DIY = 'engine/diy_v3_1_1.json'
TABLES = 'engine/tables_v3_1_1.json'
SIM = 'data/simdata_v3_1_1_diy_p1.json'
ECON = 'training/econ/versions/v3_1_1/'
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


def fingerprint(root):
    check_game(root / GAME)
    files = INPUTS + [ECON + 'loadout.json', TABLES, DIY, SIM]
    return dict(reference=REFERENCE, generator=ALPHA,
                sha256={name: digest(root / name) for name in files})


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


def build(source, alpha, repo, out):
    def git(*args):
        return subprocess.check_output(['git', '-C', repo, *args]).strip().decode()

    rel = 'data/versions/' + SLUG
    if (git('rev-parse', 'HEAD') != REFERENCE or git('rev-parse', f'HEAD:{rel}') != PINS['data_tree']
            or git('status', '--porcelain', '--', 'server', 'shared', 'tools/versions', rel)):
        raise ValueError(f'Use a clean Stronghold-Protocol checkout at {REFERENCE}')
    for name in check_game(repo / rel, source=True):
        copy(repo / rel / name, out / GAME / name)
    for name in INPUTS:
        copy(source / name, out / name)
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
    for name, target in [('tables', TABLES), ('diy', DIY), ('simdata', SIM)]:
        args = ['node', f'engine/tools/gen_{name}.mjs', target, '--version', VERSION]
        if name == 'simdata':
            args.extend(['--diy', DIY, '--potential', '1'])
        subprocess.run(args, check=True, cwd=out, env=env)
    for name in scripts:
        (out / name).unlink()
    (out / 'engine/tools').rmdir()
    for name in (TABLES, SIM):
        export = json.loads((out / name).read_bytes())
        if export['loadoutSha'] != digest(out / LOADOUT):
            raise ValueError(f'Loadout mismatch in {name}')
        if name == TABLES and export.get('loadout') != expected:
            raise ValueError(f'Applied loadout mismatch in {name}')
    (out / 'reference.json').write_text(json.dumps(fingerprint(out), indent=2) + '\n')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('output', type=Path)
    p.add_argument('--check', action='store_true', help='verify an existing bundle without rebuilding')
    p.add_argument('--alphaark', type=Path, help='AlphaArk Git checkout containing v0.3.2')
    p.add_argument('--source', type=Path, help='training inputs, defaults to --alphaark')
    p.add_argument('--reference', type=Path, default=os.getenv('SP_REPO'))
    args = p.parse_args()
    out = args.output.absolute()
    if args.check:
        if fingerprint(out) != json.loads((out / 'reference.json').read_bytes()):
            p.error('Training inputs or generated files changed. Rebuild the data directory.')
    else:
        if not args.alphaark or not args.reference:
            p.error('build requires --alphaark and --reference (or SP_REPO)')
        if out.exists() or out.is_symlink():
            p.error('choose a new output directory')
        out.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
            stage = Path(tmp) / 'bundle'
            build(args.source or args.alphaark, args.alphaark, args.reference.resolve(), stage)
            stage.rename(out)
    print(f'{out} verified against {REFERENCE[:8]}')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        raise SystemExit(str(exc)) from exc
