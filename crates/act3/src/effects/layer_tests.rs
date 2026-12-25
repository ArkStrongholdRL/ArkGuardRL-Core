use crate::data::{version_dir, Data, Garrison};
use crate::game::{Dir, Game, Key, Kind};

fn place(g: &mut Game, id: &str, at: Key) -> u32 {
    let mut piece = g.new_piece(Kind::Chess, g.d.cid(id).unwrap());
    piece.dir = Some(Dir::Right);
    let uid = piece.uid;
    g.board.set(at, piece);
    uid
}

#[test]
fn layer_garrisons_respect_targets_activity_and_caps() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 137);
    let rendong = place(&mut g, "chess_char_3_13_a", (10, 4));
    let qingzhi = place(&mut g, "chess_char_3_26_a", (10, 5));
    let qiubai = place(&mut g, "chess_char_4_23_a", (9, 4));
    let fengxu = place(&mut g, "chess_char_3_06_a", (9, 5));
    place(&mut g, "chess_char_5_05_a", (9, 6)); // 黍 activates Yan with 仇白 and 风絮.
    g.recompute();

    let layers = |g: &Game, id| g.layers_of(d.bid(id).unwrap());
    g.trigger_garrisons(qiubai, "SERVER_GAIN", None);
    assert_eq!(layers(&g, "yanShip"), 6.0);
    assert_eq!(layers(&g, "skillfulShip"), 6.0);
    g.trigger_garrisons(rendong, "SERVER_GAIN", None);
    assert_eq!(layers(&g, "siracusaShip"), 6.0);
    assert_eq!(layers(&g, "swiftShip"), 6.0);

    // 青枳 and the operator behind her both have Swift. Siracusa is inactive.
    g.trigger_garrisons(qingzhi, "SERVER_PREP_START", None);
    assert_eq!(layers(&g, "swiftShip"), 12.0);
    assert_eq!(layers(&g, "siracusaShip"), 6.0);

    g.rc.gained_chess = 10;
    g.trigger_garrisons(fengxu, "SERVER_PREP_FIN", None);
    assert_eq!(layers(&g, "yanShip"), 6.0 + 16.0);
    assert_eq!(layers(&g, "docShip"), 0.0);
}

#[test]
fn copied_layer_checks_the_row_except_for_the_prep_start_copy_pair() {
    let mut d = Data::load(&version_dir(), "mode_single_20");
    // Give Gladiia's three-in-a-row trigger an observable layer payout.
    let mut row = d.garrison("garrison_61_a").unwrap().raw.clone();
    row["effectKey"] = "SERVER_ADD_BOND".into();
    row["bbStr"]["bond"] = "yanShip".into();
    let slot = d.garrison_ix["garrison_61_a"] as usize;
    d.garrisons[slot] = Garrison::load("garrison_61_a", &row);
    let recipient = d.cid("chess_char_3_13_a").unwrap();
    d.chess[recipient as usize].char_id = Some("char_128_plosis".into());

    let mut g = Game::new(&d, 137);
    let source = place(&mut g, "chess_char_5_09_a", (10, 4));
    let other = place(&mut g, "chess_char_4_23_a", (9, 4));
    let special = place(&mut g, "chess_char_3_13_a", (9, 5));
    let yan = d.bid("yanShip").unwrap();
    g.trigger_garrisons(source, "SERVER_PREP_START", Some(other));
    assert_eq!(g.layers_of(yan), 0.);
    g.trigger_garrisons(source, "SERVER_PREP_START", Some(special));
    assert_eq!(g.layers_of(yan), 1.);
}

#[test]
fn copied_layers_skip_only_bonds_covered_by_the_recipient_sibling() {
    let mut d = Data::load(&version_dir(), "mode_single_20");
    let mut sibling = d.garrison("garrison_37_a").unwrap().raw.clone();
    sibling["effectType"] = "SERVER_ADD_MULTIPLE_BOND".into();
    sibling["bbStr"]["bond"] = "yanShip".into();
    let slot = d.garrison_ix["garrison_239_a"] as usize;
    d.garrisons[slot] = Garrison::load("garrison_239_a", &sibling);

    let mut g = Game::new(&d, 137);
    let source = place(&mut g, "chess_char_4_23_a", (10, 4));
    let recipient = place(&mut g, "chess_char_3_13_a", (10, 5));
    g.trigger_garrisons(source, "SERVER_GAIN", Some(recipient));
    assert_eq!(g.layers_of(d.bid("yanShip").unwrap()), 0.);
    assert_eq!(g.layers_of(d.bid("skillfulShip").unwrap()), 6.);
}

#[test]
fn distinct_tiers_use_first_bond_live_and_each_bond_on_reference() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let run = || {
        let mut g = Game::new(&d, 137);
        // Victoria has tiers 3, 4 and 5. Both Miracle operators are tier 5.
        let siege = place(&mut g, "chess_char_5_14_a", (10, 4));
        place(&mut g, "chess_char_3_21_a", (10, 5));
        place(&mut g, "chess_char_4_15_a", (9, 4));
        place(&mut g, "chess_char_5_02_a", (9, 5));
        g.recompute();
        g.trigger_garrisons(siege, "SERVER_PREP_FIN", None);
        ["victoriaShip", "miraShip"].map(|id| g.layers_of(d.bid(id).unwrap()))
    };
    assert_eq!(crate::livefix::with_reference_layers(run), [6., 2.]);
    if crate::livefix::on(crate::livefix::DIFFLV) {
        assert_eq!(run(), [6., 6.]);
    }
}

#[test]
fn converters_count_battle_retriggers_but_consume_only_at_prep_start() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 137);
    let ursus = d.bid("ursusShip").unwrap();
    g.temp_layers = Some(vec![(ursus, 5.)]);
    let fixed = place(&mut g, "chess_char_1_01_a", (10, 4));
    let per_member = place(&mut g, "chess_char_3_03_a", (10, 5));
    for uid in [fixed, per_member] {
        assert_eq!(g.trigger_garrisons(uid, "SERVER_BATTLE_FIN", None), 1);
        assert_eq!(g.trigger_garrisons(uid, "SERVER_PREP_START", None), 0);
    }
    assert_eq!(g.layers_of(ursus), 0.);
    g.dispatch(crate::ev::Hook::PrepStart, &mut Default::default());
    assert_eq!(g.layers_of(ursus), 4.);
    assert_eq!(g.temp_layers, Some(vec![(ursus, 1.)]));
}
