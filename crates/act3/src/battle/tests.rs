use super::spec::{live_normal_opts, normal_opts};
use super::SeatTables;
use crate::data::{version_dir, Data};
use crate::game::{Dir, Game, Kind, Phase};
use crate::waves::field::normal_wave;
use serde_json::json;

#[test]
fn normal_preview_uses_a_detached_board_and_shares_live_field_inputs() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 137);
    g.round = 3;
    g.phase = Phase::Prep;
    let mut piece = g.new_piece(Kind::Chess, d.cid("chess_char_3_13_a").unwrap());
    piece.dir = Some(Dir::Right);
    let uid = piece.uid;
    g.board.set((10, 4), piece);
    g.recompute();
    let seat = SeatTables::from_simdata(&json!({"loadouts": {}, "cultivation": {}}));
    let wave = normal_wave(&d, &g.setup, g.round);

    let moved = vec![(uid, (9, 5), Dir::Left)];
    let candidate = normal_opts(&mut g, &seat, &wave, &moved, 41);
    let unit = &candidate["players"][0]["units"][0];
    assert_eq!(unit["uid"], uid);
    assert_eq!(unit["row"], 9);
    assert_eq!(unit["col"], 5);
    assert_eq!(unit["dir"], "LEFT");
    assert!(g.board.get((9, 5)).is_none());
    let original = g.board.get((10, 4)).unwrap();
    assert_eq!((original.uid, original.dir), (uid, Some(Dir::Right)));

    // The same layout without live overrides or battle-start effects differs only in field identity.
    let current = vec![(uid, (10, 4), Dir::Right)];
    let mut preview = normal_opts(&mut g, &seat, &wave, &current, 42);
    g.phase = Phase::Combat;
    let live = live_normal_opts(&mut g, &seat, &wave);
    assert_eq!(preview["seed"], 42);
    assert_eq!(preview["fieldId"], "r:ai_0");
    assert_eq!(live["seed"], crate::rng::derive_seed(137, "n:3:0"));
    assert_eq!(live["fieldId"], "n:ai_0");
    assert_eq!(live["spawns"][0]["ownerPlayerId"], "ai_0");
    preview["seed"] = live["seed"].clone();
    preview["fieldId"] = live["fieldId"].clone();
    assert_eq!(preview, live);
}

#[test]
fn a_battle_seed_only_changes_the_live_field_stream() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 137);
    g.round = 3;
    let seat = SeatTables::from_simdata(&json!({"loadouts": {}, "cultivation": {}}));
    let wave = normal_wave(&d, &g.setup, g.round);
    let spec = live_normal_opts(&mut g, &seat, &wave);
    // The match seed as the battle seed is the default stream.
    assert_eq!(spec["seed"], super::spec::normal_seed(137, 3));
    assert_ne!(spec["seed"], super::spec::normal_seed(138, 3));
    assert_eq!(spec["matchSeed"], 137);
}

#[test]
fn preview_reports_leaks_separately_from_capped_lp_cost() {
    let result = json!({
        "leaked": [{"lpr": 8}, {"lpr": 5}, {"lpr": 1, "counted": false}],
        "layerGains": {"a": 1, "b": 3}, "tempLayerGains": {"c": 7}, "killed": 11,
    });
    assert_eq!(super::preview::normal_metrics(&result, 10.0), [10.0, 2.0, 4.0, 11.0, 7.0]);
}
