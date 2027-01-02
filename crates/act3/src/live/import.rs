//! Rebuild a prep seat from the Harness ScreenState.
use super::{flag, int, list, num, text, wave, Res};
use crate::data::Data;
use crate::diy::{BringSt, DiyPick, ViewGuard};
use crate::env::Shared;
use crate::game::*;
use crate::jsv;
use crate::waves::Pick;
use serde_json::{json, Value};

pub(super) fn chess(d: &Data, id: &str) -> Res<u16> { d.cid(id).ok_or_else(|| format!("unknown operator {id}")) }
fn item(d: &Data, id: &str) -> Res<u16> { d.iid(id).ok_or_else(|| format!("unknown item {id}")) }
pub(super) fn kind_id(d: &Data, v: &Value) -> Res<(Kind, u16)> {
    let id = text(v, "id").ok_or("a piece without id")?;
    match text(v, "kind") {
        Some("chess") => Ok((Kind::Chess, chess(d, id)?)),
        Some("item") => Ok((Kind::Item, item(d, id)?)),
        Some("token") => Ok((Kind::Token, *d.token_ix.get(id).ok_or_else(|| format!("unknown summon {id}"))?)),
        k => Err(format!("{id}: unknown kind {k:?}")),
    }
}

pub(super) fn piece(d: &Data, v: &Value, old: Option<&Piece>, mut item_uid: impl FnMut() -> u32) -> Res<Option<Piece>> {
    if v.is_null() || (flag(v, "occupied") && text(v, "id").is_none()) { return Ok(None); }
    let (kind, id) = kind_id(d, v)?;
    let blank = |uid: u32, kind: Kind, id: u16, bought_round: i64| Piece { uid, kind, id, items: vec![], count: None, owner_uid: None, pool_copies: 0,
        bought_round, meta: Default::default(), dir: None, defer_merge: false, pending_fusion: false, merged_into: None };
    let uid = v.get("uid").and_then(|x| x.as_u64()).and_then(|x| u32::try_from(x).ok()).ok_or("a piece without uid")?;
    let mut p = old.cloned().unwrap_or_else(|| blank(uid, kind, id, 0));
    if let Some(n) = int(v, "boughtRound") { p.bought_round = n; }
    if v.get("dir").is_some() { p.dir = text(v, "dir").and_then(Dir::parse); }
    if kind == Kind::Token {
        p.count = int(v, "count").or(p.count).or(Some(1));
        if v.get("ownerUid").is_some() { p.owner_uid = v["ownerUid"].as_u64().map(|x| x as u32); }
    }
    if kind == Kind::Chess && v.get("items").is_some() {
        let mut items = Vec::new();
        for (i, it) in list(v, "items").iter().enumerate() {
            let id = item(d, it.as_str().ok_or("an equipped item without id")?)?;
            let supplied = v["itemUids"][i].as_u64().and_then(|n| u32::try_from(n).ok());
            let prev = p.items.iter().enumerate().find(|(j, x)| x.id == id && supplied.map_or(i == *j, |u| u == x.uid));
            items.push(match prev {
                Some((_, x)) => x.clone(),
                None => blank(supplied.unwrap_or_else(&mut item_uid), Kind::Item, id, 0),
            });
        }
        p.items = items;
    }
    if kind == Kind::Chess && old.is_none() {
        // the unconditional fixed resale price an operator gets when it is gained
        for g in d.ch(id).garrisons.iter().filter_map(|g| d.garrison(g)) {
            if text(&g.raw, "eventType") != Some("SERVER_GAIN") || g.effect_key != "SERVER_SELF_SELL_PRICE_FIXED" { continue; }
            if g.raw.get("bbStr").is_some_and(|b| jsv::truthy(b.get("conditionkey"))) { continue; }
            if let Some(x) = num(&g.bb, "price") { p.meta.insert("sellPrice".into(), json!(x)); p.meta.insert("sellFixed".into(), json!(true)); }
        }
    }
    if let Some(meta) = v["meta"].as_object() { p.meta.extend(meta.clone()); }
    Ok(Some(p))
}

