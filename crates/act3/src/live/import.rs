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

fn piece(d: &Data, v: &Value, item_uid: &mut u32) -> Res<Option<Piece>> {
    if v.is_null() || (flag(v, "occupied") && text(v, "id").is_none()) { return Ok(None); }
    let (kind, id) = kind_id(d, v)?;
    let blank = |uid: u32, kind: Kind, id: u16, bought_round: i64| Piece { uid, kind, id, items: vec![], count: None, owner_uid: None, pool_copies: 0,
        bought_round, meta: Default::default(), dir: None, defer_merge: false, pending_fusion: false, merged_into: None };
    let uid = v.get("uid").and_then(|x| x.as_u64()).and_then(|x| u32::try_from(x).ok()).ok_or("a piece without uid")?;
    // a piece whose round is unknown is an old one
    let mut p = blank(uid, kind, id, int(v, "boughtRound").unwrap_or(0));
    p.dir = text(v, "dir").and_then(Dir::parse);
    if kind == Kind::Token { p.count = Some(int(v, "count").unwrap_or(1)); p.owner_uid = v.get("ownerUid").and_then(|x| x.as_u64()).map(|x| x as u32); }
    if kind == Kind::Chess {
        for it in list(v, "items") { *item_uid += 1; p.items.push(blank(*item_uid, Kind::Item, item(d, it.as_str().ok_or("an equipped item without id")?)?, 0)); }
        // the unconditional fixed resale price an operator gets when it is gained
        for g in d.ch(id).garrisons.iter().filter_map(|g| d.garrison(g)) {
            if text(&g.raw, "eventType") != Some("SERVER_GAIN") || g.effect_key != "SERVER_SELF_SELL_PRICE_FIXED" { continue; }
            if g.raw.get("bbStr").is_some_and(|b| jsv::truthy(b.get("conditionkey"))) { continue; }
            if let Some(x) = num(&g.bb, "price") { p.meta.insert("sellPrice".into(), json!(x)); p.meta.insert("sellFixed".into(), json!(true)); }
        }
    }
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

/// Apply the same piece decoder at session open and on subsequent reads.
pub(super) fn restore_rows(g: &mut Game, own: &Value, changed: impl Fn(&str, &str) -> bool) -> Res<u32> {
    let d = g.d;
    let mut item_uid = 1_000_000;
    for (i, p) in list(own, "hand").iter().enumerate() {
        if i >= HAND_SIZE { if !p.is_null() { return Err(format!("hand slot {i}")); } continue; }
        if changed("hand", &i.to_string()) { g.hand[i] = piece(d, p, &mut item_uid)?; }
    }
    if let Some(temp) = own["temp"].as_array() {
        g.temp.resize(temp.len().max(TEMP_SIZE), None);
        for (i, p) in temp.iter().enumerate() {
            if changed("temp", &i.to_string()) { g.temp[i] = piece(d, p, &mut item_uid)?; }
        }
    }
    g.board.v.retain(|(k, _)| !changed("board", &key_str(*k)));
    for v in list(own, "board").iter().filter(|v| !v.is_null()) {
        let at = |k: &str| int(v, k).map(|x| x as i32).ok_or_else(|| format!("board piece without {k}"));
        let k = (at("row")?, at("col")?);
        if changed("board", &key_str(k)) {
            if let Some(p) = piece(d, v, &mut item_uid)? { g.board.set(k, p); }
        }
    }
    Ok(item_uid)
}

pub(super) fn restore_choice(g: &mut Game, m: &Value) {
    let d = g.d;
    g.bond_choice = m.get("bondChoice").filter(|c| c.is_object()).map(|c| {
        let group = |i: usize| c.get("groups").and_then(|x| x.get(i)).and_then(|x| x.as_array()).into_iter().flatten().filter_map(|b| d.bid(b.as_str()?)).collect::<Vec<_>>();
        ([group(0), group(1)], int(c, "picked").filter(|i| (0..2).contains(i)).map(|i| i as usize))
    });
}

/// The seat of a request, at the prep of its round. The caller keeps a `ViewGuard` while it uses the seat.
pub(super) fn seat<'d>(sh: &'d Shared, req: &Value) -> Res<(Game<'d>, Option<Vec<Pick>>)> {
    let d = &sh.d;
    let state = req.get("state").ok_or("no state")?;
    let (m, own) = (state.get("match").ok_or("state.match")?, state.get("self").ok_or("state.self")?);
    let null = Value::Null;
    let shop = own.get("shop").unwrap_or(&null);
    let mut g = Game::new(d, 1);
    g.loadout = sh.tabs.loadout.iter().map(|(&c, (s, module))| (c, *s, module.clone())).collect();
    g.loadout.sort_by_key(|x| x.0);
    let measured = d.live_enemy_scale(int(m, "round").unwrap_or_default());
    let scale = |i: usize| match req.get("enemyScale").filter(|v| v.is_array()) {
        Some(x) => Some((x.get(i)?.as_f64()?, x.get(i + 1)?.as_f64()?)),
        None => measured.map(|v| (v[i], v[i + 1])),
    };
    g.live = Some(LiveView { right_half: text(own, "deployField") == Some("bossRight"),
        enemy_scale: scale(0), enemy_attack: scale(2), ..Default::default() });
    // ---- match
    g.round = int(m, "round").filter(|&r| d.supports_round(r)).ok_or("match.round")?;
    g.phase = Phase::Prep;
    g.stage_id = text(m, "stageId").map(|s| s.to_string());
    if let Some(b) = text(m, "bossId") { g.boss_id = Some(b.into()); }
    if let Some(b) = text(m, "hiddenBossId") { g.setup.hidden_boss_id = Some(b.into()); }
    let drawn = if m.get("drawnDisabledBonds").is_some() { "drawnDisabledBonds" } else { "disabledBonds" };
    let mut off: Vec<_> = list(m, drawn).iter().filter_map(|b| b.as_str()).map(|b| d.bid(b).ok_or_else(|| format!("unknown bond {b}"))).collect::<Res<Vec<_>>>()?;
    off.retain(|b| !d.mode_inactive_bonds.contains(b));
    off.sort_by(|a, b| crate::data::js_str_cmp(&d.bond(*a).id, &d.bond(*b).id));
    off.dedup();
    g.disabled_bonds = off;
    g.banned_chess = crate::pool::banned_chess_for_bonds(d, &g.disabled_bonds, &g.static_inactive_bonds);
    g.pool = crate::pool::SharedPool::new(d, &g.banned_chess);
    restore_choice(&mut g, m);
    let known = wave::observe(&mut g, m, own);
    // ---- seat
    bring(&mut g, sh, own.get("diy").unwrap_or(&null))?;
    if let Some(band) = text(own, "bandId").filter(|s| !s.is_empty()) {
        d.validate_band_identity(band).map_err(|why| format!("self.bandId: {why}"))?;
        g.band_id = Some(band.to_owned());
    }
    g.lp = num(own, "lp").unwrap_or(0.0);
    g.funds = num(own, "funds").unwrap_or(0.0);

    restore_shop(&mut g, shop)?;
    g.deploy_cap_bonus = int(own, "deployCap").map(|c| c - d.deploy_cap()).unwrap_or(0);
    g.deploy_cap_min = 0;
    for b in list(own, "bonds") {
        if let (Some(id), Some(n)) = (text(b, "bondId").and_then(|b| d.bid(b)), num(b, "layers").filter(|n| *n != 0.0)) { g.set_layers(id, n); }
    }
    g.command_marks = list(own, "commandMarks").to_vec();
    // ---- pieces
    let item_uid = restore_rows(&mut g, own, |_, _| true)?;
    let held: Vec<(u16, bool)> = g.hand.iter().chain(g.temp.iter()).flatten().chain(g.board.v.iter().map(|x| &x.1))
        .filter(|p| p.kind == Kind::Chess).map(|p| (d.base_chess(p.id), d.ch(p.id).is_golden)).collect();
    for (base, golden) in held { g.pool.take(base, if golden { d.merge_count(base).max(1) as f64 } else { 1.0 }, true); }
    let top = g.all_chess().into_iter().chain(g.hand.iter().chain(g.temp.iter()).flatten().map(|p| p.uid)).max().unwrap_or(0);
    g.uid_seq = top.max(item_uid) + 1000;
    // members the screen counts beyond the pieces' own (granted by effects)
    g.bonds = g.compute_bonds();
    g.bond_count_bonus = list(own, "bonds").iter().filter_map(|b| {
        let id = d.bid(text(b, "bondId")?)?;
        let more = num(b, "count").unwrap_or(0.0) - g.bonds[id as usize].map(|s| s.count).unwrap_or(0.0);
        (more > 0.0).then_some((id, more as i64))
    }).collect();
    g.bonds = g.compute_bonds();
    g.recompute();
    if let Some(c) = own.get("command") { restore_command(&mut g, c)?; }
    restore_stats(&mut g, &req["stats"]);
    Ok((g, known))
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
    restore_shop_level(g, shop);
    g.shop.frozen = flag(shop, "frozen");
    g.shop.free_refreshes = int(shop, "freeRefreshes").unwrap_or(0);
    g.shop.upgrade_price = num(shop, "upgradePrice").or_else(|| d.upgrade_base(g.shop.level)).unwrap_or(0.0);
    // the price on screen has every discount in it: Game::price_of takes it as it is
    g.shop.slots = list(shop, "slots").iter().map(|s| if s.is_null() { Ok(None) } else {
        kind_id(d, s).map(|(kind, id)| Some(Slot { kind, id, base_price: num(s, "price").filter(|p| *p >= 0.0).unwrap_or(f64::NAN), frozen: flag(s, "frozen"), sold: flag(s, "sold") })) }).collect::<Res<Vec<_>>>()?;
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
            kind_id(d, s).map(|(kind, id)| OfferSlot { kind, id, price: 0.0, sold: flag(s, "sold") }) }).collect()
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
