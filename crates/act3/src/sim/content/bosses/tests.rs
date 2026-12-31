//! Exercise boss registration and the r130 event handlers without advancing a match.
use crate::sim::{attack::DamageInfo, defs::test_data, hooks::Ctx, Battle};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

fn field(keys: &[&str]) -> Battle {
    let route = json!({"motion": "WALK", "start": [3, 5], "end": [3, 0]});
    let spec = json!({
        "kind": "boss", "stageId": "act3autochess_m02", "round": 14,
        "waveTemplate": {"routes": [route]}, "routes": [route],
        "players": [{"playerId": "test", "coords": "field", "units": [
            {"uid": 1, "row": 3, "col": 4, "chessId": "chess_char_1_01_a", "skillIndex": 1, "potential": 1}
        ]}],
    });
    let mut b = Battle::new(test_data(), &spec, 1, "test");
    b.start();
    for (i, key) in keys.iter().enumerate() {
        b.queue_spawn(&json!({
            "enemyKey": key, "tag": if i == 0 { "boss" } else { "part" },
            "routeIndex": 0
        }), true);
    }
    b.process_spawns();
    assert_eq!(b.enemies.len(), keys.len());
    assert_eq!(b.error_count, 0, "{:?}", b.errors);
    b
}

#[test]
fn spring_transfers_to_one_gun_and_ignores_hp_loss() {
    let mut b = field(&["enemy_9017_achunt", "enemy_9018_actrpa", "enemy_9019_actrpb", "enemy_9020_actrpc", "enemy_9017_achunt"]);
    let spring = b.enemies[1];
    b.units[b.enemies[0]].aggro_seq = 1;
    b.units[b.enemies[4]].aggro_seq = 2;
    for tags in [vec![], vec!["hpLoss".into()]] {
        let info = DamageInfo { tags, ..Default::default() };
        b.emit("modifierApplied", &mut Ctx {
            target: Some(spring), amount: 40., info: Some(Rc::new(RefCell::new(info))),
            ..Default::default()
        });
        let taken: Vec<_> = b.enemies.iter().map(|&u| b.units[u].ustats.taken).collect();
        assert_eq!(taken, [0., 0., 0., 0., 40.]);
    }
    assert_eq!(b.error_count, 0, "{:?}", b.errors);
}

#[test]
fn eel_breaks_shield_immediately_and_boosts_only_the_next_attack() {
    for (id, boost, charge) in [("enemy_9037_aceel", 1.5, 0.), ("enemy_9037_aceel_2", 1.75, 0.2)] {
        let mut b = field(&[id]);
        let (eel, ally) = (b.enemies[0], b.players[0].units[0]);
        let tick = |b: &mut Battle| b.emit("tick", &mut Ctx { dt: b.dt, ..Default::default() });
        let (poll, strike, end) = if charge == 0. {
            b.dt = crate::sim::NORMAL_DT;
            (3, 27, 50)
        } else {
            b.dt = crate::sim::LEADER_DT;
            (2, 18, 33)
        };
        for i in 1..=poll + end {
            tick(&mut b);
            assert_eq!(b.units[eel].has_buff("ab:channel"), (poll..poll + end).contains(&i), "{id} tick {i}");
            assert_eq!(b.units[eel].has_buff("reg:shield"), i >= poll + strike, "{id} tick {i}");
        }
        b.units[eel].blocked_by = Some(ally);
        b.emit("blocked", &mut Ctx { enemy: Some(eel), unit: Some(ally), ..Default::default() });
        assert!(!b.units[eel].has_buff("reg:shield"));
        for expected in [boost * (1. + charge), 1. + 2. * charge] {
            let info = Rc::new(RefCell::new(DamageInfo { is_attack: true, mul: 1., ..Default::default() }));
            b.emit("hit", &mut Ctx { source: Some(eel), target: Some(ally), info: Some(info.clone()), ..Default::default() });
            assert_eq!(info.borrow().mul, expected, "{id}");
        }
        b.units[eel].blocked_by = None;
        b.units[eel].swing = true;
        for _ in 0..poll { tick(&mut b); }
        assert!(!b.units[eel].has_buff("ab:channel"));
        b.units[eel].swing = false;
        for _ in 0..poll { tick(&mut b); }
        assert!(b.units[eel].has_buff("ab:channel"));
        assert!(b.apply_status(eel, "levitate", crate::sim::status::StatusOpts {
            duration: Some(1.0), ..Default::default()
        }));
        assert!(!b.units[eel].has_buff("ab:channel"));
        assert_eq!(b.error_count, 0, "{:?}", b.errors);
    }
}

