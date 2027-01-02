"""单人规程 20 on the Rust act3 engine (crates/act3, crates/act3-python)."""
import json
import os
from pathlib import Path

_loaded = None
_LEGACY_VERSION = 'act3autochess@V3_1_1'


def _data_paths(root, *, live_data=None):
    """Use one version for raw records, generated tables and economy inputs."""
    game = live_data
    manifest = root / 'reference.json'
    info = json.loads(manifest.read_bytes()) if manifest.is_file() else {}
    if game is None:
        # The original V3_1_1 import and its first pinned bundles predate this field.
        version = info.get('version', _LEGACY_VERSION)
    else:
        version = json.loads((game / 'config.json').read_bytes())['version']['id']
        if 'version' in info and info['version'] != version:
            raise ValueError(f'{game}/config.json does not match {manifest}')
    if version not in (_LEGACY_VERSION, 'act3autochess@V3_1_2'):
        raise ValueError(f'unsupported Act3 data version: {version!r}')
    tag = version.split('@')[1].lower()
    econ = root / 'training/econ'
    if game is None:
        game = root / 'data/stronghold-protocol' / version.lower().replace('@', '-')
        if json.loads((game / 'config.json').read_bytes())['version']['id'] != version:
            raise ValueError(f'{game}/config.json does not match bundle version {version}')
        loadout = root / f'data/loadout_{tag}.json'
        diy = root / f'engine/diy_{tag}.json'
    else:
        loadout = econ / 'versions' / tag / 'loadout.json'
        diy = root / f'engine/diy_{tag}_all.json'
    paths = {
        'ECON_VERSION': version, 'SH_DATA_DIR': str(game), 'SH_ECON_DIR': str(econ),
        'SH_TABLES': str(root / f'engine/tables_{tag}.json'),
        'SH_LOADOUT': str(loadout), 'SH_DIY': str(diy),
        'SH_SIMDATA': str(root / f'data/simdata_{tag}_diy_p1.json'),
    }

    if version != _LEGACY_VERSION:
        for key in ('SH_TABLES', 'SH_LOADOUT', 'SH_DIY', 'SH_SIMDATA'):
            if not Path(paths[key]).is_file():
                raise FileNotFoundError(paths[key])
    return paths


def load(data, battle_stats=False, *, all_diy=False):
    """The extension, set up once per process. `data` holds data/, engine/, training/ and models/ as in alpha-ark-cond.

    The engine reads its rule switches from the process environment, so they are set here.
    battle_stats=True adds `stats` to every rounds[].fight (docs/usage.md). The results stay the same.
    """
    global _loaded
    root = Path(data).resolve(strict=True)
    if _loaded:
        if _loaded[1:] != (root, all_diy, battle_stats):
            raise RuntimeError(f'the engine already runs on {_loaded[1]}, or with other load options')
        return _loaded[0]
    paths = _data_paths(root)
    if all_diy:
        paths['SH_DIY'] = str(Path(paths['SH_DIY']).with_suffix('')) + '_all.json'
        if not Path(paths['SH_DIY']).is_file():
            raise FileNotFoundError(paths['SH_DIY'])
    for k in [k for k in os.environ if k.startswith(('SH_', 'ECON_'))]:
        del os.environ[k]
    os.environ.update({
        **paths, 'SH_LOADOUT_ID': '0',
        'ECON_DIY': '1', 'ECON_DIY_POOL': 'all' if all_diy else f'{root}/data/pool/diy_pool.json',
        'ECON_DIY_TIERS': '5',
        'SH_ENEMY_BUFFS': f'{root}/training/econ/full/enemy_buffs_single20.json',
        'ECON_GEN_RS': f'{root}/models/formation-v2.genrs', 'ECON_GEN_MODE': 'b', 'ECON_REAL_PICK': 'all',
        'ECON_REAL': '1', 'ECON_REAL_TB_MODE': 'linear', 'ECON_PHI': '0', 'ECON_NOHUNT': '1',
        'ECON_MORPHFEAT': '1', 'ECON_POTENTIAL': '1', 'ECON_CULTIVATE': '6=3,*=0',
        'ECON_NO_ITEM_SELL': '1', 'ECON_OFFER_WAIT': '1', 'ECON_ITEM_DESTROY': '0', 'ECON_OFFER_FEAT': '1', 'ECON_MERGE_FEAT': '1',
        'SH_MAP_FEAT': '1', 'SH_BOSSES': '1', 'SH_ITEM_ROW': '1', 'SH_COCOON_FIX': '1', 'SH_NO_AUTOSELL': '1',
        'SH_OFFER_LOCK': '1', 'SH_LIVE_LAYERS': 'all', 'SH_REAL_FIXES': 'all,-solomove',
        'SH_SOLO_MOVE': 'training',
        'SH_EQUIP_BAN': 'chess_item_5_06:chess_', 'SH_DETAIL': '1',
    })
    if battle_stats:
        os.environ['SH_BATTLE_STATS'] = '1'
    from . import _act3
    _loaded = _act3, root, all_diy, battle_stats
    return _loaded[0]


class Act3Env:
    """One match: reset / step / save / load. Use the extension's Act3Pool for many."""

    def __init__(self, data, battle_stats=False, *, all_diy=False):
        self.pool = load(data, battle_stats, all_diy=all_diy).Act3Pool(1)

    def _next(self):
        batch, done, errors = self.pool.recv()
        if errors:
            raise RuntimeError(errors[0][1])
        if batch and 'placements' in batch:
            request = json.loads(batch['placements'][0][1])
            return {'placement': request}, None
        return (None, json.loads(done[0][1])) if done else (batch, None)

    def register_placement(self, name, leader, normal=None, scorer=None, rehearse=None):
        """Load weights once. Pass the registered name to reset(placement=...).

        rehearse=(candidates, battles): fight the candidate layouts before each choice.
        """
        self.pool.register_placement(name, str(leader), str(normal) if normal else None,
                                     str(scorer) if scorer else None, rehearse)

    def reset(self, seed, band='band_bonus', core=None, start=None, *, placement=None, layouts=None):
        """Choose builtin, external, recorded, a registered name, or the default model."""
        self.pool.reset(0, seed, band, core, None if start is None else json.dumps(start),
                        placement, layouts if layouts is None or isinstance(layouts, str) else json.dumps(layouts))
        return self._next()

    def step(self, action):
        """→ (observation, None), or (None, result) when the match has ended."""
        self.pool.act([0], [int(action)])
        return self._next()

    def place(self, plan, request_id, battle_seed=None):
        """Submit [[uid, "row,col", direction], ...] with the original request's ID.

        battle_seed reseeds the random stream of this round's fight alone; the board, enemies and economy stay.
        """
        self.pool.place([0], [json.dumps(plan)], [request_id], [battle_seed])
        return self._next()

    def propose(self, name, request_id):
        """Rank a registered formation's plans at the pending external decision, without advancing it."""
        return json.loads(self.pool.propose(0, request_id, name))

    def save(self):
        return self.pool.save(0)

    def load(self, state, start=None):
        self.pool.load(0, state, None if start is None else json.dumps(start))
        return self._next()

    def describe(self):
        return json.loads(self.pool.describe(0))
