//! builtinMeta.js passbook, equipped items and direct item hooks.
use super::{context::bint, dispatch::MAX_DEPTH};
use crate::data::{CId, IId};
use crate::ev::{Ev, Hook};
use crate::game::{Draw, Game, Kind, Piece};
use crate::jsv;
use serde_json::json;

/// gamedata.js itemKey: strip _a / _b
pub fn item_key(id: &str) -> String { if id.ends_with("_a") || id.ends_with("_b") { id[..id.len() - 2].to_string() } else { id.to_string() } }

impl Game<'_> {
    pub(super) fn passbook_hold(&mut self) {
        let mut walk: Vec<u32> = vec![];
        for p in self.hand.iter().chain(self.temp.iter()).flatten() {
            if p.kind != Kind::Item { continue; }
            let rec = self.d.it(p.id);
            if !rec.raw.get("buffs").and_then(|b| b.as_array()).map(|a| a.iter().any(|b| b.get("key").and_then(|k| k.as_str()) == Some("equip_destory_gain_coin"))).unwrap_or(false) { continue; }
            walk.push(p.uid);
        }
        for uid in walk {
            let id = self.piece(uid).unwrap().id;
            let params = self.d.it(id).raw.get("params");
            let delta = bint(params.and_then(|p| p.get("delta")), 1.0);
            let n = 1f64.max(bint(params.and_then(|p| p.get("n")), 1.0));
            let step = delta * n;
            if step != 0.0 { self.inc_counter(&format!("passbook:{}", uid), step); }
        }
    }

    /// Snapshot holder/item pairs and recheck the attachment before each hook.
    pub(super) fn run_equipped_items(&mut self, hook: Hook) {
        let mut pairs: Vec<(u32, u32)> = vec![];
        for h in self.all_chess() { for it in &self.piece(h).unwrap().items { pairs.push((h, it.uid)); } }
        for (h, iu) in pairs {
            let still = self.find(h).map(|l| self.at(l).items.iter().any(|x| x.uid == iu)).unwrap_or(false);
            if !still { continue; }
            let item = self.piece(iu).unwrap().clone();
            let k = item_key(&self.d.it(item.id).id);
            if hook == Hook::PrepEnd && k == "chess_item_2_08_e" { self.item_prep_end_act_bond(&item, h); }
            if hook == Hook::RoundStart && k == "chess_item_5_04_e" && self.d.it(item.id).raw["buffs"].as_array().map(|a| a.iter().any(|b| b["key"] == "equip_round_start_upgrade_char")).unwrap_or(false) {
                self.destroy_piece(iu);
                self.promote(h);
            }
        }
    }

    /// dispatchItem(item, holder, hook, ev): the item's own handler (onEquip / onDestroy)
    /// Match.dispatchItem (EffectDispatcher.dispatchItem, _call, the handler) (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn dispatch_item(&mut self, item: &Piece, holder: Option<u32>, hook: Hook, ev: &mut Ev) { self.jsf_in(4, false); let r = self.dispatch_item_js(item, holder, hook, ev); self.jsf_out(4, false); r }
    fn dispatch_item_js(&mut self, item: &Piece, holder: Option<u32>, hook: Hook, ev: &mut Ev) {
        if self.dispatch_depth >= MAX_DEPTH { return; }
        if !self.has_item_handler(item.id) { return; }
        self.dispatch_depth += 1;
        if hook == Hook::Equip { self.item_on_equip(item, holder.unwrap(), ev); }
        self.dispatch_depth -= 1;
    }
    pub fn has_item_handler(&self, id: IId) -> bool {
        matches!(item_key(&self.d.it(id).id).as_str(), "chess_item_1_03_e" | "chess_item_1_04_e" | "chess_item_2_02_e" | "chess_item_2_05_e" | "chess_item_2_06_e" | "chess_item_2_07_e" | "chess_item_2_08_e" | "chess_item_3_11_e" | "chess_item_3_15_e" | "chess_item_4_01_e" | "chess_item_4_15_e" | "chess_item_5_02_e" | "chess_item_5_03_e" | "chess_item_5_04_e" | "chess_item_5_06_e" | "chess_item_5_09_e" | "chess_item_6_02_e")
    }

    fn item_on_equip(&mut self, item: &Piece, target: u32, ev: &mut Ev) {
        let rec = self.d.it(item.id);
        let params = rec.raw.get("params").cloned().unwrap_or(json!({}));
        let buffs: Vec<String> = rec.raw.get("buffs").and_then(|b| b.as_array()).map(|a| a.iter().filter_map(|b| b.get("key").and_then(|k| k.as_str()).map(|s| s.to_string())).collect()).unwrap_or_default();
        for bk in buffs {
            match bk.as_str() {
                "equip_destory_gain_random_coin" => {
                    let lo = bint(params.get("min"), 1.0);
                    let hi = lo.max(bint(params.get("max"), lo));
                    if let Some(n) = self.draw_amount(lo, hi, Draw::Funds) { self.add_funds(n); }
                }
                "use_equip_bond_layer" => {
                    let n = bint(params.get("layer"), 3.0);
                    for b in self.meta_bonds_uid(target, None) { self.add_layers(b, n, false, "item"); }
                }
                "use_equip_take_shop" => {
                    // 0.4.1: grant first; a slot whose chess cannot be gained stays (tried) and does not use up a take
                    let n = 1f64.max(bint(params.get("count"), 1.0));
                    let mut k = 0.0;
                    let mut tried: Vec<usize> = vec![];
                    while k < n {
                        let idx: Vec<usize> = (0..self.shop.slots.len()).filter(|&i| !tried.contains(&i) && matches!(&self.shop.slots[i], Some(s) if s.kind == Kind::Chess && !s.sold)).collect();
                        if idx.is_empty() { break; }
                        if self.defer_draw(Draw::Take((n as usize).min(idx.len()))) { break; }
                        let i = idx[self.rng_meta.pick_idx(idx.len()).unwrap()];
                        let id = self.shop.slots[i].as_ref().unwrap().id;
                        if self.grant_chess(id, false, true, "item:chess_item_2_02_e").is_some() { self.set_shop_slot(i, None); k += 1.0; }
                        else { tried.push(i); }
                    }
                }
                "gain_coin_when_round_start" => {
                    let n = bint(params.get("count"), 1.0);
                    let mut r = serde_json::Map::new();
                    r.insert("id".into(), json!(format!("doll:{}", item.uid)));
                    r.insert("key".into(), json!("effect:builtin_round_coin"));
                    r.insert("name".into(), json!(rec.name));
                    r.insert("desc".into(), rec.raw.get("desc").cloned().unwrap_or(json!("")));
                    r.insert("iconKind".into(), json!("item"));
                    r.insert("iconId".into(), rec.raw.get("iconId").filter(|x| jsv::truthy(Some(x))).cloned().unwrap_or(json!(rec.id)));
                    r.insert("battle".into(), json!(false));
                    r.insert("params".into(), json!({"count": n}));
                    self.add_effect(r);
                }
                "equip_destory_first_bond_char" => {
                    let n = 1f64.max(bint(params.get("count"), 1.0));
                    if let Some(&first) = self.meta_bonds_uid(target, None).first() {
                        if self.defer_draw(Draw::Chess(n as usize)) { continue; }
                        let tid = self.piece(target).map(|p| p.id).unwrap_or(0);
                        let exempt = vec![self.d.base_chess(tid)];
                        // Try other operators first. An empty pool consumes no RNG (upstream 296bcc21).
                        let own = self.d.ch(tid).char_id.clone().filter(|c| !c.is_empty());
                        let mut k = 0.0;
                        while k < n {
                            let lvl = self.shop.level;
                            let mut got = None;
                            if let Some(o) = own.as_deref() {
                                let d = self.d;
                                let other = move |c: CId| d.ch(c).char_id.as_deref() != Some(o);
                                got = self.roll_chess(lvl, None, Some(first), Some(&other), false, &exempt);
                            }
                            if got.is_none() { got = self.roll_chess(lvl, None, Some(first), None, false, &exempt); }
                            if let Some(id) = got { self.grant_chess(id, false, true, "item:chess_item_2_06_e"); }
                            k += 1.0;
                        }
                    }
                }
                "use_equip_next_gold" => { self.add_pending_funds(bint(params.get("count"), 2.0)); }
                "equip_destory_gain_coin" => {
                    let grown = self.counter(&format!("passbook:{}", item.uid));
                    let pay = bint(params.get("value"), 0.0) + grown;
                    if pay > 0.0 { self.add_funds(pay); }
                }
                "use_equip_spe_goods_first_bond" => {
                    let n = 1f64.max(bint(params.get("option_count"), 3.0));
                    let picks = 1f64.max(bint(params.get("select_count"), 1.0));
                    let first = match self.meta_bonds_uid(target, None).first() { Some(&f) => f, None => continue };
                    if self.defer_offer("item", None, Some(picks as i64)) { continue; }
                    let mut list: Vec<CId> = vec![];
                    let mut k = 0.0;
                    while k < n {
                        let lvl = self.shop.level; let d = self.d; let l2 = list.clone();
                        let f = move |c: CId| d.ch(c).bonds.contains(&first) && !l2.contains(&c);
                        if let Some(id) = self.roll_chess(lvl, None, None, Some(&f), false, &[]) { list.push(id); }
                        k += 1.0;
                    }
                    if !list.is_empty() { let p = (picks as i64).min(list.len() as i64); self.offer_chess(Some(list), "item", None, Some(p)); }
                }
                "use_equip_spe_goods_equip" => {
                    let n = 1f64.max(bint(params.get("option_count"), 3.0));
                    let picks = 1f64.max(bint(params.get("select_count"), 1.0));
                    if self.defer_offer("item", None, Some(picks as i64)) { continue; }
                    let mut list: Vec<IId> = vec![];
                    let mut k = 0.0;
                    while k < n {
                        let cap = 1.max(self.shop.level);
                        let mut cand: Vec<IId> = vec![];
                        for t in 1..=cap { if (t as usize) < 7 { for &id in &self.d.shop_items_by_tier[t as usize] { if !list.contains(&id) { cand.push(id); } } } }
                        if !cand.is_empty() { let i = self.rng_meta.pick_idx(cand.len()).unwrap(); list.push(cand[i]); }
                        k += 1.0;
                    }
                    if !list.is_empty() { let p = (picks as i64).min(list.len() as i64); self.push_item_offer(&list, "item", None, None, Some(p)); }
                }
                "equip_tier_recr_gift" => {
                    let t = match self.piece(target) { Some(p) => p.clone(), None => continue };
                    // a 自选 carrier is refused (chessIsDiy: its slot cannot move to a teammate)
                    if self.d.ch(t.id).is_diy { ev.error = Some("BAD_TARGET"); return; }
                    let tier = self.d.chess_tier(t.id);
                    let n = 1f64.max(bint(params.get("refresh_cnt"), 2.0));
                    let picks = 1f64.max(bint(params.get("choice_cnt"), 1.0));
                    let bonds = self.meta_bonds_uid(target, None);
                    self.destroy_piece(target);
                    if self.defer_offer("item", Some(tier), Some(picks as i64)) { continue; }
                    let mut list: Vec<CId> = vec![];
                    let mut k = 0.0;
                    while k < n {
                        let mut id = None; let mut tt = tier;
                        while tt >= 1 && id.is_none() { let l2 = list.clone(); let f = move |c: CId| !l2.contains(&c); id = self.roll_chess(6, Some(tt), None, Some(&f), false, &[]); tt -= 1; }
                        if let Some(id) = id { list.push(id); }
                        k += 1.0;
                    }
                    if !list.is_empty() { let p = (picks as i64).min(list.len() as i64); self.offer_chess(Some(list), "item", Some(tier), Some(p)); }
                    // co-op (unless SH_COOP_BEACON=0, crate::coop): the original goes to the teammate with the most members of its bonds at the next
                    // round start; solo has no teammate and no gift
                    if let Some(to) = self.most_bond_mate(&bonds) {
                        let names: Vec<&str> = bonds.iter().map(|&b| self.d.bond(b).id.as_str()).collect();
                        let v = json!({"id": format!("gift:{}", item.uid), "key": "effect:builtin_gift", "hidden": true, "battle": false, "params": {"toPlayerId": format!("ai_{}", to), "chessId": self.d.ch(t.id).id, "bonds": names}});
                        self.add_effect(v.as_object().unwrap().clone());
                    }
                }
                "use_equip_reward_same_tier" => {
                    let tid = match self.piece(target) { Some(p) => p.id, None => continue };
                    let base = self.d.base_chess(tid);
                    let mut owned = 0;
                    for v in self.board_views() { if v.kind == Kind::Chess && !self.d.ch(v.id).is_golden && self.d.base_chess(v.id) == base { owned += 1; } }
                    for p in self.hand.iter().chain(self.temp.iter()).flatten() { if p.kind == Kind::Chess && !self.d.ch(p.id).is_golden && self.d.base_chess(p.id) == base { owned += 1; } }
                    if owned >= 2 { self.grant_chess(base, false, false, "item:chess_item_5_03_e"); continue; }
                    if self.defer_draw(Draw::Chess(1)) { continue; }
                    let tier = self.d.chess_tier(tid);
                    let d = self.d;
                    let f = move |c: CId| d.chess_tier(c) == tier;
                    if let Some(id) = self.roll_chess(6, Some(tier), None, Some(&f), true, &[]) { self.grant_chess(id, false, false, "item:chess_item_5_03_e"); }
                }
                "equip_round_start_upgrade_char" => {
                    let tid = self.piece(target).map(|p| p.id).unwrap_or(0);
                    if self.d.ch(tid).is_golden { ev.error = Some("BAD_TARGET"); return; }
                    ev.keep = true;
                }
                "use_equip_upgrade_char" => {
                    let tid = self.piece(target).map(|p| p.id).unwrap_or(0);
                    if self.d.ch(tid).is_golden { ev.error = Some("BAD_TARGET"); return; }
                    self.promote(target);
                }
                "equip_destory_skill_pool" => {
                    let name = params.get("choice_event").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).unwrap_or("skill_change_1").to_string();
                    if self.defer_draw(Draw::Command) { continue; }
                    self.open_skill_change_draft(&name);
                }
                "equip_use_main_bond" => {
                    if self.defer_draw(Draw::Shop) { continue; }
                    let first = self.meta_bonds_uid(target, None).first().copied();
                    let max_tier = self.shop.level;
                    let n = self.shop.slots.len();
                    let chess_count = self.d.shop_slots(max_tier).0 as usize;
                    let mut used: Vec<CId> = vec![];
                    for i in 0..n {
                        if i >= chess_count {
                            let id = self.roll_item_id(None, None, max_tier, 6, &[]);
                            self.set_shop_slot(i, id.map(|x| (Kind::Item, x, None, None)));
                            continue;
                        }
                        let u2 = used.clone();
                        let f = move |c: CId| !u2.contains(&c);
                        let mut id = if let Some(b) = first { self.roll_chess(max_tier, None, Some(b), Some(&f), false, &[]) } else { None };
                        if id.is_none() { let u3 = used.clone(); let f2 = move |c: CId| !u3.contains(&c); id = self.roll_chess(max_tier, None, None, Some(&f2), false, &[]); }
                        if id.is_none() { id = self.roll_chess(max_tier, None, None, None, false, &[]); }
                        if let Some(x) = id { used.push(x); }
                        self.set_shop_slot(i, id.map(|x| (Kind::Chess, x, None, None)));
                    }
                }
                "equip_use_deploy" => {
                    let v = bint(params.get("count"), 9.0);
                    if v > self.deploy_cap_min as f64 { self.deploy_cap_min = (v as i64).min(12); }
                }
                _ => {}
            }
        }
    }
    /// 卫戍推荐信 prep_end_act_bond
    fn item_prep_end_act_bond(&mut self, item: &Piece, holder: u32) {
        let n = 1f64.max(bint(self.d.it(item.id).raw.get("params").and_then(|p| p.get("count")), 1.0));
        for b in self.meta_bonds_uid(holder, None) { self.add_layers(b, n, true, "item"); }
    }
}