/// The account's 自选 picks {slot id: {charId, skillIndex, uniEquipId}}, by checkDiyPicks' rule: the slots in data order, an
/// owned operator in the first slot that has it, a prototype once per tier. A pick outside the table is left out.
fn bring(g: &mut Game, sh: &Shared, picks: &Value) -> Res<()> {
    let Some(picks) = picks.as_object().filter(|o| !o.is_empty()) else { return Ok(()) };
    let tab = sh.diy.ok_or("自选 picks without the 自选 table (ECON_DIY)")?;
    let d = g.d;
    let mut st = BringSt { tier: 5, picks: vec![], used_owned: vec![], off: g.diy_off(), tab };
    for (ti, t) in tab.tiers.iter().enumerate() {
        for (si, &base) in t.slots.iter().enumerate().take(t.cap) {
            let Some(p) = picks.get(&d.ch_raw(base).id) else { continue };
            let who = text(p, "charId").unwrap_or("");
            let Some(ci) = t.cands.iter().position(|c| c.char_id == who && int(p, "skillIndex").map_or(true, |s| s == c.skill_index)) else { continue };
            let taken = st.picks.iter().any(|q| { let c = &tab.tiers[q.ti].cands[q.ci]; c.char_id == who && (q.ti == ti || !c.proto) });
            if taken { continue; }
            st.picks.push(DiyPick { base, golden: d.ch_raw(base).golden.ok_or("a 自选 slot without its golden")?, tier: t.tier, ti, ci, si });
        }
    }
    g.diy_apply(&st);
    Ok(())
}

pub(super) fn restore_choice(g: &mut Game, m: &Value) {
    let d = g.d;
    g.bond_choice = m.get("bondChoice").filter(|c| c.is_object()).map(|c| {
        let group = |i: usize| c.get("groups").and_then(|x| x.get(i)).and_then(|x| x.as_array()).into_iter().flatten().filter_map(|b| d.bid(b.as_str()?)).collect::<Vec<_>>();
        ([group(0), group(1)], int(c, "picked").filter(|i| (0..2).contains(i)).map(|i| i as usize))
    });
}

/// Rebind the static tables without reconstructing a player from a view.
pub(super) fn base<'d>(sh: &'d Shared, state: &Value) -> Res<Game<'d>> {
    let d = &sh.d;
    let (m, own) = (&state["match"], &state["self"]);
    let mut g = Game::new(d, 1);
    g.loadout = sh.tabs.loadout.iter().map(|(&c, (s, module))| (c, *s, module.clone())).collect();
    g.loadout.sort_by_key(|x| x.0);
    g.phase = Phase::Prep;
    g.live = Some(LiveView::default());
    bring(&mut g, sh, &own["diy"])?;
    bans(&mut g, m)?;
    Ok(g)
}

pub(super) fn bans(g: &mut Game, m: &Value) -> Res<()> {
    let d = g.d;
    let drawn = if m.get("drawnDisabledBonds").is_some() { "drawnDisabledBonds" } else { "disabledBonds" };
    let mut off: Vec<_> = list(m, drawn).iter().filter_map(|b| b.as_str()).map(|b| d.bid(b).ok_or_else(|| format!("unknown bond {b}"))).collect::<Res<Vec<_>>>()?;
    off.retain(|b| !d.mode_inactive_bonds.contains(b));
    off.sort_by(|a, b| crate::data::js_str_cmp(&d.bond(*a).id, &d.bond(*b).id));
    off.dedup();
    g.disabled_bonds = off;
    g.banned_chess = crate::pool::banned_chess_for_bonds(d, &g.disabled_bonds, &g.static_inactive_bonds);
    g.pool = crate::pool::SharedPool::new(d, &g.banned_chess);
    Ok(())
}

