"""AlphaArk decisions for a match played elsewhere, from the state read off the screen (crates/act3/src/live.rs)."""
import json
import os
from pathlib import Path

from . import act3

VERSION = 'act3autochess@V3_1_1'


def load(source, game_data):
    """The extension with AlphaArk v0.3's live rules. `source` is an alpha-ark checkout, `game_data` the V3_1_1 data directory.

    The engine reads its switches once per process, so live decisions and `act3.load` cannot share one.
    """
    source, game_data = Path(source).resolve(strict=True), Path(game_data).resolve(strict=True)
    key = source, game_data
    if act3._loaded:
        if act3._loaded[1] != key:
            raise RuntimeError(f'the engine already runs on {act3._loaded[1]}')
        return act3._loaded[0]
    for name in [k for k in os.environ if k.startswith(('SH_', 'ECON_'))]:
        del os.environ[name]
    econ = source / 'training/econ'
    os.environ.update({
        'ECON_VERSION': VERSION, 'SH_DATA_DIR': str(game_data), 'SH_ECON_DIR': str(econ),
        'SH_TABLES': str(source / 'engine/tables_v3_1_1.json'),
        'SH_LOADOUT': str(econ / 'versions/v3_1_1/loadout.json'),
        'ECON_DIY': '1', 'ECON_DIY_TIERS': '5', 'ECON_DIY_POOL': 'all',
        'SH_DIY': str(source / 'engine/diy_v3_1_1_all.json'),
        'SH_MAP_FEAT': '1', 'SH_ITEM_ROW': '1', 'ECON_MORPHFEAT': '1', 'ECON_NO_ITEM_SELL': '1', 'ECON_ITEM_DESTROY': '0',
        'ECON_OFFER_WAIT': '1', 'ECON_OFFER_FEAT': '1', 'ECON_MERGE_FEAT': '1', 'ECON_POTENTIAL': '1', 'ECON_CULTIVATE': '6=3,*=0',
    })
    from . import _act3
    act3._loaded = _act3, key
    return _act3


class LiveEngine:
    """`net`: an exported attention economy net, for `decide`. `generator`: a placement generator bundle (.genrs), for `layout`.

    `mode`: the match's mode, `mode_single_*` or `mode_multi_*`. Engines of one mode share its data.
    """

    def __init__(self, source, game_data, net=None, generator=None, mode='mode_single_20'):
        self._live = load(source, game_data).Act3Live(*(None if p is None else str(p) for p in (net, generator)), mode)

    def decide(self, state, phase, **options):
        """The net's choice: {value, probability, count, action}. Options are the request fields of live.rs."""
        return json.loads(self._live.decide(json.dumps(dict(options, state=state, phase=phase))))

    def placement(self, state, **options):
        """The placement generator's input for the seat."""
        return json.loads(self._live.placement(json.dumps(dict(options, state=state))))

    def layout(self, state, **options):
        """The generator's layout of the board: {plan: [[uid, "row,col", facing]], changed, fallback}.

        Without a legal layout `plan` is the board as it stands and `fallback` says why.
        """
        return json.loads(self._live.layout(json.dumps(dict(options, state=state))))
