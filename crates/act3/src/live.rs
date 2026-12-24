//! One decision on a match that is being played elsewhere: the seat is rebuilt from what the screen shows, then goes through
//! the same candidates, tokens and forward as a simulated match. Nothing is played on; every call starts from its own state.
//!
//! A request is {"state", "phase": "econ" | "offer" | "card" | "diy", "stats": {steps, buys, sells, refreshes}, "frozen",
//! "fielded": [uid], "benched": [uid], "exclude": [item id prefix], "enemyScale": [hp, speed]}. `state` is the harness's
//! ScreenState: {"match": {round, stageId, bossId, hiddenBossId, disabledBonds, bondChoice, factions, sp}, "self": {lp, funds,
//! bandId, deployCap, shop, hand, temp, board, bonds, bounties, commandMarks, nextEnemies, deployTiles, deployField, diy}}.
use crate::data::Data;
use crate::diy::{BringSt, DiyPick, ViewGuard};
use crate::econ::{attn::{forward_toks, AttnNet, AttnWork}, cands::{Act, Cand, EnumExtra}, encode::St, tokens::Toks};
use crate::env::Shared;
use crate::game::*;
use crate::gen::GenRs;
use crate::jsv;
use crate::waves::{Pick, Wave};
use serde_json::{json, Value};
use std::collections::BTreeSet;

type Res<T> = Result<T, String>;

/// what the screen settles for a live seat, where a simulated match would derive it
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveView {
    /// the seat plays the right half of the leader field
    pub right_half: bool,
    /// the round's enemy (HP, speed) multipliers, when the caller knows better than the mode table
    pub enemy_scale: Option<(f64, f64)>,
}

fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] { v.get(k).and_then(|x| x.as_array()).map(|x| x.as_slice()).unwrap_or(&[]) }
fn text<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k).and_then(|x| x.as_str()) }
fn int(v: &Value, k: &str) -> Option<i64> { v.get(k).and_then(|x| x.as_i64()) }
fn num(v: &Value, k: &str) -> Option<f64> { v.get(k).and_then(|x| x.as_f64()) }
fn flag(v: &Value, k: &str) -> bool { v.get(k).and_then(|x| x.as_bool()).unwrap_or(false) }
fn uids(v: &Value, k: &str) -> Vec<u32> { list(v, k).iter().filter_map(|x| x.as_u64()).map(|x| x as u32).collect() }

// ---------------------------------------------------------------------------------------------------------------
// the wave, from the enemy kinds of the preview

fn enemy_keys(d: &Data, v: Option<&Value>) -> Vec<Option<String>> {
    let out: Vec<_> = v.and_then(|x| x.as_array()).into_iter().flatten().filter_map(|x| x.as_str().or_else(|| text(x, "key")))
        .filter(|k| d.rec("enemies", k).is_some() && *k != "enemy_9012_acloon").map(|k| Some(k.to_string())).collect();
    if out.is_empty() { vec![None] } else { out }
}

/// every pick the round can have drawn (waves::pick_round_entry without the draw)
fn candidate_picks(d: &Data, round: i64) -> Vec<Pick> {
    let half = round <= crate::waves::first_half_max(d);
    let mut out = vec![];
    let entries = d.file("factions").and_then(|f| f.get("entries")).and_then(|x| x.as_object());
    for (_, e) in entries.map(jsv::js_entries).unwrap_or_default() {
        let Some(key) = text(e, "key") else { continue };
        if jsv::truthy(e.get("firstHalf")) != half || d.rec("enemies", key).is_none() { continue; }
        for normal in enemy_keys(d, e.get("N")) { for elite in enemy_keys(d, e.get("E")) {
            out.push(Pick { round, ty: text(e, "type").unwrap_or("").into(), key: key.into(), normal: normal.clone(), elite,
                fly: e.get("fly").and_then(|x| x.as_bool()).unwrap_or_else(|| crate::waves::is_fly_key(d, key)), first_half: half });
        } }
    }
    out
}

