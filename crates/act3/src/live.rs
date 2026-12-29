//! One decision on a match that is being played elsewhere: the seat is rebuilt from what the screen shows, then goes through
//! the same candidates and tokens as a simulated match. Live sessions advance a Game between observations. The networks
//! are the caller's: `decision` gives what the economy net reads, and `layout` / `evaluate` take the placement as a function.
//!
//! A request is {"state", "phase": "econ" | "offer" | "card" | "diy", "stats": {steps, buys, sells, refreshes}, "frozen",
//! "fielded": [uid], "benched": [uid], "exclude": [item id prefix], "enemyScale": [hp, speed, atk?, attack speed bonus?]}. `state` is the harness's
//! ScreenState: {"match": {round, stageId, bossId, hiddenBossId, disabledBonds, bondChoice, factions, sp}, "self": {lp, funds,
//! bandId, command, deployCap, shop, hand, temp, board, bonds, bounties, commandMarks, nextEnemies, deployTiles, deployField, diy}}.
mod transaction;
mod session;
pub use session::Session;
pub use transaction::transaction;

use crate::data::Data;
use crate::diy::{BringSt, DiyPick, ViewGuard};
use crate::econ::{cands::{Act, Cand, EnumExtra}, encode::St, tokens::Toks};
use crate::env::Shared;
use crate::ev::{Ev, Hook};
use crate::game::*;
pub use crate::game::LiveView;
use crate::jsv;
use crate::teach::{self, Plan};
use crate::waves::{Pick, Setup, Wave};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

type Res<T> = Result<T, String>;
/// the caller's placement: the generator's state (teach::state_of) → {"plan", "changed", "fallback"} (gen::Placement::respond)
pub type Place<'a> = &'a dyn Fn(&Value) -> Res<Value>;

