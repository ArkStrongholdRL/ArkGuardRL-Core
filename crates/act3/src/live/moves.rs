//! The moves that turn the seat's board into a target layout. Every move is one of the player's own,
//! tried on a copy of the Game, so every rule about them stays in `player`.
use super::{layout::tiles_of, list, Res};
use crate::game::{key_str, Dir, Game, Key, Kind, Loc, Piece, HAND_SIZE, TEMP_SIZE};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Preparatory moves allowed before one that gets a piece to its place.
const DEPTH: usize = 2;
/// Positions looked at for one such step before it is given up.
const STATES: usize = 20_000;

/// The same record with the same equipment: which copy stands where makes no difference.
type Same = (u16, Vec<u16>);

pub(super) struct Goal {
    /// tile → which operator and facing.
    chess: BTreeMap<Key, (Same, Dir)>,
    /// (tile, facing, summon, its owner's tile). Neither uid matters: summons change theirs going out and back.
    tokens: Vec<(Key, Dir, u16, Key)>,
    allowed: BTreeSet<Key>,
}

#[derive(Clone, Copy)]
enum To { Board(Key, Dir), Hand(usize) }

fn dir_of(p: &Piece) -> Dir { p.dir.unwrap_or(Dir::Right) }

fn on_board(g: &Game, uid: u32) -> Option<Key> {
    g.board.v.iter().find(|x| x.1.uid == uid).map(|x| x.0)
}

fn kind_of(p: &Piece) -> Same {
    let mut items: Vec<u16> = p.items.iter().map(|i| i.id).collect();
    items.sort_unstable();
    (p.id, items)
}

fn tile(s: &str) -> Res<Key> {
    let (r, c) = s.split_once(',').ok_or("invalid tile")?;
    Ok((r.parse().map_err(|_| "invalid row")?, c.parse().map_err(|_| "invalid column")?))
}

/// Pieces the player can pick up: the board, the hand and the visible temp row.
fn visible<'a>(g: &'a Game) -> impl Iterator<Item = (Option<Key>, &'a Piece)> {
    g.board.v.iter().map(|(k, p)| (Some(*k), p))
        .chain(g.hand.iter().chain(g.temp.iter().take(TEMP_SIZE)).flatten().map(|p| (None, p)))
        .filter(|x| x.1.kind != Kind::Item)
}

/// `plan` and `summons` as `layout` answers them.
fn goal(g: &Game, req: &Value, own: &Value) -> Res<Goal> {
    let uid = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("invalid uid");
    let facing = |v: &Value| v.as_str().and_then(Dir::parse).ok_or("invalid direction");
    let place = |v: &Value| tile(v.as_str().ok_or("invalid tile")?);
    let mut chess = BTreeMap::new();
    let mut tiles_of_uid = BTreeMap::new();
    let mut summons = vec![];
    let mut named = BTreeSet::new();
    let mut taken = BTreeSet::new();
    let mut take = |k: Key| if taken.insert(k) { Ok(()) } else { Err(format!("tile {} is used twice", key_str(k))) };
    for row in req["plan"].as_array().ok_or("missing plan")? {
        let (u, k, d) = (uid(&row[0])?, place(&row[1])?, facing(&row[2])?);
        let p = g.piece(u).ok_or_else(|| format!("no piece {u}"))?;
        if !named.insert(u) { return Err(format!("piece {u} is placed twice")); }
        match p.kind {
            Kind::Chess => { take(k)?; chess.insert(k, (kind_of(p), d)); tiles_of_uid.insert(u, k); }
            Kind::Token => { take(k)?; summons.push((k, d, p.id, p.owner_uid.ok_or_else(|| format!("summon {u} has no owner"))?)); }
            Kind::Item => {}
        }
    }
    for row in list(req, "summons") {
        let name = row[0].as_str().ok_or("invalid summon")?;
        let id = *g.d.token_ix.get(name).ok_or_else(|| format!("unknown summon {name}"))?;
        let (owner, k, d) = (uid(&row[1])?, place(&row[2])?, facing(&row[3])?);
        take(k)?;
        summons.push((k, d, id, owner));
    }
    let tokens = summons.into_iter().map(|(k, d, id, owner)| {
        tiles_of_uid.get(&owner).map(|&at| (k, d, id, at)).ok_or_else(|| format!("summon owner {owner} is not in the layout"))
    }).collect::<Res<Vec<_>>>()?;
    let allowed = match tiles_of(own) {
        Some(t) => t.into_iter().collect(),
        None => g.clone().deploy_map_now().iter().map(|x| x.0).collect(),
    };
    Ok(Goal { chess, tokens, allowed })
}