/// type ids of the match's special enemies, from ids or the names on the match panel; None when none is readable
fn faction_types(d: &Data, names: &[Value]) -> Option<BTreeSet<String>> {
    let types = d.file("factions").and_then(|f| f.get("types")).and_then(|x| x.as_object())?;
    let norm = |x: &str| x.replace(['：', ':'], "·").trim().to_string();
    let mut out = BTreeSet::new();
    for n in names.iter().filter_map(|x| x.as_str()).filter(|x| !norm(x).is_empty()) {
        if types.contains_key(n) { out.insert(n.to_string()); continue; }
        let name = norm(n);
        if let Some((k, _)) = jsv::js_entries(types).into_iter().find(|(_, t)| text(t, "name").is_some_and(|x| norm(x).ends_with(&name))) { out.insert(k.to_string()); }
    }
    if out.is_empty() { return None; }
    out.insert("SPECIAL".into());
    Some(out)
}

#[derive(Clone)]
struct Fit { pick: Pick, wave: Wave, kinds: BTreeSet<String>, sig: String }
struct Found { fit: Fit, distinct: usize, approx: bool }

fn fit_kinds(g: &Game, boss: Option<&str>, seen: &BTreeSet<String>, allowed: Option<&BTreeSet<String>>, bounties: &BTreeSet<String>) -> Option<Found> {
    let (d, round) = (g.d, g.round);
    let leader = boss.is_some_and(|b| d.round_cfg(round).and_then(|c| c.get("bossTemplates")).and_then(|t| t.get(b)).is_some()
        && d.rec("bosses", b).and_then(|x| text(x, "enemyKey")).is_some_and(|k| seen.contains(k)));
    let mut setup = g.setup.clone();
    setup.picks = vec![None; round.max(0) as usize + 1];
    let mut fits: Vec<Fit> = vec![];
    let mut fixed: Option<BTreeSet<String>> = None;   // the kinds every pick of a recognised leader's template has
    for pick in candidate_picks(d, round) {
        let ok = allowed.map_or(true, |a| a.contains(&pick.ty));
        if !ok && !leader { continue; }
        setup.picks[round as usize] = Some(pick.clone());
        let wave = match boss { Some(b) => crate::waves::build_boss_wave(d, &setup, round, b, d.is_solo()), None => crate::waves::build_normal_wave(d, &setup, round) };
        let mut shown: Vec<_> = wave.spawns.iter().filter(|s| s.tag.as_deref() != Some("part")).collect();
        shown.sort_by(|a, b| a.time.total_cmp(&b.time));
        let kinds: BTreeSet<String> = shown.iter().map(|s| s.enemy_key.clone()).collect();
        if leader { fixed = Some(match fixed { None => kinds.clone(), Some(f) => f.intersection(&kinds).cloned().collect() }); }
        if !ok { continue; }
        let sig = shown.iter().map(|s| format!("{},{},{},{},{:?}", s.enemy_key, s.count, s.route_index, s.time, s.tag)).collect::<Vec<_>>().join(";");
        fits.push(Fit { pick, wave, kinds, sig });
    }
    let exact = |want: &BTreeSet<String>| {
        let mut out: Vec<Fit> = vec![];
        for f in &fits { if f.kinds.union(bounties).eq(want.iter()) && out.iter().all(|x| x.sig != f.sig) { out.push(f.clone()); } }
        out
    };
    let mut all = exact(seen);
    if let (true, Some(f)) = (all.is_empty(), &fixed) { all = exact(&seen.union(f).cloned().collect()); }
    let approx = all.is_empty();
    if approx {
        // the screen shows more than the wave has (a bounty the caller lost track of): the pick explaining the most of it
        let mut best = 0;
        for f in fits.iter().filter(|f| f.kinds.is_subset(seen)) {
            if all.is_empty() || f.kinds.len() > best { best = f.kinds.len(); all = vec![f.clone()]; }
            else if f.kinds.len() == best && all.len() < 2 && all[0].sig != f.sig { all.push(f.clone()); }
        }
    }
    Some(Found { distinct: all.len(), fit: all.into_iter().next()?, approx })
}