#[test]
fn pipe_summons_match_initial_echo_at_each_difficulty() {
    use crate::battle::{spec::boss_candidate_opts, SeatTables, SimCtx};
    use crate::data::{version_dir, Data};
    use crate::game::{Game, Phase};
    use crate::waves::field::boss_wave;

    let data = test_data();
    let sim = SimCtx { seat: SeatTables::from_simdata(&data.raw), data };
    for (level, hp, atk) in [(15, 3.899902, 1.855489), (20, 8.885169, 2.143589)] {
        let d = Data::load(&version_dir(), &format!("mode_single_{level}"));
        let mut g = Game::new(&d, 137);
        g.round = 14;
        g.phase = Phase::Prep;
        g.stage_id = Some("act3autochess_m02".into());
        g.boss_id = Some("boss_3".into());
        let wave = boss_wave(&d, &g.setup, g.round, "boss_3");
        let spec = boss_candidate_opts(&mut g, &sim, &wave, &vec![], false);
        let mut b = Battle::new(sim.data.clone(), &spec, 137, "test");
        b.start();
        // The wave places an echo at 0 s and the pipe at 1 s. Advance only
        // the ability timer so the next scheduled echo cannot mask a missing summon.
        b.time = 1.0;
        b.process_spawns();
        let initial = b.enemies.iter().copied().find(|&u| b.units[u].def_id == "enemy_9023_acdums").unwrap();
        let before = b.units.len();
        b.emit("tick", &mut Ctx { dt: 40.0, ..Default::default() });
        let summoned = b.units[before..].iter().find(|u| u.def_id == "enemy_9023_acdums").unwrap();
        if crate::sim::enemy_schedule::real_effect_list(g.round).is_none() {
            assert_eq!(summoned.mods["hpMul"], hp);
            assert_eq!(summoned.mods["atkMul"], atk);
        }
        for key in ["hpMul", "atkMul", "speedMul", "supplyHpMul", "roundEnemyExcludeEffect", "aspdAdd"] {
            assert_eq!(summoned.mods.get(key), b.units[initial].mods.get(key), "L{level} {key}");
        }
        assert_eq!(b.error_count, 0, "{:?}", b.errors);
    }
}

#[test]
fn leader_preview_stands_on_the_half_its_enemies_come_down() {
    use crate::battle::{spec::boss_candidate_opts, SeatTables, SimCtx};
    use crate::data::{version_dir, Data};
    use crate::game::{Bounty, Dir, Game, Kind, LiveView, Phase};
    use crate::waves::field::boss_wave_solo;

    let data = test_data();
    let sim = SimCtx { seat: SeatTables::from_simdata(&data.raw), data };
    let d = Data::load(&version_dir(), "mode_multi_abyss");
    let mut g = Game::new(&d, 137);
    g.round = d.boss_round();
    g.phase = Phase::Prep;
    g.stage_id = Some("act3autochess_m02".into());
    g.boss_id = Some("boss_1".into());
    let piece = g.new_piece(Kind::Chess, d.cid("chess_char_3_13_a").unwrap());
    let uid = piece.uid;
    g.board.set((10, 4), piece);
    let card = json!({ "enemyKey": "enemy_1006_shield_2", "count": 1 });
    g.bounties.push(Bounty { id: "bounty".into(), card, rounds_left: 1, chooser: None, econ_pick: None });
    let plan = vec![(uid, (10, 4), Dir::Right)];
    let right = LiveView { right_half: true, ..Default::default() };
    // In a match the pairing tells the half, in live play the screen does. The pair's wave comes down both halves. The one-seat wave,
    // on which offline search ranks boards, comes down the left half wherever the seat will stand.
    for (one_seat, half, live, col, dir) in [
        (false, None, None, 4, Dir::Right),
        (false, Some(("L", 0)), None, 4, Dir::Right),
        (false, Some(("R", 8)), None, 16, Dir::Left),
        (false, None, Some(LiveView::default()), 4, Dir::Right),
        (false, None, Some(right.clone()), 16, Dir::Left),
        (true, None, None, 4, Dir::Right),
        (true, Some(("L", 0)), None, 4, Dir::Right),
        (true, Some(("R", 8)), None, 4, Dir::Right),
        (true, None, Some(right), 4, Dir::Right),
    ] {
        let wave = boss_wave_solo(&d, &g.setup, g.round, "boss_1", one_seat);
        (g.coop_boss_side, g.live) = (half, live);
        let spec = boss_candidate_opts(&mut g, &sim, &wave, &plan, false);
        let b = Battle::new(sim.data.clone(), &spec, 137, "test");
        let unit = b.units.iter().find(|u| u.uid == Some(uid as i64)).unwrap();
        assert_eq!((unit.home_r, unit.home_c, unit.dir), (3, col, dir), "one seat {one_seat}, half {half:?}");
        // The leader stands in the middle, on column 10. The guards and the seat's own bounty walk to one end of the field.
        let ends_right = |tag: Option<&str>| spec["spawns"].as_array().unwrap().iter().filter(|s| s["tag"].as_str() == tag)
            .map(|s| spec["routes"][s["routeIndex"].as_u64().unwrap() as usize]["end"][1].as_i64().unwrap() > 10).collect::<Vec<_>>();
        let (guards, bounty) = (ends_right(None), ends_right(Some("bounty")));
        assert_eq!(bounty, [col > 10], "one seat {one_seat}, half {half:?}");
        assert!(guards.contains(&(col > 10)) && guards.contains(&true) != one_seat, "one seat {one_seat}: {guards:?}");
    }
}

