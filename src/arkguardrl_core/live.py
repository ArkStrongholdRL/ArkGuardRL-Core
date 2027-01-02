"""AlphaArk decisions for a match played elsewhere, from the state read off the screen (crates/act3/src/live.rs)."""
import json
import os
from pathlib import Path

from . import act3

VERSION = 'act3autochess@V3_1_2'


def resource_paths(root):
    """Resolve a Harness assets/static directory or a Core data bundle for live sessions."""
    root = Path(root)
    slug = VERSION.lower().replace('@', '-')
    if (root / 'alpha-ark').is_dir():
        source, game = root / 'alpha-ark', root / 'data' / slug
    else:
        source, game = root, root / 'data/stronghold-protocol' / slug
    version = json.loads((game / 'config.json').read_bytes())['version']['id']
    if version != VERSION:
        raise ValueError(f'Expected {VERSION} in {game}, got {version}')
    return source, game


def load(source, game_data):
    """The extension with AlphaArk v0.3's live rules. `source` must contain tables for the version in `game_data/config.json`.

    The engine reads its switches once per process, so live decisions and `act3.load` cannot share one.
    """
    source, game_data = Path(source).resolve(strict=True), Path(game_data).resolve(strict=True)
    key = source, game_data
    if act3._loaded:
        if act3._loaded[1] != key:
            raise RuntimeError(f'the engine already runs on {act3._loaded[1]}')
        return act3._loaded[0]
    paths = act3._data_paths(source, live_data=game_data)
    for name in [k for k in os.environ if k.startswith(('SH_', 'ECON_'))]:
        del os.environ[name]
    os.environ.update({
        **paths,
        'ECON_DIY': '1', 'ECON_DIY_TIERS': '5', 'ECON_DIY_POOL': 'all',
        'SH_MAP_FEAT': '1', 'SH_ITEM_ROW': '1', 'ECON_MORPHFEAT': '1', 'ECON_NO_ITEM_SELL': '1', 'ECON_ITEM_DESTROY': '0',
        'ECON_OFFER_WAIT': '1', 'ECON_OFFER_FEAT': '1', 'ECON_MERGE_FEAT': '1', 'ECON_POTENTIAL': '1', 'ECON_CULTIVATE': '6=3,*=0',
    })
    from . import _act3
    act3._loaded = _act3, key
    return _act3


class Placement:
    """A placement network for `LiveEngine.layout` and `evaluate`, run by the caller.

    `vocabulary`: the `tab` object of the generator's bundle, as JSON: the tables its inputs are looked up in. `decode(inputs)`
    gets a dict of arrays (gen.rs Placement::inputs) and returns, for every slot, the index into `tiles` and the facing
    0 to 3 (UP, RIGHT, DOWN, LEFT); `cur_t` and `cur_d` hold those of the pieces that already stand, -1 for the rest.
    """

    def __init__(self, vocabulary, decode):
        from . import _act3
        self._placement = _act3.Act3Placement(vocabulary, decode)


class Formation:
    """A direct layout bundle for `LiveEngine.layout` and `evaluate`, run inside the engine without the GIL."""

    def __init__(self, path):
        from . import _act3
        self._placement = _act3.Act3Formation(str(path))