/// The panel's enemy types are a hint: only a unique exact fit without them overrides it.
fn find_wave(g: &Game, boss: Option<&str>, own: &Value, pub_: &Value) -> Option<Fit> {
    let seen: BTreeSet<String> = list(own, "nextEnemies").iter().filter_map(|e| text(e, "enemyKey")).map(|s| s.to_string()).collect();
    if seen.is_empty() { return None; }
    let bounties: BTreeSet<String> = list(own, "bounties").iter().filter_map(|b| b.get("card").and_then(|c| text(c, "enemyKey")))
        .filter(|k| g.d.rec("enemies", k).is_some()).map(|s| s.to_string()).collect();
    let names = list(pub_, "factions");
    let hinted = fit_kinds(g, boss, &seen, faction_types(g.d, names).as_ref(), &bounties);
    if !names.is_empty() && hinted.as_ref().map_or(true, |h| h.approx) {
        if let Some(f) = fit_kinds(g, boss, &seen, None, &bounties) { if f.distinct == 1 && !f.approx { return Some(f.fit); } }
    }
    hinted.map(|h| h.fit)
}

// ---------------------------------------------------------------------------------------------------------------
// the seat

fn chess(d: &Data, id: &str) -> Res<u16> { d.cid(id).ok_or_else(|| format!("unknown operator {id}")) }
fn item(d: &Data, id: &str) -> Res<u16> { d.iid(id).ok_or_else(|| format!("unknown item {id}")) }
fn kind_id(d: &Data, v: &Value) -> Res<(Kind, u16)> {
    let id = text(v, "id").ok_or("a piece without id")?;
    match text(v, "kind") {
        Some("chess") => Ok((Kind::Chess, chess(d, id)?)),
        Some("item") => Ok((Kind::Item, item(d, id)?)),
        Some("token") => Ok((Kind::Token, *d.token_ix.get(id).ok_or_else(|| format!("unknown summon {id}"))?)),
        k => Err(format!("{id}: unknown kind {k:?}")),
    }
}

