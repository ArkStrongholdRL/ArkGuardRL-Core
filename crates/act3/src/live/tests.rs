use super::*;

#[test]
fn imported_stock_survives_sale_and_merge() {
    let sh = Shared::load_mode(None, "mode_single_20");
    let d = &sh.d;
    let id = d.cid("chess_char_1_01_a").unwrap();
    let req = json!({"state":{"match":{"round":9}, "self":{"lp":20, "funds":10, "bandId":"band_bonus",
        "shop":{"level":4, "slots":[]}, "hand":[{"kind":"chess","id":"chess_char_1_01_a","uid":1}], "board":[]}}});
    let (mut g, _) = seat(&sh, &req).unwrap();
    let before = g.pool_left(id) + 1;
    assert_eq!(g.piece(1).unwrap().pool_copies, 1);
    let mut sold = g.clone();
    sold.sell(1).unwrap();
    assert_eq!(sold.pool_left(id), before);
    for _ in 1..d.merge_count(id) { g.acquire_chess(id, "buy", true, false).unwrap(); }
    let elite = g.all_chess()[0];
    assert_eq!(g.piece(elite).unwrap().pool_copies, d.golden_copies());
    assert_eq!(g.pool_left(id), before - d.golden_copies());
    g.sell(elite).unwrap();
    assert_eq!(g.pool_left(id), before);
}

#[test]
fn imported_prices_follow_remaining_discounts() {
    let sh = Shared::load_mode(None, "mode_single_20");
    for (band, kind, ids, price, second, counters) in [
        ("band_kjerag", "chess", ["chess_char_2_05_a", "chess_char_2_10_a"], 1., 3., json!({})),
        ("band_random", "chess", ["chess_char_2_05_a", "chess_char_2_10_a"], 1., 3., json!({})),
        ("band_bonus", "item", ["chess_item_2_05_e_a", "chess_item_3_11_e_a"], 2., 3.,
            json!({"c1:command_discounts":[{"amount":1,"remaining":1}]})),
        ("band_bonus", "chess", ["chess_char_2_17_a"; 2], 2., 2., json!({"bondaddon:visi:disc":1})),
    ] {
        let slots = ids.map(|id| json!({"kind":kind,"id":id,"price":price}));
        let mut req = json!({"state":{"match":{"round":9,"disabledBonds":[]},
            "self":{"lp":20,"funds":10,"bandId":band,"shop":{"level":5,"slots":slots},"hand":[],"board":[]}},
            "stats":{"counters":counters}});
        if band == "band_random" {
            req["state"]["self"]["command"] = json!({"effectId":"aceffect_band_81"});
        }
        if counters.get("bondaddon:visi:disc").is_some() {
            req["state"]["self"]["bonds"] = json!([{"bondId":"visiShip","layers":80}]);
        }
        let (mut g, _) = seat(&sh, &req).unwrap();
        assert!(g.shop.slots.iter().flatten().all(|s| !s.quoted), "{band} {ids:?}");
        assert_eq!(transaction::own(&g)["shop"]["slots"][1]["price"], price as i64);
        g.buy(0).unwrap();
        assert_eq!(g.funds, 10. - price);
        assert_eq!(transaction::own(&g)["shop"]["slots"][1]["price"], second as i64);
        g.buy(1).unwrap();
        assert_eq!(g.funds, 10. - price - second);
    }
}

#[test]
fn imported_price_is_final_until_replaced() {
    let sh = Shared::load_mode(None, "mode_single_20");
    let req = json!({"state":{"match":{"round":9}, "self":{"lp":20, "funds":2, "bandId":"band_bonus",
        "shop":{"level":4,"slots":[{"kind":"chess","id":"chess_char_2_17_a","price":1}]},
        "bonds":[{"bondId":"visiShip","layers":80}],"hand":[],"board":[]}},
        "stats":{"counters":{"bondaddon:visi:disc":1}}});
    let (mut g, _) = seat(&sh, &req).unwrap();
    let mut slot = g.shop.slots[0].clone().unwrap();
    assert!(slot.quoted);
    assert_eq!(g.price_of(&slot), 1.);
    slot.quoted = false;
    assert_eq!(g.price_of(&slot), 0.);
    g.buy(0).unwrap();
    assert_eq!(g.funds, 1.);
}