class LiveEngine:
    """The engine's answers to a state. It runs no network: `inputs` gives what a decision net reads, and `layout` and
    `evaluate` take a `Placement` or a `Formation`.

    `mode`: the match's mode, `mode_single_*` or `mode_multi_*`. Engines of one mode share its data. A call that cannot be
    answered raises RuntimeError.
    """

    def __init__(self, source, game_data, mode='mode_single_20'):
        self._live = load(source, game_data).Act3Live(mode)

    def _ask(self, call, request, *args):
        return json.loads(getattr(self._live, call)(json.dumps(request), *args))

    def session(self, state, *, version, stats=None, opening=False):
        """Start one match. Only set opening before the first action of round one."""
        return LiveSession(self, dict(state=state, stats=stats or {}, version=version, opening=opening))

    def restore_session(self, checkpoint):
        """Restore a session saved with the same mode, schema and game data."""
        return LiveSession(self, dict(save=checkpoint))

    def transaction(self, state, action, *, version, stats=None):
        """Project one buy, sell or free reward from a ScreenState. No input or network is invoked.

        See docs/live.md for the target, counters and the meaning of observe.
        Only fields present in the returned patch may be used, even for a partial result.
        """
        return self._ask('transaction', dict(state=state, action=action, version=version, stats=stats or {}))

    def inputs(self, state, phase, **options):
        """What an economy net reads and the action of each candidate: (arrays, actions). Options are the request fields of live.rs.

        Arrays: tokens `ti` (int) and `tf` (float); candidates `ct`, `cy`, `ca`, `cb`, `ci`, `cd` and `ptr`. A net trained before
        the last columns of `ti` were added reads the first ones.
        """
        arrays, actions = self._live.inputs(json.dumps(dict(options, state=state, phase=phase)))
        return arrays, json.loads(actions)

    def placement(self, state, **options):
        """The placement generator's input for the seat."""
        return self._ask('placement', dict(options, state=state))

    def layout(self, state, placement, fill=False, **options):
        """The layout of the board by `placement`: {plan: [[uid, "row,col", facing]], changed, fallback}.

        Both modes return `summons` to field after `plan` as [id, owner uid, "row,col", facing].
        Only `fill=True` deploys reserves, assigns passive equipment and returns `equips` as [item uid, operator uid] pairs.
        When the generator has no legal layout, `fallback` explains why.

        With a known wave and no rehearsal, adjustPositional=True opts into the least disruptive improvement
        in prep score, keeping operators on high ground there. It does not evaluate combat strength.
        rehearse=(candidates, battles) fights the layouts a `Formation` offers and keeps the best, over every wave that fits
        the preview. seconds=S stops the comparison in time and keeps the best so far. `source` and `gain` tell the choice.
        """
        return self._ask('layout', dict(options, state=state, fill=fill), placement._placement)

    def evaluate(self, state, placement, actions=(), **options):
        """One simulated fight of a normal round, after buying {name: 'buy', slot} and selling {name: 'sell', uid}.

        {loss, leaks, funds, offers, board: [[uid, id, "row,col", facing, [equipment id]]]}: `loss` is the LP lost, `offers` the rewards the
        actions left unchosen. Defaults to `fill=True`. Use `fill=False` to preserve the roster and equipment. The first call in a thread loads the battle data.
        """
        return self._ask('evaluate', dict(options, state=state, actions=list(actions)), placement._placement)

    def benchmark(self, state, placement=None, *, seed=1, battles=1, stats=None, adjust_positional=False):
        """Fight the same solo field on consecutive seeds. Missing metrics have no samples."""
        if type(battles) is not int or battles < 1 or type(seed) is not int or not 1 <= seed <= 2**32 - battles:
            raise ValueError('expected positive battles and a valid u32 seed range')
        request = dict(state=state, stats=stats or {}, adjustPositional=adjust_positional)
        runs = [self._ask('benchmark', dict(request, seed=i), placement._placement if placement else None)
                for i in range(seed, seed + battles)]
        if battles == 1:
            return runs[0]
        samples = {}
        for run in runs:
            for name, value in run['metrics'].items():
                samples.setdefault(name, []).append(value)
        return dict(seed=seed, battles=battles, board=runs[0]['board'],
                    metrics={k: sum(v) / len(v) for k, v in samples.items()},
                    ranges={k: dict(n=len(v), min=min(v), max=max(v)) for k, v in samples.items()})

    def enemy_scale(self, round):
        """Solo HP, movement, ATK and attack speed bonus, or None outside the mode's rounds."""
        return self._live.enemy_scale(round)

    def preview(self, round, kinds, boss=None, bounties=(), factions=(), partial=False):
        """The round's enemies in full, from the kinds a screen names.

        {preview, templateId, distinct, approx, partial, factionFallback}; `preview` is None when nothing fits. With `partial`
        the closest wave is taken when some of its enemies were not shown.
        """
        return self._ask('preview', dict(round=round, kinds=list(kinds), bossId=boss, bounties=list(bounties or ()),
                                         factions=list(factions or ()), allowPartial=partial))

    def kill_chance(self, state, card):
        """The chance that the board as it stands kills a bounty card's enemy."""
        return self._ask('kill_chance', dict(state=state, card=card))

    def weakest(self, state):
        """The operator a full hand gives up at the end of a prep, as in training: its uid, or None."""
        return self._ask('weakest', dict(state=state))

    def squad(self, picks):
        """The records of 自选 operators in their slots and as elites, {id: record}. picks: {slot id: {charId, skillIndex}}."""
        return self._ask('squad', picks)


class LiveSession:
    """A Rust-owned match on the existing LiveEngine. See docs/live.md."""

    def __init__(self, engine, request):
        self._session = engine._live.session(json.dumps(request))

    def _request(self, method, **kwargs):
        return json.loads(self._session.request(json.dumps(dict(method=method, **kwargs))))

    def arrange(self, plan, summons=(), deploy_tiles=None):
        """The moves that turn the board into `layout`'s {plan, summons}, as actions for `issue`, in order.

        {status: 'ok', steps, left}, {status: 'unsolvable', reason} or {status: 'partial', observe}. Nothing is changed.
        """
        extra = {} if deploy_tiles is None else dict(deployTiles=deploy_tiles)
        return self._request('arrange', plan=plan, summons=list(summons), **extra)

    def issue(self, seq, action):
        """Advance Game once for this sequence number."""
        return self._request('issue', seq=seq, action=action)

    def invest_repeat(self, layers):
        """Return the on-gain multiplier for an active investor at known layers."""
        return self._request('invest_repeat', layers=layers)

    def observe(self, frame, state, *, stats=None, round_start=False, rack=None, hand=None, board=None,
                confirm=None):
        """Correct the supplied fields directly. Legacy confirm has no effect."""
        options = {} if stats is None else dict(stats=stats)
        if board is not None:
            board = {f'{k[0]},{k[1]}' if isinstance(k, tuple) else k: v for k, v in board.items()}
        return self._request('observe', frame=frame, state=state, round_start=round_start,
                             rack=rack, hand=hand, board=board, **options)

    def view(self):
        """Return detached state, stats and unknown fields."""
        # Older Harness readers index these keys before submitting observations.
        return dict(self._request('view'), pending=[], pendingAreas=[])

    def save(self):
        """Return a JSON-compatible checkpoint of the current engine."""
        return self._request('save')

    def inputs(self, phase, **options):
        arrays, actions = self._session.inputs(json.dumps(dict(options, phase=phase)))
        return arrays, json.loads(actions)