fn piece(d: &Data, v: &Value, item_uid: &mut u32) -> Res<Option<Piece>> {
    if v.is_null() { return Ok(None); }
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

/// The seat of a request, at the prep of its round. The caller keeps a `ViewGuard` while it uses the seat.
fn seat<'d>(sh: &'d Shared, req: &Value) -> Res<(Game<'d>, bool)> {
    let d = &sh.d;
    let state = req.get("state").ok_or("no state")?;
    let (m, own) = (state.get("match").ok_or("state.match")?, state.get("self").ok_or("state.self")?);
    let null = Value::Null;
    let shop = own.get("shop").unwrap_or(&null);
    let mut g = Game::new(d, 1);
    g.loadout = sh.tabs.loadout.iter().map(|(&c, (s, module))| (c, *s, module.clone())).collect();
    g.loadout.sort_by_key(|x| x.0);
    g.live = Some(LiveView { right_half: text(own, "deployField") == Some("bossRight"),
        enemy_scale: req.get("enemyScale").and_then(|x| Some((x.get(0)?.as_f64()?, x.get(1)?.as_f64()?))) });
    // ---- match
    g.round = int(m, "round").ok_or("match.round")?;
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
    g.bond_choice = m.get("bondChoice").filter(|c| c.is_object()).map(|c| {
        let group = |i: usize| c.get("groups").and_then(|x| x.get(i)).and_then(|x| x.as_array()).into_iter().flatten().filter_map(|b| d.bid(b.as_str()?)).collect::<Vec<_>>();
        ([group(0), group(1)], int(c, "picked").filter(|i| (0..2).contains(i)).map(|i| i as usize))
    });
    // ---- the wave
    let leader = if g.round == d.boss_round() { g.boss_id.clone() } else if Some(g.round) == d.hidden_round() { g.setup.hidden_boss_id.clone() } else { None };
    let fit = find_wave(&g, leader.as_deref(), own, m);
    let known = fit.is_some();
    g.setup.picks = vec![None; g.round.max(0) as usize + 1];
    let wave = fit.map(|f| { g.setup.picks[g.round as usize] = Some(f.pick); f.wave });
    if g.round == d.boss_round() || Some(g.round) == d.hidden_round() {
        // the leader field is the one deployed on, whether or not its wave is known
        g.boss_wave = Some(wave.unwrap_or(Wave { template_id: None, spawns: vec![], time_limit: f64::INFINITY, pick: None }));
    } else { g.wave = wave; }
    // ---- seat
    bring(&mut g, sh, own.get("diy").unwrap_or(&null))?;
    g.band_id = text(own, "bandId").map(|s| s.to_string());
    g.lp = num(own, "lp").unwrap_or(0.0);
    g.funds = num(own, "funds").unwrap_or(0.0);
    g.shop.level = int(shop, "level").unwrap_or(1);
    g.shop.frozen = flag(shop, "frozen");
    g.shop.free_refreshes = int(shop, "freeRefreshes").unwrap_or(0);
    g.shop.upgrade_price = num(shop, "upgradePrice").or_else(|| d.upgrade_base(g.shop.level)).unwrap_or(0.0);
    // the price on screen has every discount in it: Game::price_of takes it as it is
    g.shop.slots = list(shop, "slots").iter().map(|s| if s.is_null() { Ok(None) } else {
        kind_id(d, s).map(|(kind, id)| Some(Slot { kind, id, base_price: num(s, "price").filter(|p| *p >= 0.0).unwrap_or(f64::NAN), frozen: flag(s, "frozen"), sold: flag(s, "sold") })) }).collect::<Res<Vec<_>>>()?;
    g.deploy_cap_bonus = int(own, "deployCap").map(|c| c - d.deploy_cap()).unwrap_or(0);
    g.deploy_cap_min = 0;
    for b in list(own, "bonds") {
        if let (Some(id), Some(n)) = (text(b, "bondId").and_then(|b| d.bid(b)), num(b, "layers").filter(|n| *n != 0.0)) { g.set_layers(id, n); }
    }
    g.bounties = list(own, "bounties").iter().enumerate().map(|(i, b)| Bounty { id: format!("bounty:s{i}"), card: b.get("card").cloned().unwrap_or(Value::Null),
        rounds_left: int(b, "roundsLeft").unwrap_or(1), chooser: None, econ_pick: None }).collect();
    g.command_marks = list(own, "commandMarks").to_vec();
    // ---- pieces
    let mut item_uid = 1_000_000;
    for (i, p) in list(own, "hand").iter().enumerate() {
        if i < HAND_SIZE { g.hand[i] = piece(d, p, &mut item_uid)?; } else if !p.is_null() { return Err(format!("hand slot {i}")); }
    }
    let temp = list(own, "temp").iter().map(|p| piece(d, p, &mut item_uid)).collect::<Res<Vec<_>>>()?;
    for (i, p) in temp.into_iter().enumerate() { if i < g.temp.len() { g.temp[i] = p; } else { g.temp.push(p); } }
    for v in list(own, "board") {
        let Some(p) = piece(d, v, &mut item_uid)? else { continue };
        let at = |k: &str| int(v, k).map(|x| x as i32).ok_or_else(|| format!("board piece {} without {k}", p.uid));
        let k = (at("row")?, at("col")?);
        g.board.set(k, p);
    }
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
    Ok((g, known))
}

// ---------------------------------------------------------------------------------------------------------------

/// the first free tile, in the caller's order, that takes a benched operator
fn destination(g: &mut Game, uid: u32, tiles: &[Key]) -> Option<Key> {
    let p = g.piece(uid)?.clone();
    tiles.iter().copied().find(|&k| !g.board.has(k) && g.legal(&p, k.0, k.1, None))
}

fn tiles_of(own: &Value) -> Vec<Key> {
    own.get("deployTiles").and_then(|x| x.as_object()).into_iter().flat_map(|o| o.keys())
        .filter_map(|k| { let (r, c) = k.split_once(',')?; Some((r.parse().ok()?, c.parse().ok()?)) }).collect()
}

/// a decision as the net reads it, and the action each candidate stands for
pub struct Decision { pub tok: Toks, pub cands: Vec<Cand>, pub acts: Vec<Value> }