/// Why the target itself can never be reached, if the rules already say so.
fn refused(g: &Game, goal: &Goal) -> Option<String> {
    let mut probe = g.clone();
    if goal.chess.len() as i64 > probe.deploy_cap() { return Some(format!("{} operators exceed the deployment limit", goal.chess.len())); }
    let there = |g: &Game, k: Key| g.board.get(k).cloned();
    let copy = |same: &Same| visible(g).find(|x| x.1.kind == Kind::Chess && kind_of(x.1) == *same).map(|x| x.1.clone());
    for (&k, (same, _)) in &goal.chess {
        let p = copy(same)?;
        let standing = there(g, k).is_some_and(|q| q.kind == Kind::Chess && kind_of(&q) == *same);
        if !goal.allowed.contains(&k) && !standing { return Some(format!("{} is not a usable tile", key_str(k))); }
        if !probe.legal(&p, k.0, k.1, None) { return Some(format!("{} cannot stand at {}", g.d.ch(p.id).id, key_str(k))); }
    }
    for &(k, _, id, at) in &goal.tokens {
        let name = g.d.token_ids[id as usize].clone();
        let standing = there(g, k).is_some_and(|q| q.kind == Kind::Token && q.id == id);
        if !goal.allowed.contains(&k) && !standing { return Some(format!("{} is not a usable tile", key_str(k))); }
        let (same, dir) = goal.chess.get(&at)?;
        let owner = copy(same)?.uid;
        let mut p = probe.new_piece(Kind::Token, id);
        p.owner_uid = Some(owner);
        if !probe.legal(&p, k.0, k.1, Some((at, owner, *dir))) { return Some(format!("{name} cannot stand at {}", key_str(k))); }
    }
    None
}

fn position(g: &Game, uid: u32) -> Value {
    match g.find(uid) {
        Some(Loc::Board(k)) => json!({"area":"board","row":k.0,"col":k.1}),
        Some(Loc::Hand(i)) => json!({"area":"hand","idx":i}),
        Some(Loc::Temp(i)) => json!({"area":"temp","idx":i}),
        _ => Value::Null,
    }
}

/// The action `issue` takes for this move.
fn action(g: &Game, uid: u32, to: To) -> Value {
    match to {
        To::Board(k, d) => json!({"op":"move","uid":uid,"from":position(g, uid),"to":{"area":"board","row":k.0,"col":k.1},"dir":d.as_str()}),
        To::Hand(i) => json!({"op":"move","uid":uid,"from":position(g, uid),"to":{"area":"hand","idx":i}}),
    }
}

fn operators_done(g: &Game, goal: &Goal) -> BTreeSet<Key> {
    goal.chess.iter()
        .filter(|(&k, (same, d))| g.board.get(k).is_some_and(|p| p.kind == Kind::Chess && kind_of(p) == *same && p.dir == Some(*d)))
        .map(|x| *x.0).collect()
}

/// The board tiles whose summon is already what the layout asks for there.
fn summons_done(g: &Game, goal: &Goal) -> BTreeSet<Key> {
    goal.tokens.iter()
        .filter(|&&(k, d, id, at)| {
            let owner = g.board.get(at).map(|p| p.uid);
            g.board.get(k).is_some_and(|p| p.kind == Kind::Token && p.id == id && owner.is_some() && p.owner_uid == owner && p.dir == Some(d))
        })
        .map(|x| x.0).collect()
}

/// Operators on the field beyond the copies the layout asks for: (tile, uid).
fn leaving(g: &Game, goal: &Goal) -> Vec<(Key, u32)> {
    let mut wanted: BTreeMap<Same, usize> = BTreeMap::new();
    for (same, _) in goal.chess.values() { *wanted.entry(same.clone()).or_default() += 1; }
    let done = operators_done(g, goal);
    for k in &done { if let Some(n) = g.board.get(*k).and_then(|p| wanted.get_mut(&kind_of(p))) { *n = n.saturating_sub(1); } }
    g.board.v.iter().filter(|(k, p)| p.kind == Kind::Chess && !done.contains(k)).filter(|(_, p)| {
        match wanted.get_mut(&kind_of(p)) { Some(n) if *n > 0 => { *n -= 1; false } _ => true }
    }).map(|(k, p)| (*k, p.uid)).collect()
}

