//! Match a screen's enemy list to the possible round picks.
use super::{flag, int, list, num, text, Res};
use crate::data::Data;
use crate::env::Shared;
use crate::game::{Bounty, Game};
use crate::jsv;
use crate::waves::{field, Pick, Setup, Wave};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Measured solo-20 HP, movement, ATK and attack-speed bonus, rounds 1–15.
pub(super) fn enemy_scale(mode: &str, round: i64) -> Option<[f64; 4]> {
    const SOLO20: [[f64; 4]; 15] = [
        [1.2, 1.0, 1.1, 10.0], [1.44, 1.0, 1.21, 15.0], [1.44, 1.3, 1.21, 15.0],
        [1.73, 1.3, 1.33, 15.0], [2.25, 1.3, 1.33, 15.0], [2.7, 1.3, 1.46, 15.0],
        [3.23, 1.3, 1.61, 15.0], [3.88, 1.3, 1.77, 15.0], [4.85, 1.3, 1.77, 15.0],
        [6.31, 1.3, 1.77, 15.0], [7.57, 1.3, 1.95, 25.0], [9.84, 1.3, 1.95, 25.0],
        [10.23, 1.3, 1.95, 30.0], [12.28, 1.3, 2.14, 30.0], [15.96, 1.3, 2.14, 30.0],
    ];
    if mode != "mode_single_20" || round < 1 { return None; }
    SOLO20.get(round as usize - 1).copied()
}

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
            Row::new(&s.enemy_key, s.count, s.time, &field::preview_info(d, &s.enemy_key, route(s.route_index), boss, Some(leader)), boss, false)
        }).collect()
    }
    fn json(&self) -> Value {
        json!({ "enemyKey": self.key, "count": self.count, "gate": self.gate, "t": jsv::jn(self.t), "fly": self.fly, "elite": self.elite, "boss": self.boss,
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
            let full = match seen.boss { Some(b) => field::boss_wave_solo(d, &setup, round, b, d.is_solo()), None => field::normal_wave(d, &setup, round) };
            rows.extend(field::bounty_spawns(d, round, &full, seen.bounties, "ai_0", None).iter()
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

/// Set the observed wave on a fresh seat. Return the other possible picks, or None for an unknown wave.
pub(super) fn observe(g: &mut Game, m: &Value, own: &Value) -> Option<Vec<Pick>> {
    let d = g.d;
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
    known
}

pub(super) fn live_leader<'a>(g: &'a Game) -> Option<&'a str> {
    if g.round == g.d.boss_round() { g.boss_id.as_deref() } else { g.setup.hidden_boss_id.as_deref() }
}

/// The wave the seat's field meets, as battles read it.
pub(super) fn full_wave(g: &Game) -> field::WaveJs {
    if g.boss_wave.is_none() { return field::normal_wave(g.d, &g.setup, g.round); }
    field::boss_wave_solo(g.d, &g.setup, g.round, live_leader(g).unwrap_or(""), g.d.is_solo())
}