pub fn decision(sh: &Shared, req: &Value) -> Res<Decision> {
    let _view = ViewGuard::new();
    let (mut g, _) = seat(sh, req)?;
    let null = Value::Null;
    let (m, own) = (&req["state"]["match"], &req["state"]["self"]);
    let phase = text(req, "phase").ok_or("no phase")?;
    let stats = req.get("stats").unwrap_or(&null);
    let n = |k: &str| int(stats, k).unwrap_or(0);
    let st = St { refreshes: n("refreshes"), buys: n("buys"), sells: n("sells"), steps: n("steps") };
    let exclude: Vec<&str> = list(req, "exclude").iter().filter_map(|x| x.as_str()).collect();
    let excluded = |id: &str| exclude.iter().any(|p| id.starts_with(p));
    let reward = own.get("shop").and_then(|s| s.get("rewardOffer")).unwrap_or(&null);
    if phase == "diy" { g.lp = g.d.start_lp(g.band_id.as_deref().unwrap_or(crate::env::DEFAULT_BAND)) as f64; }
    if phase == "offer" {
        let sold = OfferSlot { kind: Kind::Chess, id: 0, price: 0.0, sold: true };
        let slots = list(reward, "slots").iter().map(|s| if s.is_null() { Ok(sold.clone()) } else {
            kind_id(g.d, s).map(|(kind, id)| OfferSlot { kind, id, price: 0.0, sold: flag(s, "sold") }) }).collect::<Res<Vec<_>>>()?;
        g.offers = vec![Offer { tier: None, source: "live".into(), label: None, slots, picks: None, taken: 0, due: i64::MAX }];
    }
    let ctx = g.cctx(&sh.tabs);
    let mut score = None;
    let mut cands = match phase {
        "diy" => { let bst = BringSt { tier: 5, picks: vec![], used_owned: vec![], off: g.diy_off(), tab: sh.diy.ok_or("no 自选 table (ECON_DIY)")? }; g.diy_candidates(&sh.tabs, &bst) }
        "card" => {
            let cards = m.get("sp").map(|s| list(s, "cards")).unwrap_or(&[]);
            let open: Vec<usize> = (0..cards.len()).filter(|&i| !cards[i].is_null() && !flag(&cards[i], "soldOut") && !excluded(text(&cards[i], "id").unwrap_or(""))).collect();
            g.enumerate_cards(&sh.tabs, cards, &open, &|g: &mut Game, k: &Value| if g.wave.is_some() { g.bounty_kill_chance(k) } else { 0.5 })
        }
        "econ" | "offer" => {
            let enemies = g.wave.as_ref().or(g.boss_wave.as_ref()).map(|w| w.enemies()).unwrap_or(0.0);
            let s = g.score_lineup(&sh.tabs, &sh.score, enemies);
            score = Some((s.total, s.dmg, s.surv, s.pen));
            if phase == "offer" { g.enumerate_offer(&sh.tabs, &ctx) }
            else { g.enumerate_econ(&sh.tabs, &sh.gains, &ctx, &EnumExtra { froze: flag(req, "frozen"), fielded: &uids(req, "fielded"), benched: &uids(req, "benched"), linked: &[] }) }
        }
        p => return Err(format!("unknown phase {p}")),
    };
    // ---- the candidates a player can carry out now, with where a moved piece goes
    let tiles = tiles_of(own);
    let bench = g.hand.iter().position(|x| x.is_none());
    let level = own.get("shop").and_then(|s| num(s, "upgradePrice")).is_some();
    let mut acts = vec![];
    cands.retain(|c| {
        let mut act: Value = serde_json::from_str(&c.act.json()).unwrap();
        let item_ok = |g: &Game, u: u32| g.piece(u).is_some_and(|p| p.kind != Kind::Item || !excluded(&g.d.it(p.id).id));
        let ok = match c.act {
            Act::Link(..) | Act::SkipOffer | Act::Command(_) | Act::Destroy(_) => false,
            // the game wants a free slot even when the copy would merge at once
            Act::Buy(i) => g.shop.slots[i].as_ref().is_some_and(|s| s.base_price.is_finite() && g.hand_slot(s.kind).is_some() && (s.kind != Kind::Item || !excluded(&g.d.it(s.id).id))),
            Act::Offer(i) => { let s = &g.offers[0].slots[i]; s.kind != Kind::Item || !excluded(&g.d.it(s.id).id) }
            Act::Equip(i, _) => item_ok(&g, i),
            Act::Level => level,
            Act::Sell(u) => matches!(g.find(u), Some(Loc::Hand(_) | Loc::Board(_))) && g.piece(u).is_some_and(|p| p.kind == Kind::Chess),
            Act::Field(u) => match destination(&mut g, u, &tiles) { Some((row, col)) => { act["to"] = json!({"area": "board", "row": row, "col": col}); true } None => false },
            Act::Bench(_) => match bench { Some(i) => { act["to"] = json!({"area": "hand", "idx": i}); true } None => false },
            _ => true,
        };
        if ok { acts.push(act); }
        ok
    });
    if cands.is_empty() { return Err(format!("no executable {phase} candidate")); }
    let tok = g.tokens(&sh.tabs, &ctx, &st, phase, score, &cands);
    Ok(Decision { tok, cands, acts })
}

