//! Marginal value of directional preparation traits. No draws or changes to the seat.
use std::collections::HashMap;
use crate::bonds::piece_bonds;
use crate::data::{BId, Data, Garrison};
use crate::effects::{bnum, layers::{Amount, Layer, Method}};
use crate::ev::Hook;
use crate::game::{Dir, Game, Key, Kind, Piece, Plan};

const COPY: &str = "SERVER_FRONT_SAME_EFFECT_PREP_FIN";

fn traits<'a>(d: &'a Data, p: &Piece) -> impl Iterator<Item = &'a Garrison> {
    d.ch(p.id).garrisons.iter().filter_map(|id| d.garrison(id))
}

#[cfg(feature = "legacy-tools")]
pub(crate) fn directional(g: &Game, uid: u32) -> bool {
    g.piece(uid).is_some_and(|p| traits(g.d, p).any(|h| row_dependent(h) || !offsets(g, h).is_empty()))
}

#[cfg(feature = "legacy-tools")]
pub(crate) fn next_trigger(h: &Garrison) -> bool {
    // The hook is firing now, not at the end of the preceding round.
    h.hook == Some(Hook::PrepStart) && (row_dependent(h)
        || matches!(h.layer, Some(Layer::Position { .. }))
        || gain_ray(h).is_some())
}

fn gain_ray(h: &Garrison) -> Option<i32> {
    let s = &h.raw["bbStr"];
    if !matches!(s["event"].as_str().unwrap_or(""), "" | "SERVER_GAIN") { return None; }
    match h.effect_key.as_str() {
        "SERVER_TRIGGER_ANOTHER" if s["scope"] == "front" => Some(1),
        "SERVER_TRIGGER_FRONT_COUNT" => Some(bnum(h.bb.get("count"), 1.).min(8.) as i32),
        _ => None,
    }
}

fn row_dependent(h: &Garrison) -> bool {
    h.same_row.is_some() || matches!(h.layer, Some(Layer::Scaled { method: Method::SameRow, .. }))
}

fn pays_this_layout(g: &Game, h: &Garrison) -> bool {
    h.hook == Some(Hook::PrepEnd) || (h.hook == Some(Hook::PrepStart) && g.d.supports_round(g.round + 1))
}

// Signed offsets, including the whole ray for a multi-tile trigger.
fn offsets(g: &Game, h: &Garrison) -> std::ops::RangeInclusive<i32> {
    if !pays_this_layout(g, h) { return 1..=0; }
    if h.hook == Some(Hook::PrepStart) {
        if let Some(n) = gain_ray(h) { return 1..=n; }
    }
    match (h.hook, h.effect_key.as_str()) {
        (Some(Hook::PrepEnd), COPY) => 1..=1,
        (Some(Hook::PrepStart | Hook::PrepEnd), _) => match h.layer {
            Some(Layer::Position { offset, .. }) => offset..=offset,
            _ => 1..=0,
        },
        _ => 1..=0,
    }
}

fn step(k: Key, dir: Dir, n: i32) -> Key {
    let (r, c) = dir.vec();
    (k.0 + r * n, k.1 + c * n)
}

#[derive(Clone, Copy)]
struct Unit<'a> { p: &'a Piece, k: Key, dir: Dir }

fn front<'a>(at: &[Unit<'a>], x: Unit, n: i32) -> Option<Unit<'a>> {
    let k = step(x.k, x.dir, n);
    at.iter().find(|t| t.k == k && t.p.uid != x.p.uid).copied()
}

