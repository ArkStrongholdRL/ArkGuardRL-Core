//! Generator inputs, live deployment, rehearsal and single-round evaluation.
use super::import::{known_seat, seat};
use super::wave::{full_wave, live_leader};
use super::{flag, int, list, num, prep_end, text, Place, Res};
use crate::diy::ViewGuard;
use crate::env::Shared;
use crate::game::{key_str, Dir, Game, Key, Kind, Piece, Plan};
use crate::jsv;
use crate::placement::{plan, snapshot};
use crate::waves::Pick;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// the first free tile, in the caller's order, that takes a benched operator
pub(super) fn destination(g: &mut Game, uid: u32, tiles: &[Key]) -> Option<Key> {
    let p = g.piece(uid)?.clone();
    tiles.iter().copied().find(|&k| !g.board.has(k) && g.legal(&p, k.0, k.1, None))
}

pub(super) fn tiles_of(own: &Value) -> Option<Vec<Key>> {
    Some(own.get("deployTiles")?.as_object()?.keys()
        .filter_map(|k| { let (r, c) = k.split_once(',')?; Some((r.parse().ok()?, c.parse().ok()?)) }).collect())
}

fn generator_state(g: &mut Game, own: &Value) -> Value {
    let wave = full_wave(g);
    let boss = g.boss_wave.is_some();
    let mut out = snapshot::state_of(g, &wave, boss);
    for p in out["pieces"].as_array_mut().into_iter().flatten() { if p["d"].is_null() { p["d"] = json!("RIGHT"); } }
    let tiles = own.get("deployTiles").and_then(|x| x.as_object());
    if let (Some(t), Some(map)) = (tiles, out["deployMap"].as_array_mut()) { map.retain(|x| x[0].as_str().is_some_and(|k| t.contains_key(k))); }
    out
}

/// The placement generator's input for the seat as it stands (snapshot::state_of), on the tiles the caller can use.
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
pub type Prepared<'a> = &'a dyn Fn(&Value, &crate::placement::Prep) -> Res<Value>;

