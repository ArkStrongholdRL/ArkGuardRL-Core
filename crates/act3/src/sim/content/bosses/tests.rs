//! Exercise boss registration and the r129 event handlers without advancing a match.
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
fn spring_shares_damage_once_and_ignores_hp_loss() {
    let mut b = field(&["enemy_9017_achunt", "enemy_9018_actrpa", "enemy_9019_actrpb", "enemy_9020_actrpc"]);
    let spring = b.enemies[1];
    // The arts spring listens to modifierApplied. Ordinary damage goes to
    // the gun in full and is divided equally among the other springs.
    for tags in [vec![], vec!["hpLoss".into()], vec!["springShare".into()]] {
        let info = DamageInfo { tags, ..Default::default() };
        b.emit("modifierApplied", &mut Ctx {
            target: Some(spring), amount: 40., info: Some(Rc::new(RefCell::new(info))),
            ..Default::default()
        });
        let taken: Vec<_> = b.enemies.iter().map(|&u| b.units[u].ustats.taken).collect();
        assert_eq!(taken, [40., 0., 20., 20.]);
    }
    assert_eq!(b.error_count, 0, "{:?}", b.errors);
}

#[test]
fn eel_polls_block_on_tick_and_boosts_only_the_next_attack() {
    for (id, boost, charge) in [("enemy_9037_aceel", 1.5, 0.), ("enemy_9037_aceel_2", 1.75, 0.2)] {
        let mut b = field(&[id]);
        let (eel, ally) = (b.enemies[0], b.players[0].units[0]);
        let tick = |b: &mut Battle| b.emit("tick", &mut Ctx { dt: b.dt, ..Default::default() });
        tick(&mut b);
        assert!(b.units[eel].has_buff("reg:shield"));
        b.units[eel].blocked_by = Some(ally);
        assert!(b.units[eel].has_buff("reg:shield"));
        tick(&mut b);
        assert!(!b.units[eel].has_buff("reg:shield"));
        for expected in [boost * (1. + charge), 1. + 2. * charge] {
            let info = Rc::new(RefCell::new(DamageInfo { is_attack: true, mul: 1., ..Default::default() }));
            b.emit("hit", &mut Ctx { source: Some(eel), target: Some(ally), info: Some(info.clone()), ..Default::default() });
            assert_eq!(info.borrow().mul, expected, "{id}");
        }
        b.units[eel].blocked_by = None;
        tick(&mut b);
        assert!(b.units[eel].has_buff("reg:shield"));
        assert_eq!(b.error_count, 0, "{:?}", b.errors);
    }
}