// A copy runs as the copier, including its own bonds, row, facing and sale price.
fn value(g: &Game, at: &[Unit], x: Unit, h: &Garrison, source: &Piece, upgrades: &mut HashMap<String, i64>) -> f64 {
    let d = g.d;
    let weight = |b: BId| if d.no_layers(b) { 0. } else if g.bond_active(b) { 1. }
        else if h.require_active { 0. } else { 0.5 };
    let active = |p: &Piece| piece_bonds(d, p).into_iter().filter(|&b| g.bond_active(b) && !d.no_layers(b)).count() as f64;
    let row = || at.iter().filter(|t| t.k.0 == x.k.0).count() as f64;
    if h.same_row.is_some_and(|min| row() < min) { return 0.; }
    if let Some(layer) = &h.layer {
        return match layer {
            Layer::Own(n) => piece_bonds(d, x.p).into_iter().map(weight).sum::<f64>() * n,
            Layer::Listed { bonds, count } => bonds.iter().filter(|b| !traits(d, x.p).any(|other|
                other.multiple_bonds.contains(b) && other.id != h.id && other.desc == h.desc && other.source_event == h.source_event))
                .filter_map(|b| d.bid(b)).map(weight).sum::<f64>() * count,
            Layer::Position { offset, amount } => std::iter::once(x).chain(front(at, x, *offset)).map(|t| {
                active(t.p) * match amount { Amount::Fixed(n) => *n, Amount::SellPrice(m) => g.sell_price_of(t.p) * m }
            }).sum(),
            Layer::Scaled { bonds, method, multi, max } => bonds.iter().filter_map(|b| d.bid(b)).map(|b| {
                let n = match method {
                    Method::ShopLevel => g.shop.level as f64,
                    Method::Gained => g.rc.gained_chess as f64,
                    Method::Hand => g.hand.iter().flatten().filter(|p| p.kind == Kind::Chess).count() as f64,
                    Method::SameRow => row(),
                    Method::DistinctTiers if crate::livefix::on(crate::livefix::DIFFLV) =>
                        bonds.first().and_then(|id| d.bid(id)).map_or(0., |id| g.distinct_tiers(id)),
                    Method::DistinctTiers => g.distinct_tiers(b),
                    Method::Unknown => 0.,
                };
                weight(b) * (n * multi).min(max.unwrap_or(f64::INFINITY))
            }).sum(),
        };
    }
    let s = &h.raw["bbStr"];
    let num = |key: &str, default| bnum(h.bb.get(key), default);
    let count = num("count", 1.);
    let listed = || s["bond"].as_str().unwrap_or("").split(',').filter_map(|b| d.bid(b.trim())).map(weight).sum::<f64>();
    let cap = |n: f64| n.min(num("max", f64::INFINITY));
    match h.effect_key.as_str() {
        "SERVER_ADD_BOND_UPGRADE_LAYER" | "SERVER_GAIN_FREE_REFRESH_UPGRADE_COUNT" => {
            let key = g.upgrade_key(h, source);
            let n = g.upgrade_reward(h, &key, upgrades.get(&key).copied().unwrap_or(0));
            *upgrades.entry(key).or_default() += 1;
            if h.effect_key == "SERVER_ADD_BOND_UPGRADE_LAYER" { listed() * n } else { 4. * n }
        }
        "SERVER_GAIN_FREE_REFRESH_COUNT" => 4. * count,
        "SERVER_GAIN_EQUIP" => s["chess"].as_str().and_then(|id| d.iid(id)).and_then(|i| d.it(i).tier).unwrap_or(0) as f64 * count,
        "SERVER_ONCE_GOLD" if d.supports_round(g.round + 1) => count,
        "SERVER_SELF_SELL_PRICE_DELTA" => {
            let (cur, _, next) = g.sell_price_change(h, x.p);
            next - cur
        }
        "SERVER_MOST_BOND" | "SERVER_POOL_EQUIP" | "SERVER_POOL_CHAR" | "SERVER_GAIN_RANDOM_EQUIP" | "SERVER_GAIN_SPECIAL_REFRESH_BOND_CHAR" => 2. * count,
        "SERVER_ADD_REFRESH_CNT_MULTIPLIER_BOND_LAYER" => {
            let n = g.rc.refreshes as f64 * num("multiplier", 0.);
            let max = num("max_layer", 0.);
            listed() * if max > 0. { n.min(max) } else { n }
        }
        "SERVER_ADD_BOND_ROUND_COIN_COST" => listed() * cap((crate::jsmath::to_i32(g.rc.spent) as f64 / count.max(1.)).floor() * num("layer", 0.)),
        "SERVER_ADD_BOND_BOARD_SELL_PRICE" => listed() * cap(at.iter().map(|t| g.sell_price_of(t.p)).sum::<f64>() * num("multi", 1.)),
        "SERVER_ADD_BOND_BOARD_EQUIP_CHAR" => listed() * count * at.iter().filter(|t| !t.p.items.is_empty()).count() as f64,
        "SERVER_ADD_BOND_IN_HAND" => count * g.hand.iter().flatten().filter(|p| p.kind == Kind::Chess).map(active).sum::<f64>(),
        "SERVER_ADD_BOND_ACTIVATED_MOST_LAYER" if d.bond_ids.iter().any(|&b| g.bond_active(b) && !d.no_layers(b)) => count,
        _ => 0.,
    }
}