pub(super) fn set_match(g: &mut Game, state: &Value, scale: &Value) -> Option<Vec<Pick>> {
    let (m, own) = (&state["match"], &state["self"]);
    g.stage_id = text(m, "stageId").map(str::to_owned);
    g.boss_id = text(m, "bossId").map(str::to_owned);
    if m.get("hiddenBossId").is_some() { g.setup.hidden_boss_id = text(m, "hiddenBossId").map(str::to_owned); }
    restore_choice(g, m);
    let measured = g.d.live_enemy_scale(g.round);
    let pair = |i: usize| if scale.is_array() { Some((scale[i].as_f64()?, scale[i+1].as_f64()?)) }
        else { measured.map(|v| (v[i], v[i+1])) };
    let live = g.live.as_mut().unwrap();
    live.right_half = text(own, "deployField") == Some("bossRight");
    live.enemy_scale = pair(0);
    live.enemy_attack = pair(2);
    g.deploy_map = None;
    wave::observe(g, m, own)
}

/// The seat of a standalone request. Keep a ViewGuard while using it.
pub(crate) fn seat<'d>(sh: &'d Shared, req: &Value) -> Res<(Game<'d>, Option<Vec<Pick>>)> {
    let d = &sh.d;
    let state = req.get("state").ok_or("no state")?;
    let (m, own) = (state.get("match").ok_or("state.match")?, state.get("self").ok_or("state.self")?);
    let mut g = base(sh, state)?;
    // Round 0 is the briefing before the first round, where the extra bonds are chosen.
    g.round = int(m, "round").filter(|&r| r == 0 || d.supports_round(r)).ok_or("match.round")?;
    let known = set_match(&mut g, state, &req["enemyScale"]);
    let mut item_uid = 1_000_000;
    let mut decode = |v| piece(d, v, None, || { item_uid += 1; item_uid });
    for (i, v) in list(own, "hand").iter().enumerate() {
        if let Some(p) = decode(v)? { *g.hand.get_mut(i).ok_or("hand slot")? = Some(p); }
    }
    g.temp.resize(list(own, "temp").len().max(TEMP_SIZE), None);
    for (i, v) in list(own, "temp").iter().enumerate() { g.temp[i] = decode(v)?; }
    for v in list(own, "board").iter().filter(|v| !v.is_null()) {
        let k = (int(v, "row").ok_or("missing row")? as i32, int(v, "col").ok_or("missing col")? as i32);
        if let Some(p) = decode(v)? { g.board.set(k, p); }
    }
    let top = g.all_chess().into_iter().chain(g.hand.iter().chain(g.temp.iter()).flatten().map(|p| p.uid)).max().unwrap_or(0);
    g.uid_seq = top.max(item_uid).saturating_add(1000);
    stock(&mut g);
    super::transaction::restore_observed(&mut g, own, &req["stats"])?;
    g.recompute();
    restore_command_and_slots(&mut g, own)?;
    Ok((g, known))
}

pub(super) fn stock(g: &mut Game) {
    let d = g.d;
    // Approximate unknown acquisition histories consistently: every copy we debit must
    // also be available to a later merge or sale. The ordinary pool was reset by bans().
    if let Some(diy) = &mut g.diy {
        for (_, stock) in &mut diy.stock { stock.left = stock.cap; }
    }
    for uid in g.all_chess() {
        let id = g.piece(uid).unwrap().id;
        let base = d.base_chess(id);
        let n = if d.ch(id).is_golden { d.golden_copies() } else { 1 };
        let taken = g.pool_take(base, n as f64, true);
        g.piece_mut(uid).unwrap().pool_copies = taken;
    }
}

