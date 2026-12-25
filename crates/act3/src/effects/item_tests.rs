use super::*;
use crate::data::{version_dir, Data};

fn fixture() -> Data {
    Data::load(&version_dir(), "mode_single_20")
}

// Keep the table indices and base/golden links intact, as in a renumbered export.
fn rename(d: &mut Data, old: &str, new: &str) -> IId {
    let id = d.item_ix.remove(old).unwrap();
    let item = &mut d.items[id as usize];
    item.id = new.into();
    item.raw["id"] = json!(new);
    d.item_ix.insert(new.into(), id);
    let table = d.raw.get_mut("items").unwrap().as_object_mut().unwrap();
    table.remove(old);
    table.insert(new.into(), item.raw.clone());
    id
}

fn prep(d: &Data, item: IId) -> (Game<'_>, u32, u32) {
    let mut g = Game::new(d, 137);
    g.phase = Phase::Prep;
    g.round = 3;
    let holder = g.new_piece(Kind::Chess, d.cid("chess_char_4_03_a").unwrap());
    let equipment = g.new_piece(Kind::Item, item);
    let ids = (holder.uid, equipment.uid);
    g.hand[0] = Some(holder);
    g.hand[1] = Some(equipment);
    g.recompute();
    (g, ids.0, ids.1)
}

#[test]
fn consumables_require_a_registered_buff_and_duplicate_keys_pay_once() {
    let mut d = fixture();
    let coin = rename(&mut d, "chess_item_1_03_e_a", "renumbered_coin_a");
    let item = &mut d.items[coin as usize].raw;
    item["params"] = json!({"min": 7, "max": 7});
    let buff = item["buffs"][0].clone();
    item["buffs"] = json!([buff, buff]);
    let unknown = d.iid("chess_item_3_15_e_a").unwrap();
    d.items[unknown as usize].raw["buffs"] = json!([{"key": "future_effect"}]);
    let (mut g, holder, uid) = prep(&d, coin);
    let funds = g.funds;
    g.equip(uid, holder).unwrap();
    assert_eq!(g.funds, funds + 7.0);
    assert!(g.piece(uid).is_none());

    let (mut g, holder, uid) = prep(&d, unknown);
    assert!(!g.has_item_handler(unknown));
    assert!(g.equip(uid, holder).is_err());
    assert!(g.piece(uid).is_some());
}

#[test]
fn projection_selects_delayed_or_immediate_promotion_by_variant() {
    let mut d = fixture();
    let normal = rename(&mut d, "chess_item_5_04_e_a", "projection_a");
    let golden = rename(&mut d, "chess_item_5_04_e_b", "projection_b");
    for (item, delayed) in [(normal, true), (golden, false)] {
        let (mut g, holder, uid) = prep(&d, item);
        let is_gold = |g: &Game| d.ch(g.piece(holder).unwrap().id).is_golden;
        g.equip(uid, holder).unwrap();
        assert_eq!(g.piece(uid).is_some(), delayed);
        assert_eq!(is_gold(&g), !delayed);
        g.dispatch(Hook::RoundStart, &mut Ev::default());
        assert!(is_gold(&g));
        assert!(g.piece(uid).is_none());
    }
}

#[test]
fn renamed_letter_grants_layers_only_to_active_bonds_at_prep_end() {
    let mut d = fixture();
    let letter = rename(&mut d, "chess_item_2_08_e_b", "recommendation_b");
    let (mut g, holder, uid) = prep(&d, letter);
    let active = d.bid("ursusShip").unwrap();
    let inactive = d.bid("raidShip").unwrap();
    g.bond_count_bonus.push((active, 3));
    g.equip(uid, holder).unwrap();
    assert!(g.bond_active(active));
    assert!(!g.bond_active(inactive));
    assert_eq!(g.layers_of(active), 0.0);
    g.dispatch(Hook::PrepEnd, &mut Ev::default());
    assert_eq!(g.layers_of(active), 2.0);
    assert_eq!(g.layers_of(inactive), 0.0);
    assert!(g.piece(uid).is_some());
}

#[test]
fn passbook_grows_while_held_and_pays_on_equip() {
    let d = fixture();
    let (mut g, holder, uid) = prep(&d, d.iid("chess_item_3_15_e_a").unwrap());
    let funds = g.funds;
    for _ in 0..2 {
        g.round += 1;
        g.dispatch(Hook::RoundStart, &mut Ev::default());
    }
    assert_eq!(g.funds, funds);
    g.equip(uid, holder).unwrap();
    assert_eq!(g.funds, funds + 3.0);
}

#[test]
fn effect_ref_changes_dispatch_but_not_consumption_eligibility() {
    let mut d = fixture();
    let coin = d.iid("chess_item_1_03_e_a").unwrap();
    let unknown = d.iid("chess_item_3_15_e_a").unwrap();
    for id in [coin, unknown] {
        let raw = &mut d.items[id as usize].raw;
        raw["effectRef"] = json!("chess_item_2_07_e");
        raw["params"] = json!({"count": 6});
    }
    d.items[unknown as usize].raw["buffs"] = json!([]);
    let (mut g, holder, uid) = prep(&d, coin);
    let funds = g.funds;
    g.equip(uid, holder).unwrap();
    assert_eq!(g.pending_funds, 6.0);
    assert_eq!(g.funds, funds);

    let (mut g, holder, uid) = prep(&d, unknown);
    assert!(g.equip(uid, holder).is_err());
    assert_eq!(g.pending_funds, 0.0);
    assert!(g.piece(uid).is_some());
}