pub fn layout(sh: &Shared, place: Place, req: &Value) -> Res<Value> {
    layout_with_prep(sh, &|s, _| place(s), req)
}
pub fn layout_with_prep(sh: &Shared, place: Prepared, req: &Value) -> Res<Value> {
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
    let tiles = tiles_of(&req["state"]["self"]);
    let Some(ask) = req.get("rehearse").filter(|x| !x.is_null()) else {
        if flag(req, "adjustPositional") && out["fallback"].is_null() {
            let base = crate::placement::parse_plan(&out["plan"])?;
            if let Some(p) = crate::placement::positional::direct(g, &base, tiles.as_deref()).as_ref() {
                out["changed"] = json!(plan::sig_of(p) != plan::sig_of(&plan::board_plan(g)));
                out["plan"] = plan::plan_out(p);
                out["source"] = json!("positional");
            }
        }
        return Ok(out);
    };
    let size = |i: usize| ask.get(i).and_then(Value::as_u64).map(|x| x as usize).ok_or("rehearse: [candidates, battles]");
    let budget = crate::rehearsal::Budget::new(size(0)?, size(1)?)?;
    let deadline = num(req, "seconds").filter(|s| *s >= 0.0 && s.is_finite()).map(|s| began + Duration::from_secs_f64(s.min(600.0)));
    if g.deploy_count() == 0 || deadline.is_some_and(|t| Instant::now() >= t) { return Ok(out); }
    let boss = g.boss_wave.is_some();
    if boss {
        // Preview matching may use the first template for an unread leader. A fight needs its actual pool.
        let Some(id) = live_leader(g) else { return Ok(out) };
        if g.d.round_cfg(g.round).and_then(|r| text(&r["bossTemplates"], id)).is_none() { return Ok(out); }
        let hp = crate::battle::sim_ctx().data.raw["game"]["bossRules"]["poolHp"][id].as_f64();
        if !hp.is_some_and(|n| n > 0.0) { return Ok(out); }
    }
    let mut waves = vec![full_wave(g)];
    for pick in others {
        let mut other = g.clone();
        other.setup.picks[g.round as usize] = Some(pick.clone());
        waves.push(full_wave(&other));
    }
    let terms = Terms { start: plan::board_plan(g), tiles, whole, fill };
    let mut answer = crate::placement::Proposal::new(crate::placement::parse_plan(&out["plan"])?, text(&out, "source").unwrap_or("proposal"));
    answer.fallback = out["fallback"].take();
    answer.alternatives = offers.as_ref().and_then(Value::as_array).into_iter().flatten()
        .filter_map(|x| Some((x[0].as_str()?.to_owned(), crate::placement::parse_plan(&x[1]).ok()?))).collect();
    crate::rehearsal::choose(g, &mut answer, &terms.start, budget, &crate::rehearsal::Arena::new(g, boss, waves),
        &|seat, plan| terms.settle(seat, plan), deadline, terms.tiles.as_deref());
    out["changed"] = json!(plan::sig_of(&answer.plan) != plan::sig_of(&terms.start));
    out["plan"] = plan::plan_out(&answer.plan);
    out["fallback"] = answer.fallback;
    out["gain"] = answer.gain;
    out["source"] = answer.source;
    Ok(out)
}
/// The caller's layout, and whether its rows decide the summons too ("whole", a bundle with the summon phase). The summons that
/// wait in hand are shown only when the caller lets the board be completed: their rows make no sense to one who moves operators alone.
fn generated(g: &mut Game, place: Prepared, own: &Value, fill: bool) -> Res<(Value, bool)> {
    if g.deploy_count() == 0 { return Ok((json!({ "plan": [], "changed": false, "fallback": null }), false)); }
    let mut state = generator_state(g, own);
    if fill { state["summons"] = snapshot::summon_info(g); }
    let tiles = tiles_of(own);
    let mut out = crate::placement::with_prep(g, tiles.as_deref(), |prep| place(&state, prep))?;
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
        let same = plan::sig_of(plan) == plan::sig_of(&self.start);
        if self.whole {
            let open = |k: &Key| self.tiles.as_ref().is_none_or(|t| t.contains(k)) || self.start.iter().any(|x| x.1 == *k);
            return same || (plan.iter().all(|x| open(&x.1)) && crate::placement::apply(g, plan).is_ok());
        }
        let ok = same || plan::apply_plan(g, &plan::plan_out(plan), 8);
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
    let terms = Terms { start: plan::board_plan(g), tiles: tiles_of(own), whole, fill: true };
    let tokens: BTreeSet<u32> = before.iter().map(|x| x.0).chain(g.hand.iter().chain(&g.temp).flatten().filter(|p| p.kind == Kind::Token).map(|p| p.uid)).collect();
    let plan = crate::placement::parse_plan(&out["plan"]);
    if !plan.as_ref().is_ok_and(|p| terms.settle(g, p)) {
        if whole {
            out["plan"] = plan::plan_out(&terms.start);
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

/// Reposition only the recorded lineup. Never auto-equip or substitute a fallback.
pub(super) fn benchmark_layout(g: &mut Game, place: Prepared, req: &Value) -> Res<()> {
    let own = &req["state"]["self"];
    let (first, whole) = generated(g, place, own, true)?;
    let out = rehearsed(g, &[], req, first, whole, true, Instant::now())?;
    if !out["fallback"].is_null() { return Err(format!("layout fallback: {}", out["fallback"])); }
    let terms = Terms { start: plan::board_plan(g), tiles: tiles_of(own), whole, fill: true };
    if !terms.settle(g, &crate::placement::parse_plan(&out["plan"])?) {
        return Err("illegal candidate layout".into());
    }
    Ok(())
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
    let (mut plan, whole) = generated(&mut g, &|s, _| place(s), own, true)?;
    field(&mut g, own, &mut plan, whole);
    prep_end(&mut g);
    let wave = full_wave(&g);
    let board: Plan = g.board.v.iter().map(|(k, p)| (p.uid, *k, p.dir.unwrap_or(Dir::Right))).collect();
    let [loss, leaks, ..] = crate::battle::preview::normal(&mut g, &crate::battle::sim_ctx(), &wave, &board, 1, None);
    Ok(json!({ "loss": jsv::jn(loss.min(lp)), "leaks": jsv::jn(leaks), "funds": jsv::jn(funds), "offers": offers,
        "board": board.iter().filter_map(|(u, k, dir)| g.piece(*u).filter(|p| p.kind == Kind::Chess)
            .map(|p| json!([u, g.d.ch_raw(p.id).id, key_str(*k), dir.as_str(), p.items.iter().map(|i| &g.d.it(i.id).id).collect::<Vec<_>>()]))).collect::<Vec<_>>() }))
}

#[cfg(test)]
#[test]
fn direct_layout_adjustment_is_opt_in_and_respects_the_callers_tiles() {
    let d = crate::data::Data::load(&crate::data::version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 137);
    g.phase = crate::game::Phase::Prep;
    g.round = 14;
    g.deploy_map = Some(vec![((10, 3), true), ((10, 6), true), ((10, 7), false), ((9, 4), true)]);
    for (id, k) in [("chess_char_5_17_a", (10, 3)), ("chess_char_4_17_a", (10, 7)), ("chess_char_3_13_a", (9, 4))] {
        let mut p = g.new_piece(Kind::Chess, d.cid(id).unwrap());
        p.dir = Some(Dir::Right);
        g.board.set(k, p);
    }
    g.recompute();
    let base = plan::plan_out(&plan::board_plan(&g));
    let run = |req: Value| rehearsed(&g, &[], &req, json!({"plan": base, "fallback": null}), false, false, Instant::now()).unwrap();
    assert_eq!(run(json!({}))["plan"], base);
    assert_eq!(run(json!({"adjustPositional": true, "state": {"self": {"deployTiles": {}}}}))["plan"], base);
    let out = run(json!({"adjustPositional": true, "state": {"self": {"deployTiles": {"10,6": true}}}}));
    assert_eq!(out["source"], "positional");
    assert_eq!(out["plan"][0][1], "10,6");
    assert_eq!(plan::plan_out(&plan::board_plan(&g)), base);
}