/// The net's choice: {"value", "probability", "action", "count"}; the bring step ("diy") is read for its value only.
pub fn decide(sh: &Shared, net: &AttnNet, req: &Value) -> Res<Value> {
    let x = decision(sh, req)?;
    let (logits, value) = forward_toks(net, &mut AttnWork::default(), &x.tok, &x.cands);
    if !value.is_finite() || logits.iter().any(|v| !v.is_finite()) { return Err("the net's output is not finite".into()); }
    let mut best = 0;
    for (i, v) in logits.iter().enumerate() { if *v > logits[best] { best = i; } }
    let sum: f64 = logits.iter().map(|v| (*v as f64 - logits[best] as f64).exp()).sum();
    let mut out = json!({ "value": value, "probability": 1.0 / sum, "count": logits.len() });
    if text(req, "phase") != Some("diy") { out["action"] = x.acts[best].clone(); }
    if flag(req, "debug") {
        out["debug"] = json!({ "ti": x.tok.i, "tf": x.tok.f, "ptr": x.tok.ptr, "logits": logits, "acts": x.acts,
            "cands": x.cands.iter().map(|c| json!([c.t, c.a, c.b, c.i, c.y, c.dyv()])).collect::<Vec<_>>() });
    }
    Ok(out)
}

/// The placement generator's input for the seat as it stands (teach::state_of), on the tiles the caller can use.
pub fn placement(sh: &Shared, req: &Value) -> Res<Value> {
    let _view = ViewGuard::new();
    let (mut g, known) = seat(sh, req)?;
    if !known { return Err(format!("round {}: no wave fits the enemies shown", g.round)); }
    let boss = g.boss_wave.is_some();
    let hidden = g.round != g.d.boss_round();
    let leader = if hidden { g.setup.hidden_boss_id.clone() } else { g.boss_id.clone() }.unwrap_or_default();
    let wave = if boss { crate::teach::boss_wave_solo(g.d, &g.setup, g.round, &leader, g.d.is_solo()) } else { crate::teach::normal_wave(g.d, &g.setup, g.round) };
    let mut out = crate::teach::state_of(&mut g, &wave, boss);
    for p in out["pieces"].as_array_mut().into_iter().flatten() { if p["d"].is_null() { p["d"] = json!("RIGHT"); } }
    let tiles = req["state"]["self"].get("deployTiles").and_then(|x| x.as_object());
    if let (Some(t), Some(map)) = (tiles, out["deployMap"].as_array_mut()) { map.retain(|x| x[0].as_str().is_some_and(|k| t.contains_key(k))); }
    Ok(out)
}

/// The generator's greedy layout of the seat's board: {"plan": [[uid, "row,col", dir]], "changed", "fallback"}. When the
/// generator has no legal layout the plan is the board as it stands, and `fallback` says why.
pub fn layout(sh: &Shared, gen: &GenRs, req: &Value) -> Res<Value> {
    let state = placement(sh, req)?;
    let mut r = gen.respond(&json!({ "state": state, "mode": "b" }))?;
    Ok(json!({ "plan": r["plan"].take(), "changed": r["changed"].take(), "fallback": r["fallback"].take() }))
}