#[test]
fn rehearsal_rescales_the_round_but_not_the_leader_pool() {
    let live = LiveView { enemy_scale: Some((12.0, 1.3)), enemy_attack: Some((3.0, 30.0)), ..Default::default() };
    let base = json!({ "hpMul": 8.0, "atkMul": 2.0, "speedMul": 1.0 });
    let mut spawns = [json!({ "mods": { "hpMul": 16.0, "atkMul": 2.0, "speedMul": 1.0 } }), json!({ "mods": { "atkMul": 2.0, "speedMul": 1.0 } })];
    live.rescale(base.as_object().unwrap(), &mut spawns);
    assert_eq!(spawns[0]["mods"], json!({ "hpMul": 24.0, "atkMul": 3.0, "speedMul": 1.3, "aspdAdd": 30.0 }));
    assert_eq!(spawns[1]["mods"], json!({ "atkMul": 3.0, "speedMul": 1.3, "aspdAdd": 30.0 }));
}

#[test]
fn multiplayer_snapshot_can_read_protect_before_its_unsupported_upgrade() {
    let sh = Shared::load_mode(None, "mode_multi_abyss");
    assert!(sh.d.validate_band("band_protect").unwrap_err().contains("skill_drop_hp_to_low_gain_coin"));
    let mut req = json!({
        "phase": "econ",
        "state": {
            "match": {"round": 1, "stageId": "act3autochess_m02"},
            "self": {
                "bandId": "band_protect", "lp": 10, "funds": 3,
                "command": {"effectId": "aceffect_band_93"},
                "shop": {"level": 1, "slots": []}, "hand": [], "board": []
            }
        }
    });
    assert!(!decision(&sh, &req).unwrap().cands.is_empty());
    assert_eq!(weakest(&sh, &req).unwrap(), Value::Null);

    let id = "chess_char_1_02_a";
    req["version"] = json!("act3autochess@V3_1_2");
    req["state"]["config"] = json!({"modeId": "mode_multi_abyss"});
    req["state"]["self"]["hand"] = json!(vec![Value::Null; HAND_SIZE]);
    req["state"]["self"]["temp"] = json!(vec![Value::Null; TEMP_SIZE]);
    req["state"]["self"]["shop"] = json!({"level": 1, "freeRefreshes": 0,
        "slots": [{"kind": "chess", "id": id, "price": 2}]});
    req["action"] = json!({"op": "buy", "slot": 0, "id": id, "price": 2});
    req["stats"] = json!({"counters": {}, "extra": {}});
    let purchase = transaction(&sh, &req).unwrap();
    assert_eq!(purchase["status"], "exact", "{purchase}");
    assert_eq!(purchase["patch"]["funds"], 1);
    assert_eq!(purchase["patch"]["soldSlot"], 0);
    assert!(list(&purchase["patch"], "hand").iter().any(|p| p["id"] == id));

    req["state"]["config"]["modeId"] = json!("mode_single_20");
    let mismatch = transaction(&sh, &req).unwrap();
    assert_eq!(mismatch["status"], "rejected", "{mismatch}");
    assert_eq!(mismatch["patch"], json!({}));
    req["state"]["config"]["modeId"] = json!("mode_multi_abyss");

    req["state"]["self"]["bandId"] = json!("missing_band");
    assert!(weakest(&sh, &req).unwrap_err().contains("unknown band"));
}

#[test]
fn multiplayer_dice_swap_is_readable_without_enabling_unported_action() {
    let sh = Shared::load_mode(None, "mode_multi_abyss");
    let mut req = json!({
        "phase": "econ",
        "state": {
            "match": {"round": 4, "stageId": "act3autochess_m02"},
            "self": {
                "bandId": "band_bonus", "lp": 10, "funds": 3,
                "command": {"effectId": "aceffect_band_94", "usesLeft": 1},
                "shop": {"level": 1, "slots": []}, "hand": [], "board": []
            }
        }
    });
    assert!(!decision(&sh, &req).unwrap().cands.is_empty());
    assert_eq!(weakest(&sh, &req).unwrap(), Value::Null);

    let _view = ViewGuard::new();
    let (mut g, _) = seat(&sh, &req).unwrap();
    assert_eq!(g.band_id.as_deref(), Some("band_bonus"));
    assert_eq!(g.command_band(), Some("band_protect"));
    assert_eq!(g.command_skill().unwrap()["effectId"], "aceffect_band_94");
    assert!(!g.command_usable());
    assert_eq!(g.use_command_effect("aceffect_band_94"), Err(crate::band::ERR_NOT_PORTED));
    assert_eq!((g.lp, g.funds), (10.0, 3.0));

    req["state"]["self"]["command"]["effectId"] = json!("missing_effect");
    assert!(weakest(&sh, &req).unwrap_err().contains("unknown effect"));
}