pub(super) fn restore_bonds(g: &mut Game, own: &Value) {
    let d = g.d;
    g.bond_count_bonus.clear();
    for b in list(own, "bonds") {
        if let (Some(id), Some(n)) = (text(b, "bondId").and_then(|b| d.bid(b)), num(b, "layers")) { g.set_layers(id, n); }
    }
    // members the screen counts beyond the pieces' own (granted by effects)
    g.bonds = g.compute_bonds();
    g.bond_count_bonus = list(own, "bonds").iter().filter_map(|b| {
        let id = d.bid(text(b, "bondId")?)?;
        let more = num(b, "count").unwrap_or(0.0) - g.bonds[id as usize].map(|s| s.count).unwrap_or(0.0);
        (more > 0.0).then_some((id, more as i64))
    }).collect();
    g.bonds = g.compute_bonds();
}

pub(super) fn known_seat<'d>(sh: &'d Shared, req: &Value) -> Res<Game<'d>> {
    let (g, known) = seat(sh, req)?;
    if known.is_some() { Ok(g) } else { Err(format!("round {}: no wave fits the enemies shown", g.round)) }
}

/// Restore only the selected command. Affordability and special-recruit locks
/// are derived from the live state each time the policy asks for candidates.
pub(crate) fn restore_command(g: &mut Game, c: &Value) -> Result<(), String> {
    if !c.as_object().is_some_and(|o| !o.is_empty()) || g.command.is_none() { return Ok(()); }
    if let Some(id) = c.get("effectId").and_then(Value::as_str) {
        let skill = g.skill_row(id).ok_or_else(|| format!("self.command: unknown effect {id}"))?;
        g.activate_command_effect(skill);
        g.command.as_mut().unwrap().swapped = true;
    }
    let Some(skill) = g.command_skill() else { return Ok(()); };
    let round = g.round;
    let limit = skill.get("availCount").and_then(Value::as_i64).unwrap_or(0).max(0);
    let reason = c.get("reason").and_then(Value::as_str);
    let left = c.get("usesLeft").and_then(Value::as_i64)
        .or_else(|| (reason == Some("exhausted")).then_some(0));
    let cooldown = c.get("cooldown").and_then(Value::as_i64)
        .unwrap_or(if reason == Some("cooldown") { 1 } else { 0 });
    let cmd = g.command.as_mut().unwrap();
    let effect = cmd.current_effect_id.as_deref();
    let r = cmd.records.iter_mut().find(|r| Some(r.effect_id.as_str()) == effect)
        .ok_or("self.command: missing active record")?;
    r.round = round;
    r.current_cost = num(c, "currentCost").or_else(|| num(c, "cost")).unwrap_or(r.current_cost);
    r.ready_round = round.saturating_add(cooldown.max(0));
    if let Some(n) = left {
        let used = limit - n.clamp(0, limit);
        match skill.get("availType").and_then(Value::as_str) {
            Some("ROUND_RESET") => r.used = used,
            Some("ALL_LIMIT") => r.total_used = used,
            _ => {}
        }
    }
    // A legacy snapshot can omit both the reason and counters. If the
    // reconstructed state already explains the lock, let it clear naturally.
    if c.get("usable").and_then(Value::as_bool) == Some(false)
        && reason.is_none() && g.command_reason(skill).is_none() {
        let cmd = g.command.as_mut().unwrap();
        let effect = cmd.current_effect_id.as_deref();
        if let Some(r) = cmd.records.iter_mut().find(|r| Some(r.effect_id.as_str()) == effect) {
            r.ready_round = round + 1;
        }
    }
    Ok(())
}

pub(super) fn restore_shop(g: &mut Game, shop: &Value) -> Res<()> {
    let d = g.d;
    if let Some(reward) = shop.get("rewardOffer") {
        if reward.is_null() {
            g.offers.clear();
        } else {
            let slots = offer_slots(d, reward)?;
            let picks = int(reward, "picks").unwrap_or(1);
            let taken = int(reward, "taken").unwrap_or(0);
            if taken < 0 || taken >= picks || picks > slots.len() as i64 { return Err("invalid reward counters".into()); }
            let offer = Offer { tier: None, source: "live".into(), label: None, slots, picks: Some(picks), taken, due: i64::MAX };
            if g.offers.is_empty() { g.offers.push(offer); } else { g.offers[0] = offer; }
        }
    }
    if let Some(level) = int(shop, "level") {
        if !(1..=d.max_shop_level()).contains(&level) { return Err("invalid shop level".into()); }
        restore_shop_level(g, shop);
    }
    if let Some(frozen) = shop["frozen"].as_bool() { g.shop.frozen = frozen; }
    if let Some(n) = int(shop, "freeRefreshes") { g.shop.free_refreshes = n; }
    if let Some(n) = num(shop, "upgradePrice") { g.shop.upgrade_price = n; }
    Ok(())
}

