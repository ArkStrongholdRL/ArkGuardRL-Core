use crate::data::{version_dir, Data};
use crate::game::{Dir, Game, Holder, Kind, Loc, Phase, Slot, TEMP_SIZE};

fn prep(d: &Data) -> Game<'_> {
    let mut g = Game::new(d, 137);
    g.round = 3;
    g.phase = Phase::Prep;
    g.bond_choice = None;
    g
}

#[test]
fn rejected_buy_keeps_the_last_copy_available_for_a_merge() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let mut g = prep(&d);
    let id = d.cid("chess_char_1_01_a").unwrap();
    for _ in 1..d.merge_count(id) {
        g.acquire_chess(id, "fixture", true, true).unwrap();
    }
    g.shop.slots = vec![Some(Slot {
        kind: Kind::Chess, id, base_price: 1.0, quoted: false, frozen: false, sold: false,
    })];

    let before = (g.uid_seq, g.rng_shop.state(), g.pool.left(id));
    assert_eq!(g.buy(0), Err("NO_FUNDS"));
    assert_eq!((g.uid_seq, g.rng_shop.state(), g.pool.left(id)), before);
    assert_eq!((g.funds, g.rc.buys, g.stats.merges), (0.0, 0, 0));
    assert!(!g.shop.slots[0].as_ref().unwrap().sold);

    g.funds = 1.0;
    g.buy(0).unwrap();
    assert_eq!((g.funds, g.rc.buys, g.stats.merges), (0.0, 1, 1));
    assert!(g.shop.slots[0].as_ref().unwrap().sold);
    assert_eq!(g.count_copies(id), 0);
    assert_eq!(g.hand.iter().flatten().next().unwrap().id, d.golden_chess(id).unwrap());
}

#[test]
fn benching_one_summoner_keeps_its_equipment_and_the_other_owners_stack() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let mut g = prep(&d);
    let id = d.cid("chess_char_3_19_a").unwrap(); // Roberta
    let token = d.econ().placeable_tokens(id)[0].0;
    let a = g.new_piece(Kind::Chess, id);
    let b = g.new_piece(Kind::Chess, id);
    let item = g.new_piece(Kind::Item, d.iid("chess_item_1_01_e_a").unwrap());
    let (first, second, equipment) = (a.uid, b.uid, item.uid);
    g.hand[0] = Some(a);
    g.hand[1] = Some(b);
    g.put_temp(0, item);
    g.deploy_map = Some(vec![((10, 4), true), ((10, 5), true)]);
    g.equip(equipment, first).unwrap();
    g.move_to_board(first, 10, 4, Dir::Right).unwrap();
    g.move_to_board(second, 10, 5, Dir::Left).unwrap();
    let equipped = |holder| Some(Loc::Equipped { holder, idx: 0 });
    assert_eq!(g.find(equipment), equipped(Holder::Board((10, 4))));
    let first_stack = g.summon_stack(first, token).unwrap();
    let second_stack = g.summon_stack(second, token).unwrap();

    g.move_to_hand(first, 0).unwrap();
    assert_eq!(g.find(equipment), equipped(Holder::Hand(0)));
    assert_eq!(g.find(first_stack), None);
    assert_eq!(g.summon_stack(second, token), Some(second_stack));
}

#[test]
fn cancelling_ready_expires_overflow_but_not_the_equipment_row() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let mut g = prep(&d);
    let item = g.new_piece(Kind::Item, d.iid("chess_item_1_01_e_a").unwrap());
    let overflow = g.new_piece(Kind::Chess, d.cid("chess_char_1_01_a").unwrap());
    let (permanent, queued) = (item.uid, overflow.uid);
    g.put_temp(0, item);
    g.set_ready(true).unwrap();
    g.put_temp(TEMP_SIZE, overflow);
    g.resolve_stash();
    assert_eq!(g.temp_pieces(), vec![queued]);

    g.set_ready(false).unwrap();
    g.resolve_stash();
    assert_eq!(g.find(queued), None);
    assert_eq!(g.find(permanent), Some(Loc::Temp(0)));
    assert_eq!(g.temp_due(permanent), f64::INFINITY);
}

#[test]
fn a_platform_takes_operators_but_no_summon() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let stage = "act3autochess_m03";
    let off = crate::board::no_summon(&d, Some(stage), "normal");
    assert!(!off.is_empty());
    let mut g = prep(&d);
    g.stage_id = Some(stage.into());
    let map = g.deploy_map_now();
    assert!(off.iter().all(|k| map.contains(&(*k, false))));
    let owner = g.new_piece(Kind::Chess, d.cid("chess_char_4_05_a").unwrap()); // Weedy, whose cannon stands on any tile
    let uid = owner.uid;
    g.hand[0] = Some(owner);
    let (at, _) = *map.iter().find(|x| !off.contains(&x.0)).unwrap();
    g.move_to_board(uid, at.0, at.1, Dir::Right).unwrap();
    let token = d.econ().placeable_tokens(d.cid("chess_char_4_05_a").unwrap())[0].0;
    let cannon = g.summon_stack(uid, token).unwrap();
    for k in &off {
        assert!(g.move_to_board(cannon, k.0, k.1, Dir::Right).is_err());
    }
    let open = map.iter().find(|x| !off.contains(&x.0) && x.0 != at).unwrap().0;
    g.move_to_board(cannon, open.0, open.1, Dir::Right).unwrap();
    g.move_to_board(uid, off[0].0, off[0].1, Dir::Right).unwrap();
}

#[test]
fn merged_elite_takes_the_highest_row_then_the_highest_column() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let id = d.cid("chess_char_1_01_a").unwrap();
    for (a, b, want) in [((10, 5), (9, 3), (10, 5)), ((9, 5), (10, 4), (10, 4)), ((9, 4), (10, 4), (10, 4)), ((9, 4), (9, 5), (9, 5))] {
        for tiles in [[a, b], [b, a]] {
            let mut g = prep(&d);
            g.stage_id = Some("act3autochess_m02".into());
            for k in tiles {
                let mut p = g.new_piece(Kind::Chess, id);
                p.dir = Some(if k == want { Dir::Up } else { Dir::Down });
                assert!(g.legal(&p, k.0, k.1, None), "{k:?} takes the operator");
                g.board.set(k, p);
            }
            let elite = g.acquire_chess(id, "fixture", true, true).unwrap();
            assert_eq!(g.find(elite), Some(Loc::Board(want)));
            assert_eq!(g.piece(elite).unwrap().dir, Some(Dir::Up));
            assert_eq!(g.board.v.len(), 1);
        }
    }
}