/// Summons on the field that the layout has no place for.
fn unasked(g: &Game, goal: &Goal) -> Vec<u32> {
    let done = summons_done(g, goal);
    g.board.v.iter().filter(|(k, p)| p.kind == Kind::Token && !done.contains(k)).map(|x| x.1.uid).collect()
}

/// Free tiles, those the layout has no use for first.
fn free_tiles(g: &Game, goal: &Goal) -> Vec<Key> {
    let wanted = |k: &Key| goal.chess.contains_key(k) || goal.tokens.iter().any(|x| x.0 == *k);
    let mut out: Vec<Key> = goal.allowed.iter().copied().filter(|&k| g.board.get(k).is_none()).collect();
    out.sort_by_key(wanted);
    out
}

/// The slot a withdrawal uses: the rightmost one free once the piece's own summons have left, as the button does.
fn slot_for(g: &Game, p: &Piece) -> Option<usize> {
    let own = |q: &Piece| q.kind == Kind::Token && q.owner_uid == Some(p.uid);
    (0..HAND_SIZE).rev().find(|&i| g.hand[i].as_ref().is_none_or(own))
        // A summon returns to its stack, so any slot index will do for it.
        .or((p.kind == Kind::Token).then_some(0))
}

/// Moves that only make way: a held summon goes out, which frees its slot; a piece on the field steps onto a
/// free tile (an operator also onto its own summon, which trades places) or back into the hand.
fn preparations(g: &Game, goal: &Goal) -> Vec<(u32, To)> {
    let free = free_tiles(g, goal);
    let mut out = vec![];
    for (at, p) in visible(g) {
        let planned = goal.tokens.iter().filter(|t| p.kind == Kind::Token && t.2 == p.id).map(|t| (t.0, t.1));
        let dir = match p.kind {
            Kind::Chess => goal.chess.values().find(|x| x.0 == kind_of(p)).map_or(dir_of(p), |x| x.1),
            _ => planned.clone().next().map_or(dir_of(p), |x| x.1),
        };
        if p.kind == Kind::Chess && at.is_none() { continue; }
        if at.is_none() { out.extend(planned.filter(|t| g.board.get(t.0).is_none()).map(|(k, d)| (p.uid, To::Board(k, d)))); }
        out.extend(free.iter().map(|&k| (p.uid, To::Board(k, dir))));
        if at.is_some() {
            out.extend(g.board.v.iter().filter(|x| p.kind == Kind::Chess && x.1.owner_uid == Some(p.uid)).map(|x| (p.uid, To::Board(x.0, dir))));
            out.extend(slot_for(g, p).map(|i| (p.uid, To::Hand(i))));
        }
    }
    out
}

/// One of the player's moves on a copy, or None when the game refuses it, it leaves the usable tiles, takes a
/// piece from the hidden queue, or would cost something: a piece pushed into that queue, or a summon lost by
/// an operator that stays on the board.
fn step<'d>(g: &Game<'d>, goal: &Goal, uid: u32, to: To) -> Option<Game<'d>> {
    if matches!(g.find(uid), Some(Loc::Temp(i)) if i >= TEMP_SIZE) { return None; }
    if matches!(to, To::Board(k, _) if !goal.allowed.contains(&k) && on_board(g, uid) != Some(k)) { return None; }
    let mut next = g.clone();
    match to {
        To::Board(k, d) => next.move_to_board(uid, k.0, k.1, d).ok()?,
        To::Hand(i) => next.move_to_hand(uid, i).ok()?,
    }
    let overflow = |g: &Game| g.temp.iter().skip(TEMP_SIZE).flatten().count();
    if overflow(&next) > overflow(g) { return None; }
    let after = held(&next);
    let lost = held(g).into_iter().any(|((owner, id), n)| {
        on_board(&next, owner).is_some() && after.get(&(owner, id)).copied().unwrap_or(0) < n
    });
    (!lost).then_some(next)
}

fn signature(g: &Game) -> String {
    let piece = |p: &Piece| match p.kind {
        Kind::Token => format!("t{}/{:?}x{:?}", p.id, p.owner_uid, p.count),
        _ => p.uid.to_string(),
    };
    let mut board: Vec<String> = g.board.v.iter().map(|(k, p)| format!("{}@{}{:?}", piece(p), key_str(*k), p.dir)).collect();
    board.sort();
    let mut held: Vec<String> = g.hand.iter().chain(g.temp.iter()).flatten().map(piece).collect();
    held.sort();
    format!("{}|{}", board.join(" "), held.join(" "))
}