impl LiveView {
    /// the known multipliers in place of the mode table's `base`, on the spawns of a battle
    pub fn rescale(&self, base: &Map<String, Value>, spawns: &mut [Value]) {
        for m in spawns.iter_mut().filter_map(|s| s.get_mut("mods")?.as_object_mut()) { self.rescale_mods(base, m); }
    }
    /// the same on one set of multipliers. A leader carries no "hpMul", its pool is the mode's
    pub fn rescale_mods(&self, base: &Map<String, Value>, m: &mut Map<String, Value>) {
        let old = |k: &str| base.get(k).and_then(|x| x.as_f64()).unwrap_or(1.0);
        let mut mul = |k: &str, x: f64| if let Some(v) = m.get(k).and_then(|v| v.as_f64()) { m.insert(k.into(), json!(v * x / old(k))); };
        if let Some((hp, speed)) = self.enemy_scale { mul("hpMul", hp); mul("speedMul", speed); }
        if let Some((atk, aspd)) = self.enemy_attack { mul("atkMul", atk); m.insert("aspdAdd".into(), json!(aspd)); }
    }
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

/// one row of the round's enemy preview
#[derive(Clone, PartialEq)]
struct Row { key: String, count: i64, gate: String, fly: bool, elite: bool, boss: bool, t: f64, bounty: bool }
impl Row {
    fn new(key: &str, count: i64, t: f64, info: &Value, boss: bool, bounty: bool) -> Row {
        Row { key: key.into(), count: count.max(1), gate: text(info, "gate").unwrap_or("lower").into(), fly: flag(info, "fly"), elite: flag(info, "elite") || boss, boss, t: t.max(0.0), bounty }
    }
    fn of_wave(d: &Data, w: &Wave) -> Vec<Row> {
        let tpl = w.template_id.as_ref().and_then(|t| d.rec("waves", t));
        let route = |i: i64| tpl.and_then(|t| t.get("routes")).and_then(|r| r.get(usize::try_from(i).ok()?));
        let leader = matches!(tpl.and_then(|t| text(t, "kind")), Some("boss" | "hidden"));
        w.spawns.iter().filter(|s| s.tag.as_deref() != Some("part")).map(|s| {
            let boss = s.tag.as_deref() == Some("boss");
            Row::new(&s.enemy_key, s.count, s.time, &teach::preview_info(d, &s.enemy_key, route(s.route_index), boss, Some(leader)), boss, false)
        }).collect()
    }
    fn json(&self) -> Value {
        json!({ "enemyKey": self.key, "count": self.count, "gate": self.gate, "t": teach::jn(self.t), "fly": self.fly, "elite": self.elite, "boss": self.boss,
            "source": if self.bounty { "bounty" } else { "wave" } })
    }
}
fn kinds(rows: &[Row]) -> BTreeSet<String> { rows.iter().map(|r| r.key.clone()).collect() }

/// a pick the round can have drawn: what the wave alone shows, and with the bounties that still come
#[derive(Clone)]
struct Fit { pick: Pick, wave: Wave, base: Vec<Row>, rows: Vec<Row> }
/// `approx`: the enemies shown are not exactly the pick's; `partial`: the pick even has some that were not shown
struct Found { rows: Vec<Row>, fit: Fit, others: Vec<Pick>, distinct: usize, approx: bool, partial: bool }
/// what is known of a round: its leader (None on a normal round), the enemy kinds shown and the bounties taken
struct Seen<'a> { boss: Option<&'a str>, kinds: BTreeSet<String>, bounties: &'a [Bounty] }

fn fit_kinds(d: &Data, setup: &Setup, round: i64, seen: &Seen, allowed: Option<&BTreeSet<String>>, allow_partial: bool) -> Option<Found> {
    let leader = seen.boss.is_some_and(|b| d.round_cfg(round).and_then(|c| c.get("bossTemplates")).and_then(|t| t.get(b)).is_some()
        && d.rec("bosses", b).and_then(|x| text(x, "enemyKey")).is_some_and(|k| seen.kinds.contains(k)));
    let mut setup = setup.clone();
    setup.picks = vec![None; round.max(0) as usize + 1];
    let mut fits: Vec<Fit> = vec![];
    let mut fixed: Option<BTreeSet<String>> = None;   // the kinds every pick of a recognised leader's template has
    for pick in candidate_picks(d, round) {
        let ok = allowed.is_none_or(|a| a.contains(&pick.ty));
        if !ok && !leader { continue; }
        setup.picks[round as usize] = Some(pick.clone());
        let wave = match seen.boss { Some(b) => crate::waves::build_boss_wave(d, &setup, round, b, d.is_solo()), None => crate::waves::build_normal_wave(d, &setup, round) };
        let mut base = Row::of_wave(d, &wave);
        let mut rows = base.clone();
        if !seen.bounties.is_empty() {
            let full = match seen.boss { Some(b) => teach::boss_wave_solo(d, &setup, round, b, d.is_solo()), None => teach::normal_wave(d, &setup, round) };
            rows.extend(teach::bounty_spawns(d, round, &full, seen.bounties, "ai_0", None).iter()
                .map(|s| Row::new(text(s, "enemyKey").unwrap_or(""), int(s, "count").unwrap_or(1), num(s, "time").unwrap_or(0.0), &s["preview"], false, true)));
        }
        for v in [&mut base, &mut rows] { v.sort_by(|a, b| a.t.total_cmp(&b.t)); }
        if leader { let k = kinds(&base); fixed = Some(match fixed { None => k, Some(f) => f.intersection(&k).cloned().collect() }); }
        if ok { fits.push(Fit { pick, wave, base, rows }); }
    }
    let exact = |want: &BTreeSet<String>| {
        let mut out: Vec<&Fit> = vec![];
        for f in &fits { if kinds(&f.rows) == *want && out.iter().all(|x| x.rows != f.rows) { out.push(f); } }
        out
    };
    let found = |all: Vec<&Fit>, base: bool, approx: bool, partial: bool| all.first().map(|&f| Found { rows: if base { f.base.clone() } else { f.rows.clone() }, fit: f.clone(), others: all[1..].iter().map(|f| f.pick.clone()).collect(), distinct: all.len(), approx, partial });
    let mut all = exact(&seen.kinds);
    if let (true, Some(f)) = (all.is_empty(), &fixed) { all = exact(&seen.kinds.union(f).cloned().collect()); }
    if !all.is_empty() { return found(all, false, false, false); }
    // the screen shows more than the wave has (a bounty the caller lost track of): the pick explaining the most of it
    let mut best = 0;
    for f in &fits {
        let k = kinds(&f.base);
        if !k.is_subset(&seen.kinds) { continue; }
        if all.is_empty() || k.len() > best { best = k.len(); all = vec![f]; } else if k.len() == best && all.len() < 2 && all[0].base != f.base { all.push(f); }
    }
    if !all.is_empty() || !allow_partial { return found(all, true, true, false); }
    // the screen misses some of every pick: the one with the most kinds shown, then the fewest missing
    let mut best = (0, 0);
    for f in fits.iter().filter(|f| !f.rows.is_empty()) {
        let k = kinds(&f.rows);
        let shown = k.intersection(&seen.kinds).count();
        let score = (shown as i64, shown as i64 - k.len() as i64);
        if !all.is_empty() && score < best { continue; }
        if all.is_empty() || score > best { best = score; all = vec![f]; } else if all.len() < 2 && all[0].rows != f.rows { all.push(f); }
    }
    found(all, false, true, true)
}

/// The round's wave and whether the panel's enemy types were set aside: they are a hint, which a unique exact fit without
/// them overrides, and so does any fit when nothing fits them.
fn find_wave(d: &Data, setup: &Setup, round: i64, seen: &Seen, factions: &[Value], allow_partial: bool) -> Option<(Found, bool)> {
    let hinted = fit_kinds(d, setup, round, seen, faction_types(d, factions).as_ref(), allow_partial);
    if !factions.is_empty() && hinted.as_ref().is_none_or(|h| h.approx) {
        let free = fit_kinds(d, setup, round, seen, None, hinted.is_none() && allow_partial);
        if let Some(f) = free.filter(|f| (f.distinct == 1 && !f.approx) || (hinted.is_none() && allow_partial)) { return Some((f, true)); }
    }
    hinted.map(|h| (h, false))
}

fn seen_kinds(v: &[Value]) -> BTreeSet<String> { v.iter().filter_map(|e| e.as_str().or_else(|| text(e, "enemyKey"))).map(|s| s.to_string()).collect() }
fn bounties(v: &Value) -> Vec<Bounty> {
    list(v, "bounties").iter().enumerate().map(|(i, b)| Bounty { id: format!("bounty:s{i}"), card: b.get("card").cloned().unwrap_or(Value::Null),
        rounds_left: int(b, "roundsLeft").unwrap_or(1), chooser: None, econ_pick: None }).collect()
}

/// The round's enemies in full, from the kinds a screen names: {"round", "kinds", "bossId", "bounties", "factions",
/// "allowPartial"} gives {"preview", "templateId", "distinct", "approx", "partial", "factionFallback"}, or a null preview when
/// nothing fits.
pub fn preview(sh: &Shared, req: &Value) -> Res<Value> {
    let d = &sh.d;
    let round = int(req, "round").filter(|&r| d.supports_round(r)).ok_or("round")?;
    let boss = (round == d.boss_round() || Some(round) == d.hidden_round()).then(|| text(req, "bossId").unwrap_or(""));
    let bounties = bounties(req);
    let seen = Seen { boss, kinds: seen_kinds(list(req, "kinds")), bounties: &bounties };
    let Some((f, fallback)) = find_wave(d, &Game::new(d, 1).setup, round, &seen, list(req, "factions"), flag(req, "allowPartial")) else { return Ok(json!({ "preview": null })) };
    Ok(json!({ "preview": f.rows.iter().map(Row::json).collect::<Vec<_>>(), "templateId": f.fit.wave.template_id, "distinct": f.distinct,
        "approx": f.approx, "partial": f.partial, "factionFallback": fallback }))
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
fn seat<'d>(sh: &'d Shared, req: &Value) -> Res<(Game<'d>, Option<Vec<Pick>>)> {
    let d = &sh.d;
    let state = req.get("state").ok_or("no state")?;
    let (m, own) = (state.get("match").ok_or("state.match")?, state.get("self").ok_or("state.self")?);
    let null = Value::Null;
    let shop = own.get("shop").unwrap_or(&null);
    let mut g = Game::new(d, 1);
    g.loadout = sh.tabs.loadout.iter().map(|(&c, (s, module))| (c, *s, module.clone())).collect();
    g.loadout.sort_by_key(|x| x.0);
    let scale = |i: usize| req.get("enemyScale").and_then(|x| Some((x.get(i)?.as_f64()?, x.get(i + 1)?.as_f64()?)));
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
    g.bond_choice = m.get("bondChoice").filter(|c| c.is_object()).map(|c| {
        let group = |i: usize| c.get("groups").and_then(|x| x.get(i)).and_then(|x| x.as_array()).into_iter().flatten().filter_map(|b| d.bid(b.as_str()?)).collect::<Vec<_>>();
        ([group(0), group(1)], int(c, "picked").filter(|i| (0..2).contains(i)).map(|i| i as usize))
    });
    // ---- the wave
    let leader = if g.round == d.boss_round() { g.boss_id.clone() } else if Some(g.round) == d.hidden_round() { g.setup.hidden_boss_id.clone() } else { None };
    g.bounties = bounties(own);
    let seen = Seen { boss: leader.as_deref(), kinds: seen_kinds(list(own, "nextEnemies")), bounties: &g.bounties };
    let found = if seen.kinds.is_empty() { None } else { find_wave(d, &g.setup, g.round, &seen, list(m, "factions"), false).map(|(f, _)| (f.fit, f.others)) };
    let (fit, others) = found.map_or((None, vec![]), |(f, o)| (Some(f), o));
    let known = fit.is_some().then_some(others);
    g.setup.picks = vec![None; g.round.max(0) as usize + 1];
    let wave = fit.map(|f| { g.setup.picks[g.round as usize] = Some(f.pick); f.wave });
    if g.round == d.boss_round() || Some(g.round) == d.hidden_round() {
        // the leader field is the one deployed on, whether or not its wave is known
        g.boss_wave = Some(wave.unwrap_or(Wave { template_id: None, spawns: vec![], time_limit: f64::INFINITY, pick: None }));
    } else { g.wave = wave; }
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
    if let Some(c) = own.get("command") { restore_command(&mut g, c)?; }
    restore_stats(&mut g, &req["stats"]);
    Ok((g, known))
}

// ---------------------------------------------------------------------------------------------------------------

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

fn restore_shop(g: &mut Game, shop: &Value) -> Res<()> {
    let d = g.d;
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

/// the first free tile, in the caller's order, that takes a benched operator
fn destination(g: &mut Game, uid: u32, tiles: &[Key]) -> Option<Key> {
    let p = g.piece(uid)?.clone();
    tiles.iter().copied().find(|&k| !g.board.has(k) && g.legal(&p, k.0, k.1, None))
}

fn tiles_of(own: &Value) -> Option<Vec<Key>> {
    Some(own.get("deployTiles")?.as_object()?.keys()
        .filter_map(|k| { let (r, c) = k.split_once(',')?; Some((r.parse().ok()?, c.parse().ok()?)) }).collect())
}

/// a decision as the net reads it, and the action each candidate stands for
pub struct Decision { pub tok: Toks, pub cands: Vec<Cand>, pub acts: Vec<Value> }

fn offer_slots(d: &Data, reward: &Value) -> Res<Vec<OfferSlot>> {
    let sold = OfferSlot { kind: Kind::Chess, id: 0, price: 0.0, sold: true };
    list(reward, "slots").iter().map(|s| if s.is_null() { Ok(sold.clone()) } else {
            kind_id(d, s).map(|(kind, id)| OfferSlot { kind, id, price: 0.0, sold: flag(s, "sold") }) }).collect()
}

pub fn decision(sh: &Shared, req: &Value) -> Res<Decision> {
    let _view = ViewGuard::new();
    let (mut g, _) = seat(sh, req)?;
    let null = Value::Null;
    let (m, own) = (&req["state"]["match"], &req["state"]["self"]);
    let phase = text(req, "phase").ok_or("no phase")?;
    let st = St { refreshes: g.rc.refreshes, buys: g.rc.buys, sells: g.rc.sells, steps: int(&req["stats"], "steps").unwrap_or(0) };
    let exclude: Vec<&str> = list(req, "exclude").iter().filter_map(|x| x.as_str()).collect();
    let excluded = |id: &str| exclude.iter().any(|p| id.starts_with(p));
    let reward = own.get("shop").and_then(|s| s.get("rewardOffer")).unwrap_or(&null);
    if phase == "diy" { g.lp = g.d.start_lp(g.band_id.as_deref().unwrap_or(crate::env::DEFAULT_BAND)) as f64; }
    if phase == "offer" {
        let slots = offer_slots(g.d, reward)?;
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
    let tiles = tiles_of(own).unwrap_or_default();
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

fn live_leader<'a>(g: &'a Game) -> Option<&'a str> {
    if g.round == g.d.boss_round() { g.boss_id.as_deref() } else { g.setup.hidden_boss_id.as_deref() }
}

/// The wave the seat's field meets, as battles read it.
fn full_wave(g: &Game) -> teach::WaveJs {
    if g.boss_wave.is_none() { return teach::normal_wave(g.d, &g.setup, g.round); }
    teach::boss_wave_solo(g.d, &g.setup, g.round, live_leader(g).unwrap_or(""), g.d.is_solo())
}

fn known_seat<'d>(sh: &'d Shared, req: &Value) -> Res<Game<'d>> {
    let (g, known) = seat(sh, req)?;
    if known.is_some() { Ok(g) } else { Err(format!("round {}: no wave fits the enemies shown", g.round)) }
}