#[test]
fn leader_preview_plays_by_the_rules_of_its_own_mode() {
    use crate::battle::{boss_rules, spec::boss_candidate_opts, SeatTables, SimCtx};
    use crate::data::{version_dir, Data};
    use crate::game::{Game, Phase};
    use crate::waves::field::boss_wave;

    let data = test_data();
    let sim = SimCtx { seat: SeatTables::from_simdata(&data.raw), data };
    for (mode, hp) in [
        ("mode_single_20", 4_334_000.0),
        ("mode_multi_funny", 312_048.0),
        ("mode_multi_normal", 1_040_160.0),
        ("mode_multi_hard", 2_600_400.0),
        ("mode_multi_abyss", 6_501_000.0),
    ] {
        let d = Data::load(&version_dir(), mode);
        let mut g = Game::new(&d, 137);
        g.round = d.boss_round();
        g.phase = Phase::Prep;
        g.stage_id = Some("act3autochess_m02".into());
        g.boss_id = Some("boss_1".into());
        let wave = boss_wave(&d, &g.setup, g.round, "boss_1");
        let spec = boss_candidate_opts(&mut g, &sim, &wave, &vec![], false);
        assert_eq!(spec["boss"]["poolHp"].as_f64(), crate::realfix::pool_extra(hp, 1).or(Some(hp)), "{mode}");
        // Every leader has a pool of its own in every mode, and the countdown runs at one speed.
        let rules = boss_rules(&d, &sim);
        for (id, n) in rules["poolHp"].as_object().unwrap() {
            assert_eq!(*n, d.rec("bosses", id).unwrap()["bloodByMode"][mode], "{mode} {id}");
        }
        assert_eq!(crate::realfix::timing::boss_time_scale(&rules, d.is_solo()), 1.5, "{mode}");
    }
}

#[test]
fn leader_preview_lasts_on_the_life_of_the_whole_team() {
    use crate::battle::{preview, SeatTables, SimCtx};
    use crate::data::{version_dir, Data};
    use crate::game::{Dir, Game, Kind, Phase};
    use crate::waves::field::boss_wave;

    let data = test_data();
    let sim = SimCtx { seat: SeatTables::from_simdata(&data.raw), data };
    // One operator does not kill the leader: the fight goes on until leaks and the overtime have used up the life at stake.
    let seconds = |mode: &str, team: Option<f64>| {
        let d = Data::load(&version_dir(), mode);
        let mut g = Game::new(&d, 137);
        g.round = d.boss_round();
        g.phase = Phase::Prep;
        g.stage_id = Some("act3autochess_m02".into());
        g.boss_id = Some("boss_1".into());
        (g.lp, g.coop_team_lp) = (20.0, team);
        let piece = g.new_piece(Kind::Chess, d.cid("chess_char_3_13_a").unwrap());
        let uid = piece.uid;
        g.board.set((10, 4), piece);
        let wave = boss_wave(&d, &g.setup, g.round, "boss_1");
        let row = preview::boss(&mut g, &sim, &wave, &vec![(uid, (10, 4), Dir::Right)], 137, false, None).unwrap();
        assert_eq!(row[1], 0.0, "{mode}");
        row[2]
    };
    let (solo, coop) = (seconds("mode_single_20", None), seconds("mode_multi_abyss", None));
    assert!(coop > solo + 30.0, "{solo} {coop}");
    // A simulated match knows the team's life. Unknown, it counts as four seats like this one, which is too much for the last one left.
    assert_eq!(seconds("mode_multi_abyss", Some(80.0)), coop);
    let last = seconds("mode_multi_abyss", Some(20.0));
    assert!(last + 30.0 < coop, "{last} {coop}");
}
