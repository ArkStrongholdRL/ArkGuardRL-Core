"""单人规程 20 on the Rust act3 engine (crates/act3, crates/act3-python)."""
import json
import os
from pathlib import Path

_loaded = None


def load(data):
    """The extension, set up once per process. `data` holds data/, engine/, training/ and models/ as in alpha-ark-cond.

    The engine reads its rule switches from the process environment, so they are set here.
    """
    global _loaded
    root = Path(data).resolve(strict=True)
    if _loaded:
        if _loaded[1] != root:
            raise RuntimeError(f'the engine already runs on {_loaded[1]}')
        return _loaded[0]
    for k in [k for k in os.environ if k.startswith(('SH_', 'ECON_'))]:
        del os.environ[k]
    os.environ.update({
        'ECON_VERSION': 'act3autochess@V3_1_1',
        'SH_DATA_DIR': f'{root}/data/stronghold-protocol/act3autochess-v3_1_1',
        'SH_ECON_DIR': f'{root}/training/econ',
        'SH_TABLES': f'{root}/engine/tables_v3_1_1.json',
        'SH_LOADOUT': f'{root}/data/loadout_v3_1_1.json', 'SH_LOADOUT_ID': '0',
        'SH_SIMDATA': f'{root}/data/simdata_v3_1_1_diy_p1.json',
        'ECON_DIY': '1', 'ECON_DIY_POOL': f'{root}/data/pool/diy_pool.json',
        'SH_DIY': f'{root}/engine/diy_v3_1_1.json', 'ECON_DIY_TIERS': '5',
        'SH_ENEMY_BUFFS': f'{root}/training/econ/full/enemy_buffs_single20.json',
        'ECON_GEN_RS': f'{root}/models/placement-v0.2.0.genrs', 'ECON_GEN_MODE': 'b', 'ECON_REAL_PICK': 'all',
        'ECON_REAL': '1', 'ECON_REAL_TB_MODE': 'linear', 'ECON_PHI': '0', 'ECON_NOHUNT': '1',
        'ECON_MORPHFEAT': '1', 'ECON_POTENTIAL': '1', 'ECON_CULTIVATE': '6=3,*=0',
        'ECON_NO_ITEM_SELL': '1', 'ECON_OFFER_WAIT': '1', 'ECON_ITEM_DESTROY': '0', 'ECON_OFFER_FEAT': '1', 'ECON_MERGE_FEAT': '1',
        'SH_MAP_FEAT': '1', 'SH_BOSSES': '1', 'SH_ITEM_ROW': '1', 'SH_COCOON_FIX': '1', 'SH_NO_AUTOSELL': '1', 'SH_DEV_FIXES': 'all',
        'SH_OFFER_LOCK': '1', 'SH_LIVE_LAYERS': 'all', 'SH_REAL_FIXES': 'all,-solomove',
        'SH_EQUIP_BAN': 'chess_item_5_06:chess_', 'SH_DETAIL': '1',
    })
    from . import _act3
    _loaded = _act3, root
    return _loaded[0]


class Act3Env:
    """One match: reset / step / save / load. Use the extension's Act3Pool for many."""

    def __init__(self, data):
        self.pool = load(data).Act3Pool(1)
        self._placement_id = None

    def _next(self):
        self._placement_id = None
        batch, done, errors = self.pool.recv()
        if errors:
            raise RuntimeError(errors[0][1])
        if batch and 'placements' in batch:
            request = json.loads(batch['placements'][0][1])
            self._placement_id = request.pop('request_id')
            return {'placement': request}, None
        return (None, json.loads(done[0][1])) if done else (batch, None)

    def register_placement(self, name, leader, normal=None, scorer=None):
        """Load weights once. Pass the registered name to reset(placement=...)."""
        self.pool.register_placement(name, str(leader), str(normal) if normal else None,
                                     str(scorer) if scorer else None)

    def reset(self, seed, band='band_bonus', core=None, start=None, *, placement=None, layouts=None):
        """Choose builtin, external, recorded, a registered name, or the legacy default."""
        self.pool.reset(0, seed, band, core, None if start is None else json.dumps(start),
                        placement, layouts if layouts is None or isinstance(layouts, str) else json.dumps(layouts))
        return self._next()

    def step(self, action):
        """→ (observation, None), or (None, result) when the match has ended."""
        self.pool.act([0], [int(action)])
        return self._next()

    def place(self, plan):
        """Answer an external placement request with [[uid, "row,col", direction], ...]."""
        if self._placement_id is None:
            raise ValueError('no placement request pending')
        self.pool.place([0], [json.dumps(plan)], [self._placement_id])
        return self._next()

    def save(self):
        return self.pool.save(0)

    def load(self, state, start=None):
        self.pool.load(0, state, None if start is None else json.dumps(start))
        return self._next()

    def describe(self):
        state = json.loads(self.pool.describe(0))
        if self._placement_id is not None:
            state.pop('request_id', None)
        return state