fn generator_state(g: &mut Game, own: &Value) -> Value {
    let wave = full_wave(g);
    let boss = g.boss_wave.is_some();
    let mut out = teach::state_of(g, &wave, boss);
    for p in out["pieces"].as_array_mut().into_iter().flatten() { if p["d"].is_null() { p["d"] = json!("RIGHT"); } }
    let tiles = own.get("deployTiles").and_then(|x| x.as_object());
    if let (Some(t), Some(map)) = (tiles, out["deployMap"].as_array_mut()) { map.retain(|x| x[0].as_str().is_some_and(|k| t.contains_key(k))); }
    out
}

/// The placement generator's input for the seat as it stands (teach::state_of), on the tiles the caller can use.
pub fn placement(sh: &Shared, req: &Value) -> Res<Value> {
    let _view = ViewGuard::new();
    Ok(generator_state(&mut known_seat(sh, req)?, &req["state"]["self"]))
}

/// The most valuable benched operators take the free places of the deploy cap, on any tile that takes them, and the passive
/// equipment of the item row goes to the operators on the board with a free slot: survival items to blockers and the rest to
/// damage dealers first, the most valuable first. Items that do something when equipped are left to the caller. Gives the
/// [item uid, operator uid] pairs.
fn fill(g: &mut Game, own: &Value) -> Vec<(u32, u32)> {
    let tiles = tiles_of(own).unwrap_or_else(|| g.deploy_map_now().iter().map(|x| x.0).collect());
    let waiting: Vec<Piece> = g.hand.iter().flatten().filter(|p| p.kind == Kind::Chess).cloned().collect();
    for uid in g.by_value(&waiting) {
        if g.deploy_count() >= g.deploy_cap() { break; }
        if let Some((r, c)) = destination(g, uid, &tiles) { let _ = g.move_to_board(uid, r, c, Dir::Right); }
    }
    let fielded: Vec<Piece> = g.board.v.iter().map(|x| x.1.clone()).filter(|p| p.kind == Kind::Chess).collect();
    let fielded = g.by_value(&fielded);
    let items: Vec<(u32, u16)> = g.item_cards().iter().map(|p| (p.uid, p.id)).collect();
    let mut out = vec![];
    for (item, id) in items {
        let rec = g.d.it(id);
        let category = text(&rec.raw, "category");
        if !rec.kind.as_deref().is_some_and(|k| k.starts_with("passive")) || category == Some("BOND_GRANT") { continue; }
        let mut order = fielded.clone();
        order.sort_by_key(|&u| {
            let c = g.piece(u).map_or(0, |p| p.id);
            if category == Some("SURVIVAL") { !crate::bot::is_blocker(g.d, c) } else { crate::bot::is_healer(g.d, c) || text(&g.d.ch(c).raw, "attackKind") == Some("none") }
        });
        for u in order {
            let free = g.piece(u).is_some_and(|p| (p.items.len() as i64) < g.d.equip_slots(p.id));
            if free && g.equip(item, u).is_ok() { out.push((item, u)); break; }
        }
    }
    out
}

