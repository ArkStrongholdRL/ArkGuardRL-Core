//! Board rows, generator validation and in-game moves for a proposed layout.
//! Use placement::apply when a rejected proposal must leave the seat untouched.
use crate::data::Data;
use crate::game::{key_str, Dir, Game, Key, Kind, Piece, Plan};
use crate::jsv;
use serde_json::{json, Value};

pub fn plan_out(plan: &Plan) -> Value { Value::Array(plan.iter().map(|(u, k, d)| json!([u, key_str(*k), d.as_str()])).collect()) }
/// boardPlan(ps): the board in insertion order
pub(crate) fn board_plan(g: &Game) -> Plan { g.board.v.iter().map(|(k, p)| (p.uid, *k, p.dir.unwrap_or(Dir::Right))).collect() }

/// sigOf(plan): the layout's signature (sorted `uid@r,c:dir`)
pub(crate) fn sig_of(plan: &Plan) -> String {
    let mut v: Vec<String> = plan.iter().map(|(u, k, d)| format!("{}@{}:{}", u, key_str(*k), d.as_str())).collect();
    v.sort();
    v.join(" ")
}

/// a JSON value in a JS template string / String(v)
fn js_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => crate::jsmath::num_to_string(n.as_f64().unwrap_or(f64::NAN)),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".into(),
        Value::Array(a) => a.iter().map(|x| if x.is_null() { String::new() } else { js_str(x) }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// Generated samples use JS tile coercions. Public requests go through parse_plan.
pub(crate) fn plan_of_json(v: &Value) -> Option<Plan> {
    let mut out = vec![];
    for e in v.as_array()? {
        let a = e.as_array()?;
        let u = a.first()?.as_f64()? as u32;
        let ks = js_str(a.get(1)?); let (r, c) = ks.split_once(',')?;
        let d = a.get(2)?.as_str().and_then(Dir::parse)?;
        out.push((u, (r.trim().parse().ok()?, c.trim().parse().ok()?), d));
    }
    Some(out)
}

/// genCheck(ps, plan): None when the plan puts every board piece exactly once on a tile the game lets it stand on
/// (PlayerState._legal: deploy map and placement class, 指令 marks, a summon's owner range at its owner's planned tile and
/// facing), else the reason
pub fn gen_check(g: &mut Game, plan: &[Value]) -> Option<String> {
    let board: Vec<(Key, Piece)> = g.board.v.clone();
    let by_uid = |u: &Value| -> Option<usize> { let x = u.as_f64()?; board.iter().position(|b| b.1.uid as f64 == x) };
    let mut seen: Vec<usize> = vec![];
    let mut occ: Vec<String> = vec![];
    // (board index, the plan's tile string, dir, r, c, the plan's uid as written)
    let mut wh: Vec<(usize, String, Dir, i32, i32, String)> = vec![];
    for e in plan {
        let a = match e.as_array() { Some(a) if a.len() >= 3 => a, _ => return Some("bad entry".into()) };
        let (u, k, d) = (&a[0], &a[1], &a[2]);
        let bi = match by_uid(u) { Some(i) => i, None => return Some(format!("{} not on the board", js_str(u))) };
        if seen.contains(&bi) { return Some(format!("{} twice", js_str(u))); }
        let ks = js_str(k);
        if occ.contains(&ks) { return Some(format!("{} twice", ks)); }
        let dir = match d.as_str().and_then(Dir::parse) { Some(x) => x, None => return Some(format!("bad dir {}", js_str(d))) };
        let parts: Vec<&str> = ks.split(',').collect();
        let (r, c) = (jsv::str_to_number(parts[0]), parts.get(1).map(|x| jsv::str_to_number(x)).unwrap_or(f64::NAN));
        let int = |x: f64| x.is_finite() && x.fract() == 0.0;
        if !int(r) || !int(c) { return Some(format!("bad tile {}", ks)); }
        seen.push(bi); occ.push(ks.clone()); wh.push((bi, ks, dir, r as i32, c as i32, js_str(u)));
    }
    if seen.len() != board.len() { return Some("missing pieces".into()); }
    for (bi, ks, dir, r, c, us) in &wh {
        let (bk, p) = (&board[*bi].0, &board[*bi].1);
        match p.kind {
            Kind::Chess => { if !g.legal(p, *r, *c, None) { return Some(format!("{} ({}) on {}", us, g.d.ch(p.id).id, ks)); } }
            Kind::Token => {
                let owner = p.owner_uid.and_then(|ou| board.iter().position(|b| b.1.uid == ou)).filter(|&oi| board[oi].1.kind == Kind::Chess)
                    .and_then(|oi| wh.iter().find(|w| w.0 == oi)).map(|w| ((w.3, w.4), board[w.0].1.uid, w.2));
                if !g.legal(p, *r, *c, owner) { return Some(format!("summon {} ({}) on {}", us, g.d.token_ids[p.id as usize], ks)); }
            }
            Kind::Item => { if *ks != key_str(*bk) || *dir != p.dir.unwrap_or(Dir::Right) { return Some(format!("{} ({}) moved", us, p.kind.as_str())); } }
        }
    }
    None
}

/// apply(m, ps, plan, passes): the board into the plan (several passes — the edit picker 4, ECON_GEN 8; a move onto an
/// occupied tile swaps)
pub fn apply_plan(g: &mut Game, plan: &Value, passes: usize) -> bool {
    // (uid, the plan's tile text, Number() of its parts, dir): JS compares the board key with the plan's text (`loc.key ===
    // k`), so a plan that passed genCheck with " 3,4" moves but never counts as placed
    let rows: Vec<(u32, String, Key, Dir)> = plan.as_array().unwrap().iter().map(|x| {
        let ks = js_str(&x[1]);
        let k: Vec<i32> = ks.split(',').map(|v| jsv::str_to_number(v) as i32).collect();
        (x[0].as_f64().unwrap() as u32, ks, (k[0], k[1]), Dir::parse(x[2].as_str().unwrap()).unwrap())
    }).collect();
    let at = |g: &Game, u: u32, ks: &str, d: Dir| -> bool { g.board.v.iter().find(|x| x.1.uid == u).map(|x| key_str(x.0) == ks && x.1.dir.unwrap_or(Dir::Right) == d).unwrap_or(false) };
    for _ in 0..passes {
        let mut moved = false;
        for (u, ks, k, d) in &rows {
            if g.find(*u).is_none() { continue; }
            if at(g, *u, ks, *d) { continue; }
            if g.move_to_board(*u, k.0, k.1, *d).is_ok() { moved = true; }
        }
        if !moved { break; }
    }
    rows.iter().all(|(u, ks, _, d)| at(g, *u, ks, *d))
}

// ---------------------------------------------------------------- summons in a layout (2026-12-18)
// A layout may field the seat's summons itself: its rows are the operators (each once, as before) and then, optionally, summons —
// a row names either a summon standing on the board (at most once) or a stack waiting in the 整备区 / the overflow queue (once per
// copy it fields). A summon on the board that the layout does not name goes back to its stack. Summons never count toward the
// deploy cap. The game's own moves decide what is legal (placement class, deploy map, the summoner's range at its new place).

/// Summons the battle engine cannot fight with as board pieces (a battle with one on the board would stop with "not yet
/// implemented"): no layout may field them and bot::place_summons leaves them in the 整备区. Empty since 2026-12-18 — 狼群's
/// token kit and 白铁's 铁钳号 device were the two, found with training/train/gen/summon_kits.py and ported the same day
/// (sim/content/kits/vigil.rs wolf_piece_kit, batch_a/specials.rs crab_kit); the list stays for a kind a later version adds.
pub const SUMMON_NO_SIM: [&str; 0] = [];
pub fn summon_no_sim(d: &Data, tid: u16) -> bool { SUMMON_NO_SIM.contains(&d.token_ids[tid as usize].as_str()) }

/// whether a layout changes which summons stand on the board: it names a piece that is not on the board (a stack) or leaves a
/// board summon out. Such a layout goes through realize_plan; any other is a plain board plan (apply_plan / plan_board)
pub fn summon_change(g: &Game, plan: &Plan) -> bool {
    plan.iter().any(|x| !g.board.v.iter().any(|b| b.1.uid == x.0)) || g.board.v.iter().any(|b| b.1.kind == Kind::Token && !plan.iter().any(|x| x.0 == b.1.uid))
}

/// a layout with summon rows played with the game's own moves: every summon whose summoner is on the board goes back to its
/// stack (Game::lift_summons), the operators take their tiles (apply_plan), then each summon row fields one copy from its stack
/// (move_to_board: the game's legality). Ok(the board as a plain plan) when every row stands where the layout put it; Err(why)
/// otherwise — the game is then left as far as the moves got, so call it on a copy when the layout may fail
pub fn realize_plan(g: &mut Game, plan: &Plan) -> Result<Plan, String> {
    let owners: Vec<u32> = g.board.v.iter().filter(|x| x.1.kind == Kind::Chess).map(|x| x.1.uid).collect();
    let mut chess: Plan = vec![];
    // (summoner uid, token id, tile, facing) per summon row; `fixed`: the rows of pieces the layout may not move
    let mut toks: Vec<(u32, u16, Key, Dir)> = vec![];
    let mut fixed: Plan = vec![];
    for &(u, k, dir) in plan {
        let (kind, id, own, on_board) = match g.find(u) {
            Some(l) if !matches!(l, crate::game::Loc::Equipped { .. }) => { let p = g.at(l); (p.kind, p.id, p.owner_uid, matches!(l, crate::game::Loc::Board(_))) }
            _ => return Err(format!("uid {} is not a piece of this seat", u)),
        };
        match kind {
            Kind::Chess => { if !on_board { return Err(format!("operator {} is not on the board", u)); } chess.push((u, k, dir)); }
            Kind::Token => match own.filter(|o| owners.contains(o)) {
                Some(o) => toks.push((o, id, k, dir)),
                None => { if !on_board { return Err(format!("summon {} has no summoner on the board", u)); } fixed.push((u, k, dir)); }
            },
            Kind::Item => { if !on_board { return Err(format!("item {} is not on the board", u)); } fixed.push((u, k, dir)); }
        }
    }
    for &(u, k, dir) in &fixed {
        let ok = g.board.v.iter().any(|x| x.1.uid == u && x.0 == k && x.1.dir.unwrap_or(Dir::Right) == dir);
        if !ok { return Err(format!("piece {} may not move", u)); }
    }
    for u in &owners { if !chess.iter().any(|x| x.0 == *u) { return Err(format!("operator {} is missing", u)); } }
    g.lift_summons();
    if !apply_plan(g, &plan_out(&chess), 8) { return Err("the operators did not apply".into()); }
    for &(o, tid, k, dir) in &toks {
        let name = &g.d.token_ids[tid as usize];
        let su = g.summon_stack(o, tid).ok_or_else(|| format!("no copy of {} left for {}", name, o))?;
        g.move_to_board(su, k.0, k.1, dir).map_err(|e| format!("{} of {} at {}: {}", name, o, key_str(k), e))?;
    }
    for &(u, k, dir) in &chess {
        if !g.board.v.iter().any(|x| x.1.uid == u && x.0 == k && x.1.dir.unwrap_or(Dir::Right) == dir) { return Err(format!("operator {} is not at {}", u, key_str(k))); }
    }
    for &(o, tid, k, dir) in &toks {
        let ok = matches!(g.board.get(k), Some(p) if p.kind == Kind::Token && p.owner_uid == Some(o) && p.id == tid && p.dir.unwrap_or(Dir::Right) == dir);
        if !ok { return Err(format!("{} of {} did not stay at {}", g.d.token_ids[tid as usize], o, key_str(k))); }
    }
    let want = toks.len() + fixed.iter().filter(|x| matches!(g.board.get(x.1), Some(p) if p.kind == Kind::Token)).count();
    let have = g.board.v.iter().filter(|x| x.1.kind == Kind::Token).count();
    if have != want { return Err(format!("{} summons on the board, the layout fields {}", have, want)); }
    Ok(board_plan(g))
}