pub fn prep_positional(g: &Game, plan: &Plan) -> f64 {
    phases(g, plan).iter().sum()
}

pub(crate) fn phases(g: &Game, plan: &Plan) -> [f64; 2] {
    let at: Vec<_> = plan.iter().filter_map(|&(uid, k, dir)| {
        let p = g.board.v.iter().find(|(_, p)| p.uid == uid && p.kind == Kind::Chess)?;
        Some(Unit { p: &p.1, k, dir })
    }).collect();
    let mut upgrades = HashMap::new();
    let mut total = [0.; 2];
    for &x in &at {
        for h in traits(g.d, x.p) {
            // Classification belongs to the trigger, not the copied effect.
            let phase = usize::from(h.hook == Some(Hook::PrepStart));
            if row_dependent(h) || matches!(h.layer, Some(Layer::Position { .. })) {
                if pays_this_layout(g, h) { total[phase] += value(g, &at, x, h, x.p, &mut upgrades); }
                continue;
            }
            for n in offsets(g, h) {
                let Some(mut t) = front(&at, x, n) else { continue };
                let event = match h.effect_key.as_str() {
                    COPY => {
                        for _ in 0..8 {
                            let mut gs = traits(g.d, t.p).filter(|a| a.source_event == Some(Hook::PrepEnd)).peekable();
                            if gs.peek().is_none() || !gs.all(|a| a.effect_key == COPY) { break; }
                            let Some(next) = front(&at, t, 1) else { break };
                            t = next;
                        }
                        Hook::PrepEnd
                    }
                    _ => Hook::Gain,
                };
                if t.p.uid == x.p.uid { continue; }
                let (actor, times) = if event == Hook::Gain { (t, g.invest_repeat()) } else { (x, 1) };
                for a in traits(g.d, t.p).filter(|a| a.source_event == Some(event) && a.hook == Some(event)) {
                    for _ in 0..times { total[phase] += value(g, &at, actor, a, t.p, &mut upgrades); }
                }
            }
        }
    }
    total
}

// Keep the best improvement and, when cheaper, a less disruptive alternative.
// Stable ordering breaks ties without consuming the seat's RNG.
pub(crate) fn adjustments(g: &Game, base: &Plan, tiles: Option<&[Key]>) -> Vec<Plan> {
    candidates(g, base, tiles, false)
}

pub(crate) fn direct(g: &Game, base: &Plan, tiles: Option<&[Key]>) -> Option<Plan> {
    candidates(g, base, tiles, true).pop()
}