/// The generator's layout of the seat's board: {"plan": [[uid, "row,col", dir]], "changed", "fallback"}. When the
/// generator has no legal layout, or the wave is unknown, the plan is the board as it stands, and `fallback` says why. With "fill" the
/// board is completed first (`fill`): "equips" lists the [item uid, operator uid] pairs and "summons" the summons to field after
/// the plan, [[id, owner uid, "row,col", dir]].
pub fn layout(sh: &Shared, place: Place, req: &Value) -> Res<Value> {
    let began = Instant::now();
    let _view = ViewGuard::new();
    let (mut g, known) = seat(sh, req)?;
    let own = &req["state"]["self"];
    let equips = if flag(req, "fill") { Some(fill(&mut g, own)) } else { None };
    let mut whole = false;
    // an unread enemy panel is no reason to leave the prep unfinished
    let mut out = if let Some(others) = known {
        let (first, summons) = generated(&mut g, place, own, equips.is_some())?;
        whole = summons;
        rehearsed(&g, &others, req, first, whole, equips.is_some(), began)?
    } else {
        let plan: Vec<Value> = g.board.v.iter().filter(|x| x.1.kind == Kind::Chess).map(|(k, p)| json!([p.uid, key_str(*k), p.dir.unwrap_or(Dir::Right).as_str()])).collect();
        json!({ "plan": plan, "changed": false, "fallback": "no wave fits the enemies shown" })
    };
    let Some(equips) = equips else { return Ok(out) };
    let summons = field(&mut g, own, &mut out, whole);
    out["equips"] = json!(equips);
    out["summons"] = json!(summons);
    Ok(out)
}
/// With "rehearse": [candidates, battles], fight the layouts a native bundle offers and keep the best. No battle starts once
/// "seconds" have passed since `began`. Every wave that fits the preview is fought. Adds "gain" and "source" to the answer.
fn rehearsed(g: &Game, others: &[Pick], req: &Value, mut out: Value, whole: bool, fill: bool, began: Instant) -> Res<Value> {
    let offers = out.as_object_mut().and_then(|o| o.remove("alternatives"));
    let Some(ask) = req.get("rehearse").filter(|x| !x.is_null()) else { return Ok(out) };
    let size = |i: usize| ask.get(i).and_then(Value::as_u64).map(|x| x as usize).ok_or("rehearse: [candidates, battles]");
    let budget = crate::rehearsal::Budget::new(size(0)?, size(1)?)?;
    let deadline = num(req, "seconds").filter(|s| *s >= 0.0 && s.is_finite()).map(|s| began + Duration::from_secs_f64(s.min(600.0)));
    if g.deploy_count() == 0 || deadline.is_some_and(|t| Instant::now() >= t) { return Ok(out); }
    let boss = g.boss_wave.is_some();
    if boss {
        // Preview matching may use the first template for an unread leader. A fight needs its actual pool.
        let Some(id) = live_leader(g) else { return Ok(out) };
        if g.d.round_cfg(g.round).and_then(|r| text(&r["bossTemplates"], id)).is_none() { return Ok(out); }
        let hp = crate::env::sim_ctx().data.raw["game"]["bossRules"]["poolHp"][id].as_f64();
        if !hp.is_some_and(|n| n > 0.0) { return Ok(out); }
    }
    let mut waves = vec![full_wave(g)];
    for pick in others {
        let mut other = g.clone();
        other.setup.picks[g.round as usize] = Some(pick.clone());
        waves.push(full_wave(&other));
    }
    let terms = Terms { start: teach::board_plan(g), tiles: tiles_of(&req["state"]["self"]), whole, fill };
    let mut answer = crate::placement::Proposal::new(crate::placement::parse_plan(&out["plan"])?, text(&out, "source").unwrap_or("proposal"));
    answer.fallback = out["fallback"].take();
    answer.alternatives = offers.as_ref().and_then(Value::as_array).into_iter().flatten()
        .filter_map(|x| Some((x[0].as_str()?.to_owned(), crate::placement::parse_plan(&x[1]).ok()?))).collect();
    crate::rehearsal::choose(g, &mut answer, &terms.start, budget, &crate::rehearsal::Arena::new(g, boss, waves),
        &|seat, plan| terms.settle(seat, plan), deadline);
    out["changed"] = json!(teach::sig_of(&answer.plan) != teach::sig_of(&terms.start));
    out["plan"] = teach::plan_out(&answer.plan);
    out["fallback"] = answer.fallback;
    out["gain"] = answer.gain;
    out["source"] = answer.source;
    Ok(out)
}
/// The caller's layout, and whether its rows decide the summons too ("whole", a bundle with the summon phase). The summons that
/// wait in hand are shown only when the caller lets the board be completed: their rows make no sense to one who moves operators alone.
fn generated(g: &mut Game, place: Place, own: &Value, fill: bool) -> Res<(Value, bool)> {
    if g.deploy_count() == 0 { return Ok((json!({ "plan": [], "changed": false, "fallback": null }), false)); }
    let mut state = generator_state(g, own);
    if fill { state["summons"] = teach::summon_info(g); }
    let mut out = place(&state)?;
    let whole = out.as_object_mut().and_then(|o| o.remove("whole")).is_some_and(|x| x == json!(true)) && out["fallback"].is_null();
    Ok((out, whole))
}
/// How a layout reaches the seat. `whole`: its rows decide the summons too, so what it leaves in hand stays there, whichever
/// layout is chosen. Otherwise `fill` puts the waiting summons on the free tiles they suit best. `tiles`: the caller's
/// deployable tiles, unrestricted only when omitted.
struct Terms { start: Plan, tiles: Option<Vec<Key>>, whole: bool, fill: bool }
impl Terms {
    /// A `whole` layout that is refused leaves the seat as it was.
    fn settle(&self, g: &mut Game, plan: &Plan) -> bool {
        let same = teach::sig_of(plan) == teach::sig_of(&self.start);
        if self.whole {
            let open = |k: &Key| self.tiles.as_ref().is_none_or(|t| t.contains(k)) || self.start.iter().any(|x| x.1 == *k);
            return same || (plan.iter().all(|x| open(&x.1)) && crate::placement::apply(g, plan).is_ok());
        }
        let ok = same || teach::apply_plan(g, &teach::plan_out(plan), 8);
        if ok && self.fill { g.place_summons_on(self.tiles.as_deref()); }
        ok
    }
}
/// The plan on the board, then the summons: those now standing where they did not, as [id, owner uid, "row,col", dir]. An operator
/// just fielded brings summons the screen has yet to show, so a uid would mean nothing to the caller. "plan" keeps the rows of
/// the operators and of the summons that did not move.
fn field(g: &mut Game, own: &Value, out: &mut Value, whole: bool) -> Vec<Value> {
    type Summon = (u16, Option<u32>, Key, Dir);
    let standing = |g: &Game| -> Vec<(u32, Summon)> {
        g.board.v.iter().filter(|x| x.1.kind == Kind::Token).map(|(k, p)| (p.uid, (p.id, p.owner_uid, *k, p.dir.unwrap_or(Dir::Right)))).collect()
    };
    let before = standing(g);
    let terms = Terms { start: teach::board_plan(g), tiles: tiles_of(own), whole, fill: true };
    let tokens: BTreeSet<u32> = before.iter().map(|x| x.0).chain(g.hand.iter().chain(&g.temp).flatten().filter(|p| p.kind == Kind::Token).map(|p| p.uid)).collect();
    let plan = crate::placement::parse_plan(&out["plan"]);
    if !plan.as_ref().is_ok_and(|p| terms.settle(g, p)) {
        if whole {
            out["plan"] = teach::plan_out(&terms.start);
            out["changed"] = json!(false);
            out["fallback"] = json!("the layout did not apply");
        }
        g.place_summons_on(terms.tiles.as_deref());
    }
    let after = standing(g);
    if let Some(rows) = out["plan"].as_array_mut() {
        if whole {
            rows.retain(|x| x[0].as_u64().is_none_or(|u| !tokens.contains(&(u as u32))));
            rows.extend(before.iter().filter(|b| after.iter().any(|a| a.1 == b.1)).map(|(u, (_, _, k, dir))| json!([u, key_str(*k), dir.as_str()])));
        }
    }
    after.into_iter().filter(|a| !before.iter().any(|b| b.1 == a.1)).map(|(_, (id, owner, k, dir))| json!([g.d.token_ids[id as usize], owner, key_str(k), dir.as_str()])).collect()
}

