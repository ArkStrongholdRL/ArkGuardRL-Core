//! effectsMeta.js garrison traversal and server/sim/content/garrisons/meta.js handlers.
//! rules.rs resolves timing and layers.rs handles the decoded layer effects.
use super::{bnum, context::ids, dispatch::MAX_DEPTH, modify_price, BView};
use crate::data::{BId, CId, Garrison, IId};
use crate::ev::{Ev, Hook};
use crate::game::{Draw, Game, Key, Kind, Loc, Piece, HAND_SIZE};
use crate::jsv;
use serde_json::{json, Value};

fn has_key(bb: &Value, k: &str) -> bool { bb.as_object().map(|o| o.contains_key(k)).unwrap_or(false) }
fn text_cap(desc: &str) -> Option<f64> {
    let i = desc.find("至多为")?;
    let rest = &desc[i + "至多为".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() { None } else { digits.parse().ok() }
}

impl Game<'_> {
    pub(crate) fn sell_price_change(&self, g: &Garrison, piece: &Piece) -> (f64, f64, f64) {
        let bb = &g.bb;
        let cur_meta = &self.piece(piece.uid).unwrap_or(piece).meta;
        let cur = cur_meta.get("sellPrice").and_then(|x| x.as_f64()).filter(|x| x.is_finite()).unwrap_or_else(|| self.d.sell_price(piece.id));
        let sb = cur_meta.get("sellBonus").and_then(|x| x.as_f64()).filter(|x| *x != 0.0 && !x.is_nan()).unwrap_or(0.0);
        let mut add = bnum(bb.get("count"), 0.0);
        if has_key(bb, "max") { add = add.min(0f64.max(bnum(bb.get("max"), 0.0) - sb)); }
        add = add.max(0.0);
        let mut next = cur + add;
        if let Some(cap) = text_cap(&g.desc) { next = cap.min(next); }
        if next < cur { next = cur; }
        (cur, sb, next)
    }

    pub(crate) fn upgrade_key(&self, g: &Garrison, piece: &Piece) -> String {
        let key = &g.effect_key;
        let base = self.d.base_chess(piece.id);
        format!("garrison:upgrade:{}:{}", self.d.ch(base).id, key)
    }

    pub(crate) fn upgrade_reward(&self, g: &Garrison, ck: &str, extra: i64) -> f64 {
        let bb = &g.bb;
        let fired = self.counter(ck).floor().max(0.0) + extra as f64;
        let base_n = bnum(bb.get("count"), 0.0); let delta = bnum(bb.get("delta_count"), 0.0);
        let cap = base_n + if has_key(bb, "max_count") { bnum(bb.get("max_count"), 0.0) } else { f64::INFINITY };
        let interval = 1f64.max(bnum(bb.get("n"), 1.0).floor());
        0f64.max((base_n + (fired / interval).floor() * delta).min(cap))
    }

    /// refreshPieces: board chess (reading order) then hand chess, with where each stood
    pub(super) fn refresh_pieces(&self) -> Vec<(Piece, &'static str)> {
        let mut out = vec![];
        for k in self.board.order() { let p = self.board.get(k).unwrap(); if p.kind == Kind::Chess { out.push((p.clone(), "board")); } }
        for p in self.hand.iter().flatten() { if p.kind == Kind::Chess { out.push((p.clone(), "hand")); } }
        out
    }

    /// _garrisons(ps, hook, ev, refreshed)
    /// _garrisons (Match.dispatch, EffectDispatcher.dispatch, _garrisons, run, _call, the handler) (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub(super) fn run_garrisons(&mut self, hook: Hook, ev: &mut Ev, refreshed: Option<Vec<(Piece, &'static str)>>) { self.jsf_in(6, false); let r = self.run_garrisons_js(hook, ev, refreshed); self.jsf_out(6, false); r }
    fn run_garrisons_js(&mut self, hook: Hook, ev: &mut Ev, refreshed: Option<Vec<(Piece, &'static str)>>) {
        if hook == Hook::Gain || hook == Hook::Sold {
            if let Some(p) = ev.piece.clone() { if p.kind == Kind::Chess { self.run_piece_garrisons(&p, if hook == Hook::Gain { "gained" } else { "sold" }, hook, ev); } }
            return;
        }
        if hook == Hook::Price {
            if let Some(s) = ev.slot.clone() { if s.kind == Kind::Chess {
                let p = Piece { uid: 0, kind: Kind::Chess, id: s.id, items: vec![], count: None, owner_uid: None, pool_copies: 0, bought_round: 0, meta: Default::default(), dir: None, defer_merge: false, pending_fusion: false, merged_into: None };
                self.run_piece_garrisons(&p, "shop", hook, ev);
            } }
            return;
        }
        if !matches!(hook, Hook::PrepStart | Hook::RoundStart | Hook::PrepEnd | Hook::Refresh | Hook::BattleResult) { return; }
        if let Some(list) = refreshed {
            for (snap, area) in list {
                match self.find(snap.uid) {
                    Some(l @ (Loc::Board(_) | Loc::Hand(_))) => { let p = self.at(l).clone(); self.run_piece_garrisons(&p, l.area(), hook, ev); }
                    Some(_) => {}
                    None => { if let Some(m) = self.merged_pieces.iter().find(|x| x.uid == snap.uid).cloned() { self.run_piece_garrisons(&m, area, hook, ev); } }
                }
            }
            return;
        }
        // SH_LIVE_LAYERS toplayer (crate::livefix::TOPLAYER, 2026-12-14): the real game runs the 休整期结束时 traits in its piece
        // order — the 整备区 first (slot 0 → 9), then the board from the lowest row, left to right (the server's position code
        // ascending: 整备区 -9…0, board (row − 7) << 16 | col). Evidence (official-game prep ends of 12-13 / 12-14, re-done
        // in the engine from the game's state), the traits that read the layers others add (夏栎 / 星源, the most-layer bond):
        //   m06 R13 星源 (整备区) +2 went to 莱塔尼亚 218 over 灵巧 217 — before the board's 隐德来希 +12 灵巧;
        //   m02 R6 夏栎 (整备区) +1 to 精准 20 over 灵巧 19 — before 卡达★ / 淬羽赫默 on the board;
        //   m10 R8 夏栎 (整备区) +1 to 奥术 26 > 灵巧 24, the board's 夏栎 (10,6) +1 to 灵巧 after 隐德来希 (9,3) +12;
        //   m03 R4 / R5, m06 R4 / R5: 夏栎★ +2 to 奇迹 before the 卡达 / 卡达★ (+灵巧) further on — 夏栎★ (10,5) / 卡达
        //   (10,7), (10,4) / (12,5), (10,6) / (11,6), (10,8) / (11,6); m06 R6: 卡达★ (10,5) before 夏栎★ (10,6), but 星源
        //   (整备区) had lifted 奇迹 17 → 19 over 灵巧 16 first, so 夏栎★ still found 奇迹 on top (real 奇迹 +6).
        // The engine's order mismatched all seven (the board's top row first, the 整备区 last); this order matches all 269 prep ends.
        // Off (0.4.1 order): the board top row first (board.js boardOrder), then the 整备区.
        if hook == Hook::PrepEnd && crate::livefix::on(crate::livefix::TOPLAYER) {
            for i in 0..HAND_SIZE {
                let p = match &self.hand[i] { Some(p) if p.kind == Kind::Chess => p.clone(), _ => continue };
                self.run_piece_garrisons(&p, "hand", hook, ev);
            }
            let snapshot: Vec<Piece> = self.board_pos_order().into_iter().map(|k| self.board.get(k).unwrap().clone()).filter(|p| p.kind == Kind::Chess).collect();
            for p in snapshot {
                let live = self.piece(p.uid).cloned().unwrap_or(p);
                self.run_piece_garrisons(&live, "board", hook, ev);
            }
            return;
        }
        let snapshot: Vec<Piece> = self.board.order().into_iter().map(|k| self.board.get(k).unwrap().clone()).filter(|p| p.kind == Kind::Chess).collect();
        for p in snapshot {
            let live = self.piece(p.uid).cloned().unwrap_or(p);
            self.run_piece_garrisons(&live, "board", hook, ev);
        }
        for i in 0..HAND_SIZE {
            let p = match &self.hand[i] { Some(p) if p.kind == Kind::Chess => p.clone(), _ => continue };
            self.run_piece_garrisons(&p, "hand", hook, ev);
        }
    }
    /// SH_LIVE_LAYERS toplayer: the board keys in the real game's position-code order (lowest row first, then column)
    fn board_pos_order(&self) -> Vec<Key> {
        let mut ks: Vec<Key> = self.board.v.iter().map(|x| x.0).collect();
        ks.sort();
        ks
    }
    #[cfg(feature = "legacy-tools")]
    fn prep_balances(&self) -> [f64; 6] {
        let pieces = self.hand.iter().chain(&self.temp).flatten().chain(self.board.v.iter().map(|x| &x.1));
        let items = pieces.map(|p| p.items.len() + usize::from(p.kind == Kind::Item)).sum::<usize>();
        [self.layers.iter().map(|x| x.1).sum(), self.rc.gained_chess as f64,
         self.shop.free_refreshes as f64, self.shop.bond_refresh.iter().map(|x| x.1).sum::<i64>() as f64,
         items as f64, self.funds + self.pending_funds]
    }
    fn run_piece_garrisons(&mut self, piece: &Piece, area: &'static str, hook: Hook, ev: &mut Ev) {
        for gid in &self.d.ch(piece.id).garrisons {
            let Some(g) = self.d.garrison(gid) else { continue };
            if g.hook != Some(hook) || (area == "hand" && g.board_only) { continue; }
            let repeat = if hook == Hook::Gain { self.invest_repeat() } else { 1 };
            #[cfg(feature = "legacy-tools")]
            let before = (hook == Hook::PrepStart && area == "board" && ev.prep_credit.is_some()
                && crate::placement::positional::next_trigger(g)).then(|| self.prep_balances());
            for _ in 0..repeat { self.garrison_handler(g, piece, None, ev); }
            #[cfg(feature = "legacy-tools")]
            if let (Some(old), Some(rows)) = (before, ev.prep_credit.as_mut()) {
                // Nested Gain handlers are part of this source, never a second label.
                let mut delta = self.prep_balances();
                for (v,b) in delta.iter_mut().zip(old) { *v -= b; }
                rows.push(json!({"unit":self.d.ch(piece.id).id, "uid":piece.uid, "effect":gid,"delta":delta}));
            }
        }
    }
    /// triggerGarrisons(piece, eventType, { asPiece })
    pub fn trigger_garrisons(&mut self, uid: u32, event_type: &str, as_uid: Option<u32>) -> i64 {
        let piece = match self.piece(uid) { Some(p) if p.kind == Kind::Chess => p.clone(), _ => return 0 };
        let Some(hook) = Hook::retrigger(event_type) else { return 0 };
        if self.dispatch_depth >= MAX_DEPTH { return 0; }
        let as_piece = match as_uid { Some(a) => match self.piece(a) { Some(p) if p.kind == Kind::Chess => Some(p.clone()), _ => return 0 }, None => None };
        let selfp = as_piece.as_ref().unwrap_or(&piece);
        let copied = as_piece.as_ref().map(|_| &piece);
        let mut n = 0;
        self.dispatch_depth += 1;
        for gid in &self.d.ch(piece.id).garrisons {
            let Some(g) = self.d.garrison(gid) else { continue };
            // Explicit retriggers count matching source events, even if the handler
            // overrides its normal dispatch time (temporary layer converters).
            if g.source_event != Some(hook) { continue; }
            n += 1;
            if g.hook != Some(hook) { continue; }
            let mut ev = match hook {
                Hook::Gain => Ev { piece: Some(selfp.clone()), kind: Some("chess"), source: Some("trigger".into()), ..Default::default() },
                Hook::Sold => Ev { piece: Some(selfp.clone()), gain: 0.0, ..Default::default() },
                Hook::Refresh => Ev { free: true, price: 0.0, trigger: true, ..Default::default() },
                _ => Ev { round: Some(self.round), trigger: true, ..Default::default() },
            };
            let repeat = if hook == Hook::Gain { self.invest_repeat() } else { 1 };
            for _ in 0..repeat { self.garrison_handler(g, selfp, copied, &mut ev); }
        }
        self.dispatch_depth -= 1;
        n
    }

    fn garrison_handler(&mut self, g: &Garrison, piece: &Piece, copied_from: Option<&Piece>, ev: &mut Ev) {
        let key = g.effect_key.as_str();
        if let Some(layer) = &g.layer {
            return self.grant_layers(g, layer, piece, copied_from);
        }
        let bb = &g.bb;
        let bbs = &g.raw["bbStr"];
        let ra = g.require_active;
        let key_s = format!("garrison:{}", key);
        match key {
            "SERVER_ADD_BOND_ACTIVATED_MOST_LAYER" => {
                // SH_LIVE_LAYERS toplayer (crate::livefix::TOPLAYER): a tie goes to the bond met first on the board in the real game's
                // piece order (lowest row first, left to right; each operator's bonds in their order), the rest after in bond id
                // order. Evidence (official-game prep ends), the three ties seen (no layers before the prep end): m03 R4 灵巧 = 奇迹,
                // 星极 (9,3) first → 奇迹 (real); m06 R4 灵巧 = 奇迹, 复奏 (10,5) before 云迹 (10,7) / 卡达 (11,6) → 奇迹;
                // m06 R3 助力 = 奇迹, 星源 (10,4) 助力 before its 奇迹 → 助力 (real 助力 +5 = 2 + 夏栎 1 + 星源 2). Off: the earlier bond id.
                let order: Vec<BId> = if crate::livefix::on(crate::livefix::TOPLAYER) {
                    let mut o: Vec<BId> = vec![];
                    for k in self.board_pos_order() {
                        let p = match self.board.get(k) { Some(p) if p.kind == Kind::Chess => p.uid, _ => continue };
                        for b in self.meta_bonds_uid(p, None) { if !o.contains(&b) { o.push(b); } }
                    }
                    for &b in &self.d.bond_ids { if !o.contains(&b) { o.push(b); } }
                    o
                } else { self.d.bond_ids.clone() };
                let mut best = None; let mut bl = -1.0;
                // topActiveBondMeta (0.4.1: a 规程 noStack bond is never the top one)
                for b in order { if !self.bond_active(b) || self.d.no_layers(b) { continue; } let l = self.layers_of(b); if l > bl { bl = l; best = Some(b); } }
                if let Some(b) = best { self.add_layers(b, bnum(bb.get("count"), 0.0), true, &key_s); }
            }
            "SERVER_ADD_BOND_IN_HAND" => {
                let n = bnum(bb.get("count"), 0.0);
                for i in 0..HAND_SIZE {
                    let p = match &self.hand[i] { Some(p) if p.kind == Kind::Chess => p.clone(), _ => continue };
                    for b in self.meta_bonds_uid(p.uid, Some(&p)) { if self.bond_active(b) { self.add_layers(b, n, true, &key_s); } }
                }
            }
            "SERVER_ADD_BOND_ROUND_COIN_COST" => {
                let per = 1f64.max(bnum(bb.get("count"), 1.0));
                let spent = crate::jsmath::to_i32(self.rc.spent) as f64;
                let mut n = (spent / per).floor() * bnum(bb.get("layer"), 0.0);
                if has_key(bb, "max") { n = n.min(bnum(bb.get("max"), 0.0)); }
                self.add_all(&ids(bbs.get("bond")), n, ra);
            }
            "SERVER_ADD_REFRESH_CNT_MULTIPLIER_BOND_LAYER" => {
                let mut n = self.rc.refreshes as f64 * bnum(bb.get("multiplier"), 0.0);
                if bnum(bb.get("max_layer"), 0.0) > 0.0 { n = n.min(bnum(bb.get("max_layer"), 0.0)); }
                self.add_all(&ids(bbs.get("bond")), n, ra);
            }
            "SERVER_GAIN_BOND_LAYER_BY_REFRESH_CNT" => {
                if ev.trigger { return; }
                if piece.uid == 0 { return; }
                let k = "garrison:SERVER_GAIN_BOND_LAYER_BY_REFRESH_CNT:refreshes";
                if self.inc_piece_counter(piece.uid, k, piece) != bnum(bb.get("refresh_cnt"), 1.0) { return; }
                self.add_all(&ids(bbs.get("bond")), bnum(bb.get("layer"), 0.0), ra);
            }
            "SERVER_CHESS_PRICE" => {
                if let Some(p) = bb.get("price").and_then(|x| x.as_f64()) { if p.is_finite() { modify_price(ev, -p); } }
            }
            "SERVER_GAIN_EQUIP" => {
                let it = match bbs.get("chess").and_then(|x| x.as_str()).and_then(|s| self.d.iid(s)) { Some(i) => i, None => return };
                let n = 10f64.min(bnum(bb.get("count"), 1.0));
                let mut i = 0.0; while i < n { self.grant_item(it, false, &key_s); i += 1.0; }
            }
            "SERVER_GAIN_FREE_REFRESH_COUNT" => { self.grant_free_refresh(bnum(bb.get("count"), 1.0)); }
            "SERVER_POOL_EQUIP" => {
                if self.defer_draw(Draw::Items(bnum(bb.get("count"), 1.0).ceil().clamp(0.0, 10.0) as usize)) { return; }
                let golden = g.id.ends_with("_b");
                let pool = bbs.get("pool").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let n = 10f64.min(bnum(bb.get("count"), 1.0));
                let mut i = 0.0; while i < n { if let Some(id) = self.roll_equip(&pool, golden) { self.grant_item(id, true, &key_s); } i += 1.0; }
            }
            "SERVER_POOL_CHAR" => {
                let (_, me) = self.self_view(piece);
                if !self.row_condition(g, me, copied_from, piece) { return; }
                let pool = bbs.get("pool").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let n = 10f64.min(bnum(bb.get("count"), 1.0));
                let mut i = 0.0;
                if self.defer_draw(Draw::Chess(n.ceil() as usize)) { return; }
                while i < n { if let Some((Kind::Chess, id, golden)) = self.roll_pool(&pool) { self.grant_chess(id, golden, true, &key_s); } i += 1.0; }
            }
            "SERVER_MOST_BOND" => {
                let (live, me) = self.self_view(piece);
                if !self.row_condition(g, me, copied_from, piece) { return; }
                // Count-only bonds have no operators to draw (upstream f53a69e4).
                let mut best: Vec<BId> = vec![]; let mut bc = 0.0;
                for &b in &self.d.bond_ids {
                    if self.d.bond(b).raw.get("countMode").and_then(|x| x.as_str()) == Some("BOARD_ALL_CHESS") { continue; }
                    let c = self.bond_count(b);
                    if c > bc { bc = c; best = vec![b]; } else if c == bc && c > 0.0 { best.push(b); }
                }
                if !best.is_empty() && self.defer_draw(Draw::Chess(1)) { return; }
                let order = if best.len() > 1 { let mut v = best.clone(); self.rng_meta.shuffle(&mut v); v } else { best };
                let no_self = g.desc.contains("自身除外") || g.desc.contains("无法获得自身");
                let _ = me; let self_base = if no_self { Some(self.d.base_chess(live.id)) } else { None };
                let max_tier = 1.max(6.min(self.shop.level));
                for bond in order {
                    let d = self.d;
                    let f = move |c: CId| self_base.map(|s| d.base_chess(c) != s).unwrap_or(true);
                    let id = self.roll_chess(max_tier, None, Some(bond), if self_base.is_some() { Some(&f) } else { None }, false, &[]);
                    if let Some(id) = id { if self.grant_chess(id, false, true, &key_s).is_some() { return; } }
                }
            }
            "SERVER_ONCE_GOLD" => { self.add_pending_funds(bnum(bb.get("count"), 0.0)); }
            "SERVER_SELL_CHESS_GAIN_SPECIAL_GOODS" => {
                let pool_id = bbs.get(&format!("pool{}", self.shop.level)).and_then(|x| x.as_str()).filter(|s| !s.is_empty()).or_else(|| bbs.get("max_pool").and_then(|x| x.as_str())).unwrap_or("").to_string();
                let pool = self.d.file("choices").and_then(|c| c.get("pools")).and_then(|p| p.get(&pool_id)).cloned();
                let tier = pool.as_ref().and_then(|p| jsv::int_of(p.get("tier")));
                if self.defer_offer(&key_s, tier, None) { return; }
                let count = 1.max(self.d.reward_offer().0);
                let mut list: Vec<CId> = vec![];
                let mut i = 0;
                while i < count * 4 && (list.len() as i64) < count {
                    if let Some((Kind::Chess, id, _)) = self.roll_pool(&pool_id) { if !list.contains(&id) { list.push(id); } }
                    i += 1;
                }
                if !list.is_empty() { self.offer_chess(Some(list), &key_s, tier, None); }
                else if tier.map(|t| t != 0).unwrap_or(false) { self.offer_chess(None, &key_s, tier, None); }
            }
            "SERVER_TRIGGER_ANOTHER" => {
                let event = bbs.get("event").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).unwrap_or("SERVER_GAIN").to_string();
                let (_, me) = self.self_view(piece);
                if bbs.get("scope").and_then(|x| x.as_str()) == Some("front") {
                    let me = match me { Some(m) => m, None => return };
                    if let Some(f) = self.front_piece(&me, 1) { if f.kind == Kind::Chess && f.uid != me.uid { self.trigger_garrisons(f.uid, &event, None); } }
                    return;
                }
                let self_uid = self.find(piece.uid).map(|_| piece.uid);
                let mut cands: Vec<BView> = self.board_views().into_iter().filter(|p| p.kind == Kind::Chess && Some(p.uid) != self_uid && self.has_event(p.id, &event)).collect();
                cands.sort_by(|a, b| b.r.cmp(&a.r).then(b.c.cmp(&a.c)));
                if let Some(c) = cands.first() { self.trigger_garrisons(c.uid, &event, None); }
            }
            "SERVER_TRIGGER_FRONT_COUNT" => {
                let (_, me) = self.self_view(piece);
                let me = match me { Some(m) => m, None => return };
                let event = bbs.get("event").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).unwrap_or("SERVER_GAIN").to_string();
                let n = 8f64.min(bnum(bb.get("count"), 1.0));
                let mut k = 1.0;
                while k <= n {
                    if let Some(f) = self.front_piece(&me, k as i32) { if f.kind == Kind::Chess && f.uid != me.uid { self.trigger_garrisons(f.uid, &event, None); } }
                    k += 1.0;
                }
            }
            "SERVER_FRONT_SAME_EFFECT_PREP_FIN" => {
                let (_, me) = self.self_view(piece);
                let me = match me { Some(m) => m, None => return };
                let mut target = self.front_piece(&me, 1);
                let mut i = 0;
                while i < 8 {
                    let t = match target { Some(t) if t.kind == Kind::Chess => t, _ => break };
                    let gs: Vec<String> = self.d.ch(t.id).garrisons.iter().filter_map(|x| self.d.garrison(x)).filter(|x| x.raw.get("eventType").and_then(|e| e.as_str()) == Some("SERVER_PREP_FIN")).map(|x| x.effect_key.clone()).collect();
                    if gs.is_empty() { return; }
                    if !gs.iter().all(|k| k == "SERVER_FRONT_SAME_EFFECT_PREP_FIN") { break; }
                    target = self.front_piece(&t, 1);
                    i += 1;
                }
                let t = match target { Some(t) if t.kind == Kind::Chess && t.uid != me.uid => t, _ => return };
                self.trigger_garrisons(t.uid, "SERVER_PREP_FIN", Some(me.uid));
            }
            "SERVER_SELF_SELL_PRICE_DELTA" => {
                let (_, me) = self.self_view(piece);
                if me.is_none() { return; }
                let (cur, sb, next) = self.sell_price_change(g, piece);
                if let Some(p) = self.piece_mut(piece.uid) {
                    p.meta.insert("sellBonus".into(), json!(sb + (next - cur)));
                    p.meta.insert("sellPrice".into(), json!(next));
                }
            }
            "SERVER_SELF_SELL_PRICE_FIXED" => {
                let price = bnum(bb.get("price"), 0.0);
                if let Some(p) = self.piece_mut(piece.uid) {
                    p.meta.insert("sellPrice".into(), json!(price));
                    p.meta.insert("sellBonus".into(), json!(0));
                    p.meta.insert("sellFixed".into(), json!(true));
                }
            }
            "SERVER_GAIN_RANDOM_EQUIP" => {
                if self.defer_draw(Draw::Items(bnum(bb.get("count"), 1.0).ceil().clamp(0.0, 10.0) as usize)) { return; }
                let cnt = if has_key(bb, "count") { bnum(bb.get("count"), 1.0) } else { 1.0 }; // 0.4.1: no 两 / 二 text rule
                let n = 10f64.min(cnt.max(0.0));
                let mut i = 0.0;
                while i < n { let lvl = self.shop.level; if let Some(id) = self.roll_item_id(None, None, lvl, 6, &[]) { self.grant_item(id, true, &key_s); } i += 1.0; }
            }
            "SERVER_GAIN_SPECIAL_REFRESH_BOND_CHAR" => {
                let count = bnum(bb.get("count"), 1.0);
                if let Some(b) = bbs.get("bond").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
                    if count > 0.0 { let n = count.trunc(); if n > 0.0 { if let Some(bi) = self.d.bid(b) { self.shop.bond_refresh.push((bi, n as i64)); } } }
                }
            }
            "SERVER_UPGRADE_SELF_EQUIP" => {
                let (_, me) = self.self_view(piece);
                if me.is_none() { return; }
                let items: Vec<(u32, IId)> = self.piece(piece.uid).map(|p| p.items.iter().map(|x| (x.uid, x.id)).collect()).unwrap_or_default();
                for (iu, iid) in items {
                    let rec = self.d.it(iid);
                    if rec.is_golden { continue; }
                    let next = rec.raw.get("upgradeChessId").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).or_else(|| rec.raw.get("goldenId").and_then(|x| x.as_str()).filter(|s| !s.is_empty())).and_then(|s| self.d.iid(s));
                    let next = match next { Some(n) => n, None => continue };
                    if let Some(p) = self.piece_mut(iu) { p.id = next; }
                    if !self.unequip_direct(iu) { if let Some(p) = self.piece_mut(iu) { p.id = iid; } }
                }
            }
            "SERVER_ADD_BOND_UPGRADE_LAYER" | "SERVER_GAIN_FREE_REFRESH_UPGRADE_COUNT" => {
                let ck = self.upgrade_key(g, copied_from.unwrap_or(piece));
                let give = self.upgrade_reward(g, &ck, 0);
                self.inc_counter(&ck, 1.0);
                if give > 0.0 { if key == "SERVER_ADD_BOND_UPGRADE_LAYER" { self.add_all(&ids(bbs.get("bond")), give, ra); } else { self.grant_free_refresh(give); } }
            }
            "SERVER_ADD_ACTIVATED_BOND_BY_ALIVE_CHAR" => {
                // the empty battle: every fielded operator ends alive (unitsEnd of chess records)
                let living = self.battle_living_chess as f64;
                if !(living > 0.0) { return; }
                let counted = if has_key(bb, "max_count") { living.min(bnum(bb.get("max_count"), 0.0)) } else { living };
                let n = counted * bnum(bb.get("count"), 0.0);
                if !(n > 0.0) { return; }
                let listed = ids(bbs.get("bond"));
                let bonds: Vec<BId> = if listed.len() == 1 && listed[0] == "SELF" { self.meta_bonds_uid(piece.uid, Some(piece)).into_iter().filter(|&b| self.bond_active(b)).collect() }
                    else { listed.iter().filter_map(|b| self.d.bid(b)).filter(|&b| self.bond_active(b)).collect() };
                self.add_all_b(&bonds, n, true);
            }
            "SERVER_CONVERT_TEMP_BOND" => {
                // the last battle's temporary layers (real battles; none after an empty one), at onPrepStart
                let bond = match bbs.get("bond").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) { Some(b) => b.to_string(), None => return };
                let n = bnum(bb.get("count"), 0.0);
                if !(n > 0.0) { return; }
                let take = self.convert_temp_layers(&bond, n);
                if take > 0.0 { if let Some(bi) = self.d.bid(&bond) { self.add_layers(bi, take, false, ""); } }
            }
            "SERVER_CONVERT_TEMP_BOND_BY_BOND_CHAR" => {
                // bond: the temp pool; bond2 (else bond): the on-board operators counted; count per such operator
                let pool = match bbs.get("bond").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) { Some(b) => b.to_string(), None => return };
                let filter = bbs.get("bond2").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string()).unwrap_or_else(|| pool.clone());
                let fb = self.d.bid(&filter);
                let members = self.board_views().into_iter().filter(|v| v.kind == Kind::Chess).filter(|v| fb.map(|f| self.meta_bonds_uid(v.uid, None).contains(&f)).unwrap_or(false)).count() as f64;
                let want = members * bnum(bb.get("count"), 0.0);
                if !(want > 0.0) { return; }
                let take = self.convert_temp_layers(&pool, want);
                if take > 0.0 { if let Some(bi) = self.d.bid(&pool) { self.add_layers(bi, take, false, ""); } }
            }
            "SERVER_ADD_BOND_BOARD_SELL_PRICE" => {
                // Each listed bond gets the same capped total, subject to its own activation (811854b8).
                let bonds = ids(bbs.get("bond"));
                if bonds.is_empty() { return; }
                let mut sum = 0.0;
                for v in self.board_views() { if v.kind == Kind::Chess { sum += self.piece(v.uid).map(|p| self.sell_price_of(p)).unwrap_or(0.0); } }
                let mut n = sum * bnum(bb.get("multi"), 1.0);
                if has_key(bb, "max") { n = n.min(bnum(bb.get("max"), 0.0)); }
                if n > 0.0 { for b in &bonds { if let Some(bi) = self.d.bid(b) { self.add_layers(bi, n, ra, &key_s); } } }
                return;
            }
            "SERVER_ADD_BOND_BOARD_EQUIP_CHAR" => {
                let bonds = ids(bbs.get("bond"));
                let n = bnum(bb.get("count"), 0.0);
                if !(n > 0.0) || bonds.is_empty() { return; }
                for v in self.board_views() {
                    if v.kind != Kind::Chess { continue; }
                    if self.piece(v.uid).map(|p| p.items.is_empty()).unwrap_or(true) { continue; }
                    self.add_all(&bonds, n, ra);
                }
            }
            _ => {}
        }
    }
    pub(crate) fn has_event(&self, c: CId, event: &str) -> bool { self.d.ch(c).garrisons.iter().filter_map(|x| self.d.garrison(x)).any(|g| g.raw.get("eventType").and_then(|e| e.as_str()) == Some(event)) }
    pub(super) fn same_row_count(&self, me: Option<BView>) -> i64 { match me { Some(m) => self.board_views().into_iter().filter(|p| p.kind == Kind::Chess && p.r == m.r).count() as i64, None => 0 } }
    pub(super) fn row_condition(&self, g: &Garrison, me: Option<BView>, copied_from: Option<&Piece>, piece: &Piece) -> bool {
        let Some(min) = g.same_row else { return true };
        if let Some(from) = copied_from {
            let me_id = me.map(|m| m.id).unwrap_or(piece.id);
            if g.source_event == Some(Hook::PrepStart) && self.d.ch(me_id).char_id.as_deref() == Some("char_128_plosis") && matches!(self.d.ch(from.id).char_id.as_deref(), Some("char_474_glady") | Some("char_2026_yu")) { return true; }
        }
        self.same_row_count(me) as f64 >= min
    }
    fn roll_equip(&mut self, pool_id: &str, golden: bool) -> Option<IId> {
        let pool = self.d.file("choices").and_then(|c| c.get("pools")).and_then(|p| p.get(pool_id)).cloned();
        if golden {
            if let Some(p) = &pool {
                if let (Some(w), Some(gw)) = (p.get("weighted").and_then(|x| x.as_array()), p.get("goldenWeights").and_then(|x| x.as_array())) {
                    if gw.len() == w.len() {
                        let pairs: Vec<(IId, f64)> = w.iter().enumerate().filter_map(|(i, x)| { let id = self.d.iid(x.get(0)?.as_str()?)?; let wt = bnum(gw.get(i), 0.0).max(0.0); if wt > 0.0 { Some((id, wt)) } else { None } }).collect();
                        let total: f64 = pairs.iter().map(|x| x.1).sum();
                        if total > 0.0 {
                            let mut r = self.rng_meta.next() * total;
                            for &(id, wt) in &pairs { r -= wt; if r < 0.0 { return Some(id); } }
                            return pairs.last().map(|x| x.0);
                        }
                    }
                }
            }
        }
        match self.roll_pool(pool_id) { Some((Kind::Item, id, _)) => Some(id), _ => None }
    }
}