/// Summons of each (owner, kind) the player has, on the field or off it.
fn held(g: &Game) -> BTreeMap<(u32, u16), i64> {
    let mut n = BTreeMap::new();
    let stacks = g.hand.iter().chain(g.temp.iter()).flatten();
    for p in g.board.v.iter().map(|x| &x.1).chain(stacks).filter(|p| p.kind == Kind::Token) {
        if let Some(o) = p.owner_uid { *n.entry((o, p.id)).or_insert(0) += p.count.unwrap_or(1).max(1); }
    }
    n
}

#[derive(Clone)]
struct Route<'d> { game: Game<'d>, steps: Vec<Value> }

impl<'d> Route<'d> {
    fn after(&self, goal: &Goal, uid: u32, to: To) -> Option<Route<'d>> {
        let next = step(&self.game, goal, uid, to)?;
        let mut sent = action(&self.game, uid, to);
        // A summon lands on its stack, whatever slot was named.
        if let (To::Hand(_), Some(p)) = (to, self.game.piece(uid).filter(|p| p.kind == Kind::Token)) {
            let stack = next.hand.iter().position(|q| q.as_ref().is_some_and(|q| q.id == p.id && q.owner_uid == p.owner_uid));
            if let Some(i) = stack { sent["to"]["idx"] = json!(i); }
        }
        let mut steps = self.steps.clone();
        steps.push(sent);
        Some(Route { game: next, steps })
    }

    fn try_one(&self, goal: &Goal, wanted: &impl Fn(&Game) -> Vec<(u32, To)>, good: &impl Fn(&Game) -> bool) -> Option<Route<'d>> {
        wanted(&self.game).into_iter().find_map(|(u, to)| self.after(goal, u, to).filter(|r| good(&r.game)))
    }

    /// Makes one of the wanted moves so that the result passes, after as few preparations as it takes.
    fn reach(&mut self, goal: &Goal, wanted: impl Fn(&Game) -> Vec<(u32, To)>, good: impl Fn(&Game) -> bool) -> bool {
        if let Some(found) = self.try_one(goal, &wanted, &good) { *self = found; return true; }
        let mut seen = HashSet::from([signature(&self.game)]);
        let mut level = vec![self.clone()];
        for depth in 1..=DEPTH {
            let mut next = vec![];
            for route in &level {
                for (u, to) in preparations(&route.game, goal) {
                    let Some(r) = route.after(goal, u, to) else { continue };
                    if !seen.insert(signature(&r.game)) { continue; }
                    if let Some(found) = r.try_one(goal, &wanted, &good) { *self = found; return true; }
                    if seen.len() >= STATES { return false; }
                    if depth < DEPTH { next.push(r); }
                }
            }
            level = next;
        }
        false
    }

    /// Brings one more operator to its place, or takes one that is leaving off the field.
    fn operator(&mut self, goal: &Goal) -> Result<bool, String> {
        let done = operators_done(&self.game, goal);
        if done.len() == goal.chess.len() { return Ok(false); }
        let out = leaving(&self.game, goal).len();
        let good = |g: &Game| {
            let now = operators_done(g, goal);
            now.is_superset(&done) && (now.len() > done.len() || leaving(g, goal).len() < out)
        };
        let wanted = |g: &Game| {
            let done = operators_done(g, goal);
            // Copies already on the field move before one from the hand takes a place.
            let copies = |same: &Same| visible(g).filter(|(at, p)| p.kind == Kind::Chess && kind_of(p) == *same && at.is_none_or(|k| !done.contains(&k))).map(|x| x.1.uid).collect::<Vec<_>>();
            let todo: Vec<(Vec<u32>, Key, Dir)> = goal.chess.iter().filter(|x| !done.contains(x.0)).map(|(&k, (same, d))| (copies(same), k, *d)).collect();
            let mut out: Vec<(u32, To)> = todo.iter().flat_map(|(us, k, d)| us.iter().map(|&u| (u, To::Board(*k, *d)))).collect();
            // Hand and field both full: come on in place of an operator that is leaving.
            for (at, _) in leaving(g, goal) {
                out.extend(todo.iter().flat_map(|(us, _, d)| us.iter().map(move |&u| (u, To::Board(at, *d)))));
            }
            out
        };
        if self.reach(goal, wanted, good) { return Ok(true); }
        let k = goal.chess.keys().find(|k| !done.contains(k)).copied().unwrap_or_default();
        Err(format!("no room to bring an operator to {}", key_str(k)))
    }

    fn summon(&mut self, goal: &Goal) -> Result<bool, String> {
        let done = summons_done(&self.game, goal);
        let Some(&(k, _, id, at)) = goal.tokens.iter().find(|t| !done.contains(&t.0)) else { return Ok(false) };
        let operators = operators_done(&self.game, goal);
        let good = |g: &Game| {
            let now = summons_done(g, goal);
            now.len() > done.len() && now.is_superset(&done) && operators_done(g, goal) == operators
        };
        let wanted = |g: &Game| {
            let done = summons_done(g, goal);
            goal.tokens.iter().filter(|t| !done.contains(&t.0)).flat_map(|&(k, d, id, at)| {
                let owner = g.board.get(at).map(|p| p.uid);
                visible(g).filter(|(from, p)| p.kind == Kind::Token && p.id == id && p.owner_uid == owner && from.is_none_or(|f| !done.contains(&f)))
                    .map(|x| (x.1.uid, To::Board(k, d))).collect::<Vec<_>>()
            }).collect()
        };
        if self.reach(goal, wanted, good) { return Ok(true); }
        let owner = self.game.board.get(at).map_or(0, |p| p.uid);
        Err(format!("no way to put {} of operator {owner} at {}", self.game.d.token_ids[id as usize], key_str(k)))
    }

    /// Withdraws what the layout leaves out. Summons that cannot be taken back may stay; the count is returned.
    fn clear(&mut self, goal: &Goal) -> Result<usize, String> {
        let operators = operators_done(&self.game, goal);
        let summons = summons_done(&self.game, goal);
        let kept = |g: &Game| operators_done(g, goal) == operators && summons_done(g, goal).is_superset(&summons);
        let withdraw = |g: &Game, uids: Vec<u32>| uids.into_iter()
            .filter_map(|u| g.piece(u).and_then(|p| slot_for(g, p)).map(|i| (u, To::Hand(i)))).collect::<Vec<_>>();
        // Operators first: a summon sent back could take the only slot one of them needs.
        loop {
            let out = leaving(&self.game, goal).len();
            if out == 0 { break; }
            let gone = self.reach(goal, |g| withdraw(g, leaving(g, goal).iter().map(|x| x.1).collect()), |g| kept(g) && leaving(g, goal).len() < out);
            if !gone { return Err("no free slot to withdraw an operator".into()); }
        }
        loop {
            let left = unasked(&self.game, goal);
            let moves = withdraw(&self.game, left.clone());
            let fewer = |g: &Game| kept(g) && unasked(g, goal).len() < left.len();
            match self.try_one(goal, &|_| moves.clone(), &fewer) {
                Some(found) => *self = found,
                None => return Ok(left.len()),
            }
        }
    }
}