/// Apply prep-end traits after placement so positional effects reach the preview.
/// Omit the offer, shop and funds bookkeeping that cannot affect this fight.
pub fn prep_end(g: &mut Game) {
    let _ = g.set_ready(true);
    g.resolve_stash();
    let mut ev = Ev { round: Some(g.round), ..Default::default() };
    g.dispatch(Hook::PrepEnd, &mut ev);
    g.resolve_stash();
    g.recompute();
}

/// A normal round fought once with the seat's own pieces, after the hypothetical "actions" ({"name": "buy", "slot"} or {"name":
/// "sell", "uid"}): {"loss", "leaks", "funds", "offers", "board": [[uid, id, "row,col", dir, [equipment id]]]}. The board is completed as in
/// `layout`.
pub fn evaluate(sh: &Shared, place: Place, req: &Value) -> Res<Value> {
    let _view = ViewGuard::new();
    let mut g = known_seat(sh, req)?;
    if g.boss_wave.is_some() { return Err("a leader round has no single-seat forecast".into()); }
    let own = &req["state"]["self"];
    for a in list(req, "actions") {
        match text(a, "name") {
            Some("buy") => g.buy(int(a, "slot").and_then(|i| usize::try_from(i).ok()).ok_or("slot")?),
            Some("sell") => g.sell(int(a, "uid").and_then(|u| u32::try_from(u).ok()).ok_or("uid")?),
            x => return Err(format!("unknown action {x:?}")),
        }.map_err(|e| e.to_string())?;
    }
    let (funds, offers, lp) = (g.funds, g.offers.len(), g.lp);
    fill(&mut g, own);
    let (mut plan, whole) = generated(&mut g, place, own, true)?;
    field(&mut g, own, &mut plan, whole);
    prep_end(&mut g);
    let wave = full_wave(&g);
    let board: Plan = g.board.v.iter().map(|(k, p)| (p.uid, *k, p.dir.unwrap_or(Dir::Right))).collect();
    let fought = teach::Teacher::new(teach::TeachCfg::from_env(), false).eval_normal(&mut g, &crate::env::sim_ctx(), &wave, &board, &[1]);
    let [loss, leaks, ..] = fought.res[0];
    Ok(json!({ "loss": teach::jn(loss.min(lp)), "leaks": teach::jn(leaks), "funds": teach::jn(funds), "offers": offers,
        "board": board.iter().filter_map(|(u, k, dir)| g.piece(*u).filter(|p| p.kind == Kind::Chess)
            .map(|p| json!([u, g.d.ch_raw(p.id).id, key_str(*k), dir.as_str(), p.items.iter().map(|i| &g.d.it(i.id).id).collect::<Vec<_>>()]))).collect::<Vec<_>>() }))
}

/// The chance that the board as it stands kills the enemy of a bounty card ("card").
pub fn kill_chance(sh: &Shared, req: &Value) -> Res<Value> {
    let _view = ViewGuard::new();
    Ok(json!(known_seat(sh, req)?.bounty_kill_chance(req.get("card").ok_or("card")?)))
}

/// The operator a full hand gives up at the end of a prep, as in training: its uid, or null when none may go.
pub fn weakest(sh: &Shared, req: &Value) -> Res<Value> {
    let _view = ViewGuard::new();
    Ok(json!(seat(sh, req)?.0.weakest_hand(true, false)))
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