// A drafted command may supply the price hook. Restore it after syncing the seat
// and before comparing any screen quote with the catalog.
pub(super) fn restore_command_and_slots(g: &mut Game, own: &Value) -> Res<()> {
    if let Some(c) = own.get("command") { restore_command(g, c)?; }
    let d = g.d;
    if let Some(slots) = own["shop"]["slots"].as_array() {
        g.shop.slots = slots.iter().map(|s| {
            let Some(price) = num(s, "price").filter(|p| *p >= 0. && text(s, "id").is_some()) else { return Ok(None); };
            let (kind, id) = kind_id(d, s)?;
            let base_price = match kind {
                Kind::Chess => d.chess_price(id),
                Kind::Item => d.item_price(id),
                Kind::Token => return Err("summon in shop".into()),
            };
            let mut slot = Slot { kind, id, base_price, quoted: false, frozen: flag(s, "frozen"), sold: flag(s, "sold") };
            // Recompute a known discount on every purchase. Only an unexplained
            // quote needs to bypass the price hook for this particular offer.
            if slot.sold || g.price_of(&slot) != price {
                slot.base_price = price;
                slot.quoted = true;
            }
            Ok(Some(slot))
        }).collect::<Res<_>>()?;
    }
    Ok(())
}

pub(crate) fn restore_shop_level(g: &mut Game, shop: &Value) {
    g.shop.level = int(shop, "level").unwrap_or(1);
    let (chess, items) = g.d.shop_slots(g.shop.level);
    g.shop.layout = Some((chess as usize, items as usize));
}

pub(crate) fn restore_stats(g: &mut Game, stats: &Value) {
    let n = |k| int(stats, k).unwrap_or(0).max(0);
    g.rc.buys = n("buys");
    g.rc.sells = n("sells");
    g.rc.spent = n("spent") as f64;
    g.rc.gained_chess = n("gainedChess");
    g.rc.arts = n("arts");
    crate::band::restore_refresh_count(g, n("refreshes"), int(stats, "chiaveGrants"));
}

pub(super) fn offer_slots(d: &Data, reward: &Value) -> Res<Vec<OfferSlot>> {
    let sold = OfferSlot { kind: Kind::Chess, id: 0, price: 0.0, sold: true };
    list(reward, "slots").iter().map(|s| if s.is_null() { Ok(sold.clone()) } else {
            kind_id(d, s).map(|(kind, id)| OfferSlot { kind, id, price: num(s, "price").unwrap_or(0.), sold: flag(s, "sold") }) }).collect()
}

/// The records of brought 自选 operators, {slot id: {charId, skillIndex}} giving {slot id and its elite's: record}.
pub fn squad(sh: &Shared, req: &Value) -> Res<Value> {
    let _view = ViewGuard::new();
    let mut g = Game::new(&sh.d, 1);
    bring(&mut g, sh, req)?;
    let st = g.diy.as_ref().map(|s| s.roster.clone()).unwrap_or_default();
    if st.len() != req.as_object().map_or(0, |o| o.len()) { return Err("a 自选 pick is not in the table".into()); }
    Ok(Value::Object(st.iter().flat_map(|p| [p.base, p.golden]).map(|c| (g.d.ch_raw(c).id.clone(), g.d.ch(c).raw.clone())).collect()))
}
