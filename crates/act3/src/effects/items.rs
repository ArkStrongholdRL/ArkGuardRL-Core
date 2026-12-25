//! Equipment rules from builtinMeta.js. The item table supplies family IDs and
//! per-variant parameters. Keep rule dispatch independent of item numbering.
use super::*;
use crate::data::{Data, Item};
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
enum ItemRule {
    RandomCoin,
    BondLayer,
    TakeShop,
    RoundCoin,
    FirstBondChar,
    NextGold,
    PrepEndBond,
    Passbook,
    FirstBondOffer,
    EquipmentOffer,
    RecruitGift,
    SameTier,
    PromoteNextRound,
    PromoteNow,
    SkillDraft,
    MainBondShop,
    DeployCap,
}

static RULES: LazyLock<HashMap<String, ItemRule>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("items.json")).expect("valid equipment rules")
});

fn item_rules(item: &Item) -> impl Iterator<Item = ItemRule> + '_ {
    item.raw
        .get("buffs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|buff| RULES.get(buff.get("key")?.as_str()?).copied())
}

struct Handler {
    source: String,
    rules: Vec<ItemRule>,
    own_family_registered: bool,
    grows_in_hand: bool,
}

pub(crate) struct Handlers(Vec<Handler>);

impl Handlers {
    fn build(items: &[Item]) -> Self {
        // registerBuiltins merges siblings in _a, _b, unsuffixed order. Never
        // iterate a hash map to dispatch effects: the order consumes RNG.
        let mut families = HashMap::<String, Vec<ItemRule>>::new();
        for suffix in ["_a", "_b", ""] {
            for item in items {
                let key = item_key(&item.id);
                if &item.id[key.len()..] != suffix {
                    continue;
                }
                let family = families.entry(key).or_default();
                for rule in item_rules(item) {
                    if !family.contains(&rule) {
                        family.push(rule);
                    }
                }
            }
        }

        Self(
            items
                .iter()
                .map(|item| {
                    let key = item_key(
                        item.raw
                            .get("effectRef")
                            .and_then(Value::as_str)
                            .unwrap_or(&item.id),
                    );
                    let mut rules = families.get(&key).cloned().unwrap_or_default();
                    // mergeHandlers binds a single rule to the family. For multi-rule
                    // families only the actual variant's rules run (博士投影).
                    if rules.len() > 1 {
                        rules.retain(|rule| item_rules(item).any(|own| own == *rule));
                    }
                    Handler {
                        source: format!("item:{key}"),
                        rules,
                        // player/items.js checks the physical family before
                        // consumption. Only dispatch follows effectRef.
                        own_family_registered: families
                            .get(&item_key(&item.id))
                            .is_some_and(|rules| !rules.is_empty()),
                        // PASSBOOK_HOLD scans the concrete item's buffs, independently
                        // of the equip handler inherited from its family.
                        grows_in_hand: item_rules(item).any(|r| r == ItemRule::Passbook),
                    }
                })
                .collect(),
        )
    }
}

impl Data {
    fn item_handler(&self, id: IId) -> &Handler {
        &self
            .item_handlers
            .get_or_init(|| Handlers::build(&self.items))
            .0[id as usize]
    }

    pub(super) fn item_source(&self, id: IId) -> &str {
        &self.item_handler(id).source
    }
}