pub(super) fn candidates(g: &Game, base: &Plan, tiles: Option<&[Key]>, keep_high: bool) -> Vec<Plan> {
    if tiles.is_some_and(|ts| base.iter().any(|&(u, k, _)| !ts.contains(&k)
        && !g.board.get(k).is_some_and(|p| p.uid == u))) { return vec![]; }
    let before = prep_positional(g, base);
    let chess = |uid| g.board.v.iter().map(|x| &x.1).find(|p| p.uid == uid && p.kind == Kind::Chess);
    let mut ranked = vec![];
    let map = std::cell::LazyCell::new(|| g.clone().deploy_map_now());
    let legal = |i: usize, k: Key| tiles.is_none_or(|ts| ts.contains(&k))
        && !(keep_high && map.contains(&(base[i].1, false)) && map.contains(&(k, true)))
        && chess(base[i].0).is_some_and(|p| g.legal_on_map(&map, p, k.0, k.1, None));
    let mut offer = |i: usize, dir: Dir, j: usize, to: Key, cost: u8| {
        let from = base[j].1;
        if from != to && !legal(j, to) { return; }
        let mut plan = base.clone();
        plan[i].2 = dir;
        if from != to {
            if let Some(k) = base.iter().position(|t| t.1 == to) {
                if !legal(k, from) { return; }
                plan[k].1 = from;
            }
            plan[j].1 = to;
        }
        let score = prep_positional(g, &plan);
        if score > before { ranked.push((score, cost, plan)); }
    };
    for (i, &(uid, k, facing)) in base.iter().enumerate() {
        let Some(p) = chess(uid) else { continue };
        for h in traits(g.d, p) {
            let ray = offsets(g, h);
            if ray.is_empty() { continue; }
            for dir in [Dir::Up, Dir::Right, Dir::Down, Dir::Left] {
                if dir != facing { offer(i, dir, i, k, 1); }
                for n in ray.clone() {
                    for (j, &(other, target, _)) in base.iter().enumerate() {
                        if i == j { continue; }
                        let Some(q) = chess(other) else { continue };
                        let relevant = match h.effect_key.as_str() {
                            COPY => g.has_event(q.id, "SERVER_PREP_FIN"),
                            "SERVER_TRIGGER_ANOTHER" | "SERVER_TRIGGER_FRONT_COUNT" => g.has_event(q.id, "SERVER_GAIN"),
                            _ => true,
                        };
                        if !relevant || step(k, dir, n) == target { continue; }
                        offer(i, dir, j, step(k, dir, n), if dir == facing { 2 } else { 4 });
                        offer(i, dir, i, step(target, dir, -n), if dir == facing { 3 } else { 4 });
                    }
                }
            }
        }
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut best = vec![];
    let mut cost = 5;
    for (_, c, plan) in ranked {
        if c >= cost { continue; }
        // Operator-only providers omit standing summons. Check them in place too:
        // apply would otherwise interpret missing rows as a request to recall them.
        let mut check = plan.clone();
        if plan.iter().all(|x| chess(x.0).is_some()) {
            check.extend(g.board.v.iter().filter(|(_, p)| p.kind == Kind::Token)
                .map(|(k, p)| (p.uid, *k, p.dir.unwrap_or(Dir::Right))));
        }
        if super::apply(&mut g.clone(), &check).is_err() { continue; }
        if best.len() == 2 { best.pop(); }
        best.push(plan);
        cost = c;
        if cost == 1 { break; }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::BondState;
    use crate::placement::plan::{board_plan, gen_check, plan_out};

    fn place(g: &mut Game, id: &str, k: Key, melee: bool) -> u32 {
        g.phase = crate::game::Phase::Prep;
        let mut p = g.new_piece(Kind::Chess, g.d.cid(id).unwrap());
        p.dir = Some(Dir::Right);
        let uid = p.uid;
        g.board.set(k, p);
        g.deploy_map.get_or_insert_default().push((k, melee));
        uid
    }

    fn activate(g: &mut Game, bond: &str) {
        g.bonds[g.d.bid(bond).unwrap() as usize] = Some(BondState { active: true, tier: 1, ..Default::default() });
    }

    #[test]
    fn upgrade_counts_span_triggerers_and_tiles_but_not_plans() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        g.round = 10;
        g.shop.level = 6;
        g.deploy_map = Some(vec![]);
        place(&mut g, "chess_char_5_12_a", (10, 4), false);
        place(&mut g, "chess_char_2_08_a", (11, 4), false);
        place(&mut g, "chess_char_5_12_a", (12, 4), false);
        place(&mut g, "chess_char_2_24_a", (12, 5), false);
        activate(&mut g, "yanShip");
        let key = "garrison:upgrade:chess_char_2_08_a:SERVER_GAIN_FREE_REFRESH_UPGRADE_COUNT";
        g.set_counter(key, 1.);
        let mut base = board_plan(&g);
        base[0].2 = Dir::Up;
        base[2].2 = Dir::Down;
        let mut turn = base.clone();
        turn[2].2 = Dir::Right;
        assert_eq!(prep_positional(&g, &base), 12.);
        assert_eq!(prep_positional(&g, &turn), 10.);
        assert!(!adjustments(&g, &base, None).contains(&turn));

        let mut elite = Game::new(&d, 137);
        elite.round = 10;
        elite.set_counter(key, 1.);
        place(&mut elite, "chess_char_5_12_b", (10, 4), false);
        place(&mut elite, "chess_char_2_08_a", (10, 5), false);
        place(&mut elite, "chess_char_2_08_a", (10, 6), false);
        assert_eq!(prep_positional(&elite, &board_plan(&elite)), 12.);
        assert_eq!((g.counter(key), elite.counter(key)), (1., 1.));
    }

    #[test]
    fn row_rewards_count_members_and_expire_at_the_correct_prep() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        g.round = 14;
        place(&mut g, "chess_char_3_19_a", (10, 3), true);
        place(&mut g, "chess_char_5_09_a", (10, 4), true);
        place(&mut g, "chess_char_6_15_a", (10, 5), true);
        activate(&mut g, "steadShip");
        activate(&mut g, "deputShip");
        let base = board_plan(&g);
        assert_eq!(prep_positional(&g, &base), 12. + 2. + 2.);
        let mut split = base.clone();
        split[2].1 = (9, 5);
        assert_eq!(prep_positional(&g, &split), 8.);
        g.round = 15;
        assert_eq!(prep_positional(&g, &base), 12.);
    }

    #[test]
    fn copied_economy_uses_the_recipients_sale_cap_and_next_round() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        g.round = 14;
        place(&mut g, "chess_char_5_17_a", (10, 3), true);
        place(&mut g, "chess_char_2_16_a", (10, 4), true);
        let plan = board_plan(&g);
        assert_eq!(prep_positional(&g, &plan), 1.);
        g.board.get_mut((10, 3)).unwrap().meta.insert("sellPrice".into(), 3.into());
        assert_eq!(prep_positional(&g, &plan), 0.);
        g.board.get_mut((10, 4)).unwrap().id = d.cid("chess_char_5_19_a").unwrap();
        assert_eq!(prep_positional(&g, &plan), 1.);
        g.round = 15;
        assert_eq!(prep_positional(&g, &plan), 0.);
    }

    #[test]
    fn direct_prefers_turning_and_keeps_high_ground() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        g.round = 10;
        g.deploy_map = Some(vec![((10, 5), true)]);
        place(&mut g, "chess_char_5_12_a", (10, 4), false);
        place(&mut g, "chess_char_1_18_a", (9, 4), true);
        place(&mut g, "chess_char_3_13_a", (11, 7), true);
        activate(&mut g, "siracusaShip");
        let base = board_plan(&g);
        let mut turn = base.clone();
        turn[0].2 = Dir::Down;
        assert_eq!(direct(&g, &base, None), Some(turn.clone()));
        assert!(prep_positional(&g, &adjustments(&g, &base, None)[0]) > prep_positional(&g, &turn));

        let mut copy = Game::new(&d, 137);
        copy.deploy_map = Some(vec![((10, 5), true)]);
        place(&mut copy, "chess_char_5_17_a", (10, 4), true);
        place(&mut copy, "chess_char_4_17_a", (11, 7), false);
        activate(&mut copy, "swiftShip");
        let base = board_plan(&copy);
        assert!(!adjustments(&copy, &base, None).is_empty());
        assert!(direct(&copy, &base, None).is_none());
    }

    #[test]
    fn gain_prefers_all_bonds_and_stops_after_last_prep() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        g.round = 14;
        g.deploy_map = Some(vec![]);
        place(&mut g, "chess_char_5_12_a", (10, 4), false);
        place(&mut g, "chess_char_1_18_a", (10, 5), true);
        place(&mut g, "chess_char_3_13_a", (9, 4), true);
        activate(&mut g, "siracusaShip");
        let base = board_plan(&g);
        assert_eq!(prep_positional(&g, &base), 3.);
        let mut turn = base.clone();
        turn[0].2 = Dir::Down;
        assert_eq!(prep_positional(&g, &turn), 9.);
        assert_eq!(adjustments(&g, &base, None)[0], turn);
        activate(&mut g, "swiftShip");
        assert_eq!(prep_positional(&g, &turn), 12.);
        activate(&mut g, "investShip");
        assert_eq!(prep_positional(&g, &turn), 24.);
        g.round = 15;
        assert_eq!(prep_positional(&g, &turn), 0.);
        assert!(adjustments(&g, &base, None).is_empty());
    }

    #[test]
    fn gain_includes_equipped_bonds_refresh_upgrades_and_fixed_items() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        place(&mut g, "chess_char_5_12_a", (10, 4), false);
        place(&mut g, "chess_char_3_13_a", (10, 5), true);
        let plan = board_plan(&g);
        for id in ["chess_item_6_03_e_a", "chess_item_1_01_e_a"] {
            let item = g.new_piece(Kind::Item, d.iid(id).unwrap());
            g.board.get_mut((10, 5)).unwrap().items.push(item);
        }
        activate(&mut g, "victoriaShip");
        assert_eq!(prep_positional(&g, &plan), 12.);
        g.board.get_mut((10, 5)).unwrap().id = d.cid("chess_char_3_02_a").unwrap();
        assert_eq!(prep_positional(&g, &plan), 3.);
        g.board.get_mut((10, 5)).unwrap().id = d.cid("chess_char_2_08_a").unwrap();
        g.set_counter("garrison:upgrade:chess_char_2_08_a:SERVER_GAIN_FREE_REFRESH_UPGRADE_COUNT", 1.);
        activate(&mut g, "investShip");
        assert_eq!(prep_positional(&g, &plan), 4. + 8.);
    }

    #[test]
    fn elite_gain_visits_both_tiles_even_across_a_gap() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        place(&mut g, "chess_char_5_12_b", (10, 4), false);
        place(&mut g, "chess_char_1_18_a", (10, 5), true);
        place(&mut g, "chess_char_3_13_a", (10, 6), true);
        activate(&mut g, "siracusaShip");
        activate(&mut g, "swiftShip");
        let mut plan = board_plan(&g);
        assert_eq!(prep_positional(&g, &plan), 15.);
        plan[1].1 = (10, 7);
        assert_eq!(prep_positional(&g, &plan), 12.);
    }

    #[test]
    fn copy_crosses_terrain_and_follows_each_copiers_facing() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        for (round, id, n) in [(14, "chess_char_4_17_a", 12.), (15, "chess_char_4_17_b", 24.)] {
            let mut g = Game::new(&d, 137);
            g.round = round;
            g.deploy_map = Some(vec![]);
            let inner = place(&mut g, "chess_char_5_17_a", (10, 4), true);
            place(&mut g, id, (11, 4), false);
            place(&mut g, "chess_char_3_13_a", (9, 6), true);
            g.recompute();
            let turn = &adjustments(&g, &board_plan(&g), None)[0];
            assert_eq!(turn[0].2, Dir::Up);
            assert_eq!(prep_positional(&g, turn), n);
            g.board.get_mut((10, 4)).unwrap().dir = Some(Dir::Up);
            let outer = place(&mut g, "chess_char_5_17_a", (10, 3), true);
            let mut chain = board_plan(&g);
            assert_eq!(prep_positional(&g, &chain), n * 2.);
            chain[0].2 = Dir::Left;
            assert_eq!(prep_positional(&g, &chain), 0.);
            for uid in [inner, outer] { g.trigger_garrisons(uid, "SERVER_PREP_FIN", None); }
            assert_eq!(g.layers_of(d.bid("swiftShip").unwrap()), n * 2.);
        }
    }

    #[test]
    fn adjustments_respect_deploy_tiles_and_the_wolfs_owner_range() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        g.deploy_map = Some(vec![((9, 6), true), ((10, 7), true)]);
        place(&mut g, "chess_char_5_17_a", (10, 3), true);
        let owner = place(&mut g, "chess_char_3_14_a", (10, 4), false);
        place(&mut g, "chess_char_4_17_a", (10, 8), false);
        let mut wolf = g.new_piece(Kind::Token, d.token_ix["token_10028_vigil_wolf"]);
        wolf.owner_uid = Some(owner);
        g.board.set((9, 6), wolf);
        activate(&mut g, "swiftShip");
        let base = board_plan(&g);
        let mut swap = base.clone();
        swap[1].1 = (10, 8);
        swap[2].1 = (10, 4);
        let check = |p: &Plan| gen_check(&mut g.clone(), plan_out(p).as_array().unwrap());
        assert_eq!(check(&base), None);
        assert!(check(&swap).unwrap().contains("summon"));
        assert!(adjustments(&g, &base, Some(&[(10, 4), (10, 8)])).is_empty());
        let operators = base[..3].to_vec();
        assert!(adjustments(&g, &operators, Some(&[(10, 4), (10, 8)])).is_empty());
        let offers = adjustments(&g, &base, Some(&[(10, 7)]));
        assert_eq!(offers[0][0].1, (10, 7));
        for p in offers {
            assert_eq!(check(&p), None);
            assert_eq!(prep_positional(&g, &p), 12.);
        }
    }
}
