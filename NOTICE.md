# Attribution and resource boundary

Code is GPL-3.0-or-later; see LICENSE. Derived from HarcoChen/ArkGuardRL, whose
retained research originated from LittleDrinks/arknights at
`e00a2d7e44a004052c88d04d4346989ffb553bb3`. The native arkguardrl package was independently
maintained in that project; it does not import the legacy experiments/arknights code.

Stronghold Protocol (https://github.com/sganggs/Stronghold-Protocol) remains an external
clean checkout pinned to `c9d804f470b8d7422ae04eb66faf671cef21ad52` (app0.3.1).
Its GPL code license does not grant redistribution rights to official/derived game
characters, text, datasets, images, music, models or other assets. Consult that
project's NOTICE.md and THIRD-PARTY-NOTICES.md and prepare resources separately.
No such engine files, resource data, weights, trajectories or human demonstrations
are included in this repository. This is an unofficial simulator research framework.

The new native foundations in crates/engine port RNG, virtual scheduling and
deterministic math from Stronghold Protocol commit
41bbca5712ac08394bbc4d5b4e3411c6be1634b6 (app 0.3.3), under GPL-3.0-or-later.
The trigonometric routines retain the upstream fdlibm-based algorithms and
operation order.

crates/act3 is the Rust engine of alpha-ark-cond (https://github.com/jiyideshenke/alpha-ark-cond,
`114b1496a6bec30582670fe92489e7768eb7d221`), a fork of AlphaArk (https://github.com/Archettto/alpha-ark),
GPL-3.0-or-later. Changed here: decisions made outside the engine, resumable round states, chosen
lineups at a round's start, the core bond per match (src/seat.rs, src/env.rs). The game data, tables
and the placement generator's weights (CC BY-NC 4.0, Archettto) it reads are not included.