impl Game<'_> {
    pub fn has_item_handler(&self, id: IId) -> bool {
        self.d.item_handler(id).own_family_registered
    }

    // Snapshot the holder and item IDs before any effect can mutate the field.
    // A holder may have been promoted or removed by the previous handler.
    pub(super) fn run_equipped_items(&mut self, hook: Hook) {
        if !matches!(hook, Hook::PrepEnd | Hook::RoundStart) {
            return;
        }
        let mut pairs = Vec::new();
        for h in self.all_chess() {
            for item in &self.piece(h).unwrap().items {
                pairs.push((h, item.uid));
            }
        }
        for (holder, uid) in pairs {
            let Some(item) = self
                .piece(holder)
                .and_then(|h| h.items.iter().find(|i| i.uid == uid))
            else {
                continue;
            };
            let id = item.id;
            for rule in &self.d.item_handler(id).rules {
                match (hook, rule) {
                    (Hook::PrepEnd, ItemRule::PrepEndBond) => {
                        self.item_prep_end_act_bond(id, holder)
                    }
                    (Hook::RoundStart, ItemRule::PromoteNextRound) => {
                        self.call_guard(|g| {
                            g.destroy_piece(uid);
                            g.promote(holder);
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    /// dispatchItem(item, holder, hook, ev): the item's own handler (onEquip / onDestroy)
    /// Match.dispatchItem (EffectDispatcher.dispatchItem, _call, the handler) (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn dispatch_item(&mut self, item: &Piece, holder: Option<u32>, hook: Hook, ev: &mut Ev) {
        self.jsf_in(4, false);
        let r = self.dispatch_item_js(item, holder, hook, ev);
        self.jsf_out(4, false);
        r
    }
    fn dispatch_item_js(&mut self, item: &Piece, holder: Option<u32>, hook: Hook, ev: &mut Ev) {
        if self.dispatch_depth >= MAX_DEPTH {
            return;
        }
        if self.d.item_handler(item.id).rules.is_empty() {
            return;
        }
        self.dispatch_depth += 1;
        if hook == Hook::Equip {
            self.item_on_equip(item, holder.unwrap(), ev);
        }
        self.dispatch_depth -= 1;
    }

    pub(super) fn passbook_hold(&mut self) {
        let mut walk: Vec<u32> = vec![];
        for p in self.hand.iter().chain(self.temp.iter()).flatten() {
            if p.kind != Kind::Item {
                continue;
            }
            if self.d.item_handler(p.id).grows_in_hand {
                walk.push(p.uid);
            }
        }
        for uid in walk {
            let id = self.piece(uid).unwrap().id;
            let params = self.d.it(id).raw.get("params");
            let delta = bint(params.and_then(|p| p.get("delta")), 1.0);
            let n = 1f64.max(bint(params.and_then(|p| p.get("n")), 1.0));
            let step = delta * n;
            if step != 0.0 {
                self.inc_counter(&format!("passbook:{}", uid), step);
            }
        }
    }

    fn item_on_equip(&mut self, item: &Piece, target: u32, ev: &mut Ev) {
        let rec = self.d.it(item.id);
        let params = &rec.raw["params"];
        let handler = self.d.item_handler(item.id);
        for rule in &handler.rules {
            match rule {
                ItemRule::PrepEndBond => {}
                ItemRule::RandomCoin => {
                    let lo = bint(params.get("min"), 1.0);
                    let hi = lo.max(bint(params.get("max"), lo));
                    let r = self.rng_meta.int(hi - lo + 1.0);
                    self.add_funds(lo + r);
                }
                ItemRule::BondLayer => {
                    let n = bint(params.get("layer"), 3.0);
                    for b in self.meta_bonds_uid(target, None) {
                        self.add_layers(b, n, false, "item");
                    }
                }
                ItemRule::TakeShop => self.take_shop_pieces(params, &handler.source),
                ItemRule::RoundCoin => self.register_round_coin(item, rec, params),
                ItemRule::FirstBondChar => {
                    self.grant_first_bond_char(target, params, &handler.source)
                }
                ItemRule::NextGold => {
                    self.add_pending_funds(bint(params.get("count"), 2.0));
                }
                ItemRule::Passbook => {
                    let grown = self.counter(&format!("passbook:{}", item.uid));
                    let pay = bint(params.get("value"), 0.0) + grown;
                    if pay > 0.0 {
                        self.add_funds(pay);
                    }
                }
                ItemRule::FirstBondOffer => self.offer_first_bond_chars(target, params),
                ItemRule::EquipmentOffer => self.offer_shop_equipment(params),
                ItemRule::RecruitGift => {
                    self.recruit_with_gift(target, item, params, ev);
                    if ev.error.is_some() {
                        return;
                    }
                }
                ItemRule::SameTier => self.grant_same_tier_char(target, &handler.source),
                ItemRule::PromoteNextRound => {
                    let tid = self.piece(target).map(|p| p.id).unwrap_or(0);
                    if self.d.ch(tid).is_golden {
                        ev.error = Some("BAD_TARGET");
                        return;
                    }
                    ev.keep = true;
                }
                ItemRule::PromoteNow => {
                    let tid = self.piece(target).map(|p| p.id).unwrap_or(0);
                    if self.d.ch(tid).is_golden {
                        ev.error = Some("BAD_TARGET");
                        return;
                    }
                    self.promote(target);
                }
                ItemRule::SkillDraft => {
                    let name = params
                        .get("choice_event")
                        .and_then(|x| x.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("skill_change_1")
                        .to_string();
                    self.open_skill_change_draft(&name);
                }
                ItemRule::MainBondShop => self.refresh_main_bond_shop(target),
                ItemRule::DeployCap => {
                    let v = bint(params.get("count"), 9.0);
                    if v > self.deploy_cap_min as f64 {
                        self.deploy_cap_min = (v as i64).min(12);
                    }
                }
            }
        }
    }

    fn take_shop_pieces(&mut self, params: &Value, source: &str) {
        // 0.4.1: grant first; a slot whose chess cannot be gained stays (tried) and does not use up a take
        let n = 1f64.max(bint(params.get("count"), 1.0));
        let mut k = 0.0;
        let mut tried: Vec<usize> = vec![];
        while k < n {
            let idx: Vec<usize> = (0..self.shop.slots.len()).filter(|&i| !tried.contains(&i) && matches!(&self.shop.slots[i], Some(s) if s.kind == Kind::Chess && !s.sold)).collect();
            if idx.is_empty() {
                break;
            }
            let i = idx[self.rng_meta.pick_idx(idx.len()).unwrap()];
            let id = self.shop.slots[i].as_ref().unwrap().id;
            if self.grant_chess(id, false, true, source).is_some() {
                self.set_shop_slot(i, None);
                k += 1.0;
            } else {
                tried.push(i);
            }
        }
    }

    fn register_round_coin(&mut self, item: &Piece, rec: &Item, params: &Value) {
        let n = bint(params.get("count"), 1.0);
        let mut r = serde_json::Map::new();
        r.insert("id".into(), json!(format!("doll:{}", item.uid)));
        r.insert("key".into(), json!("effect:builtin_round_coin"));
        r.insert("name".into(), json!(rec.name));
        r.insert(
            "desc".into(),
            rec.raw.get("desc").cloned().unwrap_or(json!("")),
        );
        r.insert("iconKind".into(), json!("item"));
        r.insert(
            "iconId".into(),
            rec.raw
                .get("iconId")
                .filter(|x| jsv::truthy(Some(x)))
                .cloned()
                .unwrap_or(json!(rec.id)),
        );
        r.insert("battle".into(), json!(false));
        r.insert("params".into(), json!({"count": n}));
        self.add_effect(r);
    }

    fn grant_first_bond_char(&mut self, target: u32, params: &Value, source: &str) {
        let n = 1f64.max(bint(params.get("count"), 1.0));
        if let Some(&first) = self.meta_bonds_uid(target, None).first() {
            let tid = self.piece(target).map(|p| p.id).unwrap_or(0);
            let exempt = vec![self.d.base_chess(tid)];
            // #1088 prefers another operator. An empty roll consumes no RNG.
            let own: Option<String> = if crate::devfix::on(crate::devfix::COMM) {
                self.d.ch(tid).char_id.clone().filter(|c| !c.is_empty())
            } else {
                None
            };
            let mut k = 0.0;
            while k < n {
                let lvl = self.shop.level;
                let mut got = None;
                if let Some(o) = own.as_deref() {
                    let d = self.d;
                    let other = move |c: CId| d.ch(c).char_id.as_deref() != Some(o);
                    got = self.roll_chess(lvl, None, Some(first), Some(&other), false, &exempt);
                }
                if got.is_none() {
                    got = self.roll_chess(lvl, None, Some(first), None, false, &exempt);
                }
                if let Some(id) = got {
                    self.grant_chess(id, false, true, source);
                }
                k += 1.0;
            }
        }
    }

    fn offer_first_bond_chars(&mut self, target: u32, params: &Value) {
        let n = 1f64.max(bint(params.get("option_count"), 3.0));
        let picks = 1f64.max(bint(params.get("select_count"), 1.0));
        let first = match self.meta_bonds_uid(target, None).first() {
            Some(&f) => f,
            None => return,
        };
        let mut list: Vec<CId> = vec![];
        let mut k = 0.0;
        while k < n {
            let lvl = self.shop.level;
            let d = self.d;

            let f = |c: CId| d.ch(c).bonds.contains(&first) && !list.contains(&c);
            if let Some(id) = self.roll_chess(lvl, None, None, Some(&f), false, &[]) {
                list.push(id);
            }
            k += 1.0;
        }
        if !list.is_empty() {
            let p = (picks as i64).min(list.len() as i64);
            self.offer_chess(Some(list), "item", None, Some(p));
        }
    }

    fn offer_shop_equipment(&mut self, params: &Value) {
        let n = 1f64.max(bint(params.get("option_count"), 3.0));
        let picks = 1f64.max(bint(params.get("select_count"), 1.0));
        let mut list: Vec<IId> = vec![];
        let mut k = 0.0;
        while k < n {
            let cap = 1.max(self.shop.level);
            let mut cand: Vec<IId> = vec![];
            for t in 1..=cap {
                if (t as usize) < 7 {
                    for &id in &self.d.shop_items_by_tier[t as usize] {
                        if !list.contains(&id) {
                            cand.push(id);
                        }
                    }
                }
            }
            if !cand.is_empty() {
                let i = self.rng_meta.pick_idx(cand.len()).unwrap();
                list.push(cand[i]);
            }
            k += 1.0;
        }
        if !list.is_empty() {
            let p = (picks as i64).min(list.len() as i64);
            self.push_item_offer(&list, "item", None, None, Some(p));
        }
    }

    fn recruit_with_gift(&mut self, target: u32, item: &Piece, params: &Value, ev: &mut Ev) {
        let t = match self.piece(target) {
            Some(p) => p.clone(),
            None => return,
        };
        // a 自选 carrier is refused (chessIsDiy: its slot cannot move to a teammate)
        if self.d.ch(t.id).is_diy {
            ev.error = Some("BAD_TARGET");
            return;
        }
        let tier = self.d.chess_tier(t.id);
        let n = 1f64.max(bint(params.get("refresh_cnt"), 2.0));
        let picks = 1f64.max(bint(params.get("choice_cnt"), 1.0));
        let bonds = self.meta_bonds_uid(target, None);
        self.destroy_piece(target);
        let mut list: Vec<CId> = vec![];
        let mut k = 0.0;
        while k < n {
            let mut id = None;
            let mut tt = tier;
            while tt >= 1 && id.is_none() {
                let f = |c: CId| !list.contains(&c);
                id = self.roll_chess(6, Some(tt), None, Some(&f), false, &[]);
                tt -= 1;
            }
            if let Some(id) = id {
                list.push(id);
            }
            k += 1.0;
        }
        if !list.is_empty() {
            let p = (picks as i64).min(list.len() as i64);
            self.offer_chess(Some(list), "item", Some(tier), Some(p));
        }
        // co-op (unless SH_COOP_BEACON=0, crate::coop): the original goes to the teammate with the most members of its bonds at the next
        // round start; solo has no teammate and no gift
        if let Some(to) = self.most_bond_mate(&bonds) {
            let names: Vec<&str> = bonds.iter().map(|&b| self.d.bond(b).id.as_str()).collect();
            let v = json!({"id": format!("gift:{}", item.uid), "key": "effect:builtin_gift", "hidden": true, "battle": false, "params": {"toPlayerId": format!("ai_{}", to), "chessId": self.d.ch(t.id).id, "bonds": names}});
            self.add_effect(v.as_object().unwrap().clone());
        }
    }

    fn grant_same_tier_char(&mut self, target: u32, source: &str) {
        let tid = match self.piece(target) {
            Some(p) => p.id,
            None => return,
        };
        let base = self.d.base_chess(tid);
        let mut owned = 0;
        for v in self.board_views() {
            if v.kind == Kind::Chess
                && !self.d.ch(v.id).is_golden
                && self.d.base_chess(v.id) == base
            {
                owned += 1;
            }
        }
        for p in self.hand.iter().chain(self.temp.iter()).flatten() {
            if p.kind == Kind::Chess
                && !self.d.ch(p.id).is_golden
                && self.d.base_chess(p.id) == base
            {
                owned += 1;
            }
        }
        if owned >= 2 {
            self.grant_chess(base, false, false, source);
            return;
        }
        let tier = self.d.chess_tier(tid);
        let d = self.d;
        let f = move |c: CId| d.chess_tier(c) == tier;
        if let Some(id) = self.roll_chess(6, Some(tier), None, Some(&f), true, &[]) {
            self.grant_chess(id, false, false, source);
        }
    }

    fn refresh_main_bond_shop(&mut self, target: u32) {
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
            let f = |c: CId| !used.contains(&c);
            let mut id = if let Some(b) = first {
                self.roll_chess(max_tier, None, Some(b), Some(&f), false, &[])
            } else {
                None
            };
            if id.is_none() {
                id = self.roll_chess(max_tier, None, None, Some(&f), false, &[]);
            }
            if id.is_none() {
                id = self.roll_chess(max_tier, None, None, None, false, &[]);
            }
            if let Some(x) = id {
                used.push(x);
            }
            self.set_shop_slot(i, id.map(|x| (Kind::Chess, x, None, None)));
        }
    }

    /// 卫戍推荐信 prep_end_act_bond
    fn item_prep_end_act_bond(&mut self, id: IId, holder: u32) {
        let n = 1f64.max(bint(
            self.d.it(id).raw.get("params").and_then(|p| p.get("count")),
            1.0,
        ));
        for b in self.meta_bonds_uid(holder, None) {
            self.add_layers(b, n, true, "item");
        }
    }
}
