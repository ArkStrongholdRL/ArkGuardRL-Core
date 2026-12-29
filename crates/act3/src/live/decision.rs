//! Economy candidates and actions the player can execute on the observed board.
use super::import::{known_seat, seat};
use super::layout::{destination, tiles_of};
use super::{flag, int, list, num, text, Res};
use crate::diy::{BringSt, ViewGuard};
use crate::econ::{cands::{Act, Cand, EnumExtra}, encode::St, tokens::Toks};
use crate::env::Shared;
use crate::game::{Game, Kind, Loc};
use serde_json::{json, Value};

fn uids(v: &Value, k: &str) -> Vec<u32> { list(v, k).iter().filter_map(|x| x.as_u64()).map(|x| x as u32).collect() }

/// a decision as the net reads it, and the action each candidate stands for
pub struct Decision { pub tok: Toks, pub cands: Vec<Cand>, pub acts: Vec<Value> }

pub fn decision(sh: &Shared, req: &Value) -> Res<Decision> {
    let _view = ViewGuard::new();
    let (mut g, _) = seat(sh, req)?;
    if text(req, "phase") == Some("diy") { g.lp = g.d.start_lp(g.band_id.as_deref().unwrap_or(crate::env::DEFAULT_BAND)) as f64; }
    decide(sh, &mut g, req, &req["state"], int(&req["stats"], "steps").unwrap_or(0), None)
}

pub(super) fn decide(sh: &Shared, g: &mut Game, req: &Value, state: &Value, steps: i64,
    needs: Option<&std::collections::BTreeMap<String, String>>) -> Res<Decision> {
    let (m, own) = (&state["match"], &state["self"]);
    let phase = text(req, "phase").ok_or("no phase")?;
    let st = St { refreshes: g.rc.refreshes, buys: g.rc.buys, sells: g.rc.sells, steps };
    let exclude: Vec<&str> = list(req, "exclude").iter().filter_map(|x| x.as_str()).collect();
    let excluded = |id: &str| exclude.iter().any(|p| id.starts_with(p));
    if phase == "offer" && g.offers.is_empty() { return Err("no reward offer".into()); }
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
    let unread = |area: &str, cell: &str| needs.is_some_and(|n|
        n.contains_key(&format!("/self/{area}")) || n.contains_key(&format!("/self/{area}/{cell}")));
    let tiles: Vec<_> = tiles_of(own).unwrap_or_default().into_iter().filter(|(r,c)|
        !unread("board", &format!("{r},{c}")) && !list(own,"board").iter().any(|p|
            flag(p,"occupied") && int(p,"row") == Some(*r as i64) && int(p,"col") == Some(*c as i64))).collect();
    let known_free = |area: &str, i: usize| !unread(area, &i.to_string()) && own[area][i].is_null();
    let bench = g.hand.iter().enumerate().position(|(i,x)| x.is_none() && known_free("hand",i));
    let level = own.get("shop").and_then(|s| num(s, "upgradePrice")).is_some();
    let mut acts = vec![];
    cands.retain(|c| {
        if let Some(needs) = needs {
            let (op, slot) = match c.act {
                Act::Buy(i) => ("buy", Some(i)),
                Act::Offer(i) => ("reward", Some(i)),
                Act::Level => ("upgrade", None),
                Act::Field(_) | Act::Bench(_) => ("move", None),
                Act::Refresh | Act::Freeze | Act::Sell(_) | Act::Equip(..) => (c.act.kind(), None),
                _ => ("", None),
            };
            if matches!(op, "buy" | "freeze" | "upgrade" | "refresh") &&
                (!g.offers.is_empty() || flag(&own["shop"], "rewardPending")) { return false; }
            if !op.is_empty() && !super::session::View::missing_inputs(own, needs, op, slot).is_empty() { return false; }
        }
        let mut act: Value = serde_json::from_str(&c.act.json()).unwrap();
        let item_ok = |g: &Game, u: u32| g.piece(u).is_some_and(|p| p.kind != Kind::Item || !excluded(&g.d.it(p.id).id));
        let ok = match c.act {
            Act::Link(..) | Act::SkipOffer | Act::Command(_) | Act::Destroy(_) => false,
            // the game wants a free slot even when the copy would merge at once
            Act::Buy(i) => g.shop.slots[i].as_ref().is_some_and(|s| s.base_price.is_finite() && g.hand_slot(s.kind).is_some_and(|i| known_free(if s.kind == Kind::Item { "temp" } else { "hand" },i)) && (s.kind != Kind::Item || !excluded(&g.d.it(s.id).id))),
            Act::Offer(i) => { let s = &g.offers[0].slots[i]; s.kind != Kind::Item || !excluded(&g.d.it(s.id).id) }
            Act::Equip(i, _) => item_ok(g, i),
            Act::Level => level,
            Act::Sell(u) => matches!(g.find(u), Some(Loc::Hand(_) | Loc::Board(_))) && g.piece(u).is_some_and(|p| p.kind == Kind::Chess),
            Act::Field(u) => match destination(g, u, &tiles) { Some((row, col)) => { act["to"] = json!({"area": "board", "row": row, "col": col}); true } None => false },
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