/// Operators first, then their summons, then whatever is left over. Every round puts one more piece where
/// it belongs, or takes one off the field, for good, so this ends.
fn build(start: &Game, goal: &Goal) -> Res<(Vec<Value>, usize)> {
    let mut route = Route { game: start.clone(), steps: vec![] };
    while route.operator(goal)? {}
    while route.summon(goal)? {}
    let left = route.clear(goal)?;
    Ok((route.steps, left))
}

pub(super) fn reached(g: &Game, goal: &Goal) -> bool {
    operators_done(g, goal).len() == goal.chess.len() && summons_done(g, goal).len() == goal.tokens.len()
}

/// `{"status": "ok", "steps": [action…], "left": summons the layout does not mention that stay on the board}`
/// or `{"status": "unsolvable", "reason"}`.
pub(super) fn arrange(g: &Game, req: &Value, own: &Value) -> Res<(Value, Option<Goal>)> {
    let unsolvable = |reason: String| Ok((json!({"status":"unsolvable","reason":reason}), None));
    let goal = match goal(g, req, own) {
        Ok(goal) => goal,
        Err(reason) => return unsolvable(reason),
    };
    if let Some(reason) = refused(g, &goal) { return unsolvable(reason); }
    match build(g, &goal) {
        Ok((steps, left)) => Ok((json!({"status":"ok","steps":steps,"left":left}), Some(goal))),
        Err(reason) => unsolvable(reason),
    }
}
