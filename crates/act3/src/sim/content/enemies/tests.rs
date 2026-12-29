//! r130 probes through spawn, the ID registry and battle hooks.
use super::*;
use crate::sim::{attack::DmgOpts, defs::test_data};
use serde_json::json;

fn spawn(keys: &[&str]) -> Battle {
    let route = json!({"motion":"WALK","start":[9,5],"end":[9,2],"checkpoints":[]});
    let spawns: Vec<_> = keys
        .iter()
        .map(|key| {
            json!({
                "enemyKey":key, "time":0, "count":1, "routeIndex":0
            })
        })
        .collect();
    let spec = json!({"kind":"normal","stageId":"act3autochess_m02","round":1,"timeLimit":90,
    "waveTemplate":{"routes":[route]}, "routes":[route], "spawns":spawns,
    "players":[{"playerId":"test","coords":"field","bonds":{},"units":[
        {"uid":1,"row":9,"col":5,"chessId":"chess_char_1_01_a","skillIndex":1,"potential":1}
    ]}]});
    let mut b = Battle::new(test_data(), &spec, 1, "test");
    b.start();
    b.process_spawns();
    assert_eq!(b.enemies.len(), keys.len());
    assert_eq!(b.error_count, 0);
    b
}

#[test]
fn chalice_shares_damage_before_the_targets_hit_shield() {
    let mut b = spawn(&["enemy_1249_lysdb_2", "enemy_1430_lrrook"]);
    let (target, cup) = (b.enemies[0], b.enemies[1]);
    let (target_hp, cup_hp) = (b.units[target].hp, b.units[cup].hp);
    assert_eq!(
        b.units[target].find_buff("ab:hitShield").unwrap().borrow().shield_hits,
        1.
    );
    b.deal_damage(
        None,
        target,
        DmgOpts {
            amount: 100.,
            typ: "phys".into(),
            ..Default::default()
        },
    );
    assert_eq!(b.units[cup].hp, cup_hp - 95.);
    assert_eq!(b.units[target].hp, target_hp);
    assert!(b.units[target].find_buff("ab:hitShield").is_none());
    assert_eq!(b.error_count, 0);
}

#[test]
fn dekght_stun_at_charge_impact_prevents_damage() {
    for stun in [false, true] {
        let mut b = spawn(&["enemy_1513_dekght"]);
        let (e, blocker) = (b.enemies[0], b.players[0].units[0]);
        let hp = b.units[blocker].hp;
        b.units[e].blocked_by = Some(blocker);
        let kit = ab_of_opt(&b, e).unwrap();
        let charge = kit.borrow().list.iter().find(|a| a.atk).unwrap().clone();
        charge.set("left", 0.into());
        assert!(attack_turn_skill(&mut b, e, false).is_some());
        assert!(b.units[e].find_buff("ab:charging").is_some());
        if stun {
            let mut buff = BuffSpec::new("test:stun");
            buff.flags = Some(Flags::of(&["stun"]));
            b.add_buff(e, buff);
        }
        b.time += 4.;
        b.run_scheduled();
        assert_eq!(b.units[blocker].hp < hp, !stun);
        assert_eq!(b.error_count, 0);
    }
}

#[test]
fn dekght_short_control_cancels_charge_and_resets_both_clocks() {
    for control in [Some("stun"), Some("sleep"), Some("freeze"), Some("levitate"), None] {
        let mut b = spawn(&["enemy_1513_dekght"]);
        let (e, u) = (b.enemies[0], b.players[0].units[0]);
        b.units[e].blocked_by = Some(u);
        let kit = ab_of_opt(&b, e).unwrap();
        let skill = kit.borrow().list.iter().find(|a| a.atk).unwrap().clone();
        skill.set("left", 0.into());
        assert!(attack_turn_skill(&mut b, e, false).is_some());
        skill.set("left", 1.into());
        let hp = b.units[u].hp;
        if let Some(key) = control {
            assert!(b.apply_status(e, key, crate::sim::status::StatusOpts {
                duration: Some(0.2), ..Default::default()
            }));
            assert!(!b.units[e].has_buff("ab:charging"));
            b.remove_buff_key(e, key);
        }
        b.time += 5.0;
        b.run_scheduled();
        assert_eq!(b.units[u].hp < hp, control.is_none());
        assert_eq!(skill.getn("left"), skill.cd.unwrap());
        let interval = b.units[e].s().interval;
        assert_eq!(b.units[e].atk_cd, interval);
        assert_eq!(b.error_count, 0);
    }
}

#[test]
fn axetro_caps_attack_stacks_and_loses_them_after_four_seconds() {
    let mut b = spawn(&["enemy_2005_axetro"]);
    let e = b.enemies[0];
    for _ in 0..30 {
        b.emit(
            "attack",
            &mut Ctx {
                attacker: Some(e),
                ..Default::default()
            },
        );
    }
    assert_eq!(b.units[e].find_buff("ab:axeStack").unwrap().borrow().stacks, 28.);
    b.time += 4.;
    on_tick(&mut b, 0.5);
    assert!(b.units[e].find_buff("ab:axeStack").is_none());
    assert_eq!(b.error_count, 0);
}

#[test]
fn displacing_tumor_releases_its_blocker_before_the_next_tick() {
    let mut b = spawn(&["enemy_1138_tumor"]);
    let (e, blocker) = (b.enemies[0], b.players[0].units[0]);
    b.units[e].blocked_by = Some(blocker);
    b.units[blocker].blocking.push(e);
    b.emit(
        "blocked",
        &mut Ctx {
            enemy: Some(e),
            ..Default::default()
        },
    );
    assert!(b.units[blocker].find_buff("reg:tumorSlow").is_some());
    assert!(b.displace(e, (-1., 0.), 1.) > 0.5);
    assert!(b.units[e].blocked_by.is_none());
    assert!(b.units[blocker].find_buff("reg:tumorSlow").is_none());
    assert_eq!(b.error_count, 0);
}
