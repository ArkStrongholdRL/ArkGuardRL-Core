use super::battle::in_sleep_stun_range;
use super::regulation::{in_garrison_range, in_kill_aura};
use super::{dispatch_installers, make_it};
use crate::sim::unit::UId;
use crate::sim::{defs::test_data, status::StatusOpts, Battle, COLS};
use serde_json::json;
use std::rc::Rc;

fn before_start() -> Battle {
    let route = json!({"motion":"WALK","start":[9,5],"end":[9,2],"checkpoints":[]});
    let spec = json!({"kind":"normal","stageId":"act3autochess_m02","round":1,"timeLimit":90,
        "waveTemplate":{"routes":[route]}, "routes":[route],
        "players":[{"playerId":"test","coords":"field","bonds":{},"units":[
            {"uid":1,"row":9,"col":2,"chessId":"chess_char_1_01_a","skillIndex":1,"potential":1}
        ]}],
        "spawns":[{"enemyKey":"enemy_1165_duhond","time":0,"count":1,"routeIndex":0}]});
    Battle::new(test_data(), &spec, 1, "test")
}

fn scene() -> (Battle, UId, UId) {
    let mut b = before_start();
    b.start();
    b.process_spawns();
    let (u, e) = (b.players[0].units[0], b.enemies[0]);
    assert_eq!(b.error_count, 0);
    (b, u, e)
}

#[test]
fn global_skill_does_not_expand_kill_aura() {
    let (mut b, u, e) = scene();
    let mut it = make_it(&b, u, &json!({"bb":{"use_attack_range":1}}), "test");
    b.units[u].base_range_keys = Some(vec![9 * COLS + 2]);
    b.units[u].range_keys = vec![9 * COLS + 5];
    assert!(in_garrison_range(&b, &it, e));
    assert!(!in_kill_aura(&b, &it, e));
    it.bb = json!({"use_global_range":1});
    assert!(in_kill_aura(&b, &it, e));
    it.bb = json!({"use_attack_range":1});
    b.units[u].base_range_keys = Some(vec![9 * COLS + 5]);
    b.units[u].range_keys = vec![9 * COLS + 2];
    assert!(in_kill_aura(&b, &it, e));
    assert!(!in_garrison_range(&b, &it, e));
    b.units[u].range_grid = vec![(0., 0.)];
    b.units[u].range_extend_seen = Some((3., 3.));
    assert!(!in_kill_aura(&b, &it, e));
    b.units[u].base_range_keys = None;
    b.units[u].range_keys = vec![9 * COLS + 5];
    assert!(!in_kill_aura(&b, &it, e));
}

#[test]
fn overlapping_enemy_can_trigger_sleep_stun_but_not_distant_enemy() {
    let (mut b, u, e) = scene();
    let it = make_it(&b, u, &json!({"desc":"周围八格", "bbStr":{"range_id":"x-4"}}), "test");
    assert!(!in_sleep_stun_range(&b, &it, u));
    assert!(!in_sleep_stun_range(&b, &it, e));
    b.units[e].x = b.units[u].tile_c as f64;
    b.units[e].y = b.units[u].tile_r as f64;
    assert!(in_sleep_stun_range(&b, &it, e));
    b.units[e].x += 1.0;
    assert!(in_sleep_stun_range(&b, &it, e));
}

#[test]
fn resistance_checks_status_before_shortening_duration() {
    let (mut b, _, e) = scene();
    assert!(b.apply_status(e, "resist", StatusOpts {
        value: Some(0.8), duration: Some(10.0), ..Default::default()
    }));
    for (key, expected) in [("sluggish", 0.8), ("silence", 0.8), ("disarm", 0.8),
                            ("sleep", 0.8), ("stun", 0.16), ("doze", 0.16)] {
        assert!(b.apply_status(e, key, StatusOpts {
            duration: Some(0.8), force: true, ..Default::default()
        }), "{}", key);
        let duration = b.units[e].find_buff(key).unwrap().borrow().duration;
        assert!((duration - expected).abs() < 1e-6, "{} {}", key, duration);
    }
}

#[test]
fn stack_cap_scales_base_once_before_flat_bonuses_in_either_order() {
    for flat_first in [false, true] {
        let mut b = before_start();
        let u = b.players[0].units[0];
        b.units[u].mem.insert("commandLayerCapBonus".into(), json!(10));
        let target = Rc::new(make_it(&b, u, &json!({
            "effectKey":"NONE", "bb":{"max_add_count_per_battle":2}
        }), "target"));
        let raise = |id, bb| Rc::new(make_it(&b, u, &json!({
            "effectKey":"act3autochess_gar_effect_bondstackmax", "bb":bb
        }), id));
        let flat = raise("flat", json!({"use_global_range":1,"max_add":7}));
        let mut all = vec![target.clone(), flat.clone(),
            raise("factor1", json!({"use_global_range":1,"max_factor":0.3})),
            raise("factor2", json!({"use_global_range":1,"max_factor":0.3}))];
        if !flat_first { all.reverse(); }
        dispatch_installers(&mut b, all);
        assert_eq!(target.cap.get().value(), 12.0);
        b.start();
        assert_eq!(target.cap.get().value(), 21.0);
        assert!(flat.cap.get().value().is_infinite());
        assert_eq!(b.error_count, 0);
    }
    assert_eq!(super::scaled_cap(2.0, 0.3, 10.0), 13.0);
    assert_eq!(super::scaled_cap(10.0, 0.1 + 0.2, 0.0), 13.0);
}
