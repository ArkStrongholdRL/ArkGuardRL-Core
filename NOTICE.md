# Attribution and resource boundary

Code is GPL-3.0-or-later; see LICENSE. This is an unofficial simulator research framework.

crates/act3 is the Rust engine of alpha-ark-cond (https://github.com/jiyideshenke/alpha-ark-cond,
`114b1496a6bec30582670fe92489e7768eb7d221`), a fork of AlphaArk (https://github.com/Archettto/alpha-ark,
contributor lucy1405). Its rules, data formats and battle simulation are ported from Stronghold Protocol
(https://github.com/sganggs/Stronghold-Protocol). All three are GPL-3.0-or-later. Changed here: decisions
made outside the engine, resumable round states, chosen lineups at a round's start, the core bond per
match (src/seat.rs, src/env.rs).

The code licence grants no rights to official or derived game characters, text, datasets, images, music
or other assets. The game data, tables and the placement generator's weights (CC BY-NC 4.0, Archettto)
the engine reads are not included; prepare them separately.
