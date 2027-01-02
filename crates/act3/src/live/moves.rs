//! The moves that turn the seat's board into a target layout. Every move is one of the player's own,
//! tried on a copy of the Game, so every rule about them stays in `player`.
use super::{layout::tiles_of, list, Res};
use crate::game::{key_str, Dir, Game, Key, Kind, Loc, Piece, HAND_SIZE};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Goal {
    /// uid → tile and facing of every operator that ends on the board.
    chess: BTreeMap<u32, (Key, Dir)>,
    /// (tile, facing, summon, owner uid). Summons change uid as they go out and back, so they have none here.
    tokens: Vec<(Key, Dir, u16, u32)>,
    allowed: Vec<Key>,
}

#[derive(Clone, Copy)]
enum To { Board(Key, Dir), Hand(usize) }

fn dir_of(p: &Piece) -> Dir { p.dir.unwrap_or(Dir::Right) }

fn dir_of_uid(g: &Game, uid: u32) -> Dir { g.piece(uid).map_or(Dir::Right, dir_of) }

fn on_board(g: &Game, uid: u32) -> Option<Key> {
    g.board.v.iter().find(|x| x.1.uid == uid).map(|x| x.0)
}

/// The same record with the same equipment: which copy stands where makes no difference.
fn kind_of(p: &Piece) -> (u16, Vec<u16>) {
    let mut items: Vec<u16> = p.items.iter().map(|i| i.id).collect();
    items.sort_unstable();
    (p.id, items)
}

fn tile(s: &str) -> Res<Key> {
    let (r, c) = s.split_once(',').ok_or("invalid tile")?;
    Ok((r.parse().map_err(|_| "invalid row")?, c.parse().map_err(|_| "invalid column")?))
}

/// `plan` and `summons` as `layout` answers them.
fn goal(g: &Game, req: &Value, own: &Value) -> Res<Goal> {
    let uid = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("invalid uid");
    let facing = |v: &Value| v.as_str().and_then(Dir::parse).ok_or("invalid direction");
    let mut chess: Vec<(u32, Key, Dir)> = vec![];
    let mut tokens = vec![];
    let mut taken = BTreeSet::new();
    let mut named = BTreeSet::new();
    for row in req["plan"].as_array().ok_or("missing plan")? {
        let (u, k, d) = (uid(&row[0])?, tile(row[1].as_str().ok_or("invalid tile")?)?, facing(&row[2])?);
        let p = g.piece(u).ok_or_else(|| format!("no piece {u}"))?;
        if !named.insert(u) { return Err(format!("piece {u} is placed twice")); }
        match p.kind {
            Kind::Chess => chess.push((u, k, d)),
            Kind::Token => tokens.push((k, d, p.id, p.owner_uid.ok_or_else(|| format!("summon {u} has no owner"))?)),
            Kind::Item => continue,
        }
        if !taken.insert(k) { return Err(format!("tile {} is used twice", key_str(k))); }
    }
    for row in list(req, "summons") {
        let name = row[0].as_str().ok_or("invalid summon")?;
        let id = *g.d.token_ix.get(name).ok_or_else(|| format!("unknown summon {name}"))?;
        let (owner, k, d) = (uid(&row[1])?, tile(row[2].as_str().ok_or("invalid tile")?)?, facing(&row[3])?);
        if !taken.insert(k) { return Err(format!("tile {} is used twice", key_str(k))); }
        tokens.push((k, d, id, owner));
    }

    // Hand each tile to an identical operator already standing on it, and the summons follow the tile.
    let planned: BTreeSet<u32> = chess.iter().map(|x| x.0).collect();
    let mut owners = BTreeMap::new();
    let mut out: BTreeMap<u32, (Key, Dir)> = BTreeMap::new();
    let kinds: BTreeSet<_> = chess.iter().map(|x| kind_of(g.piece(x.0).unwrap())).collect();
    for kind in kinds {
        let rows: Vec<_> = chess.iter().filter(|x| kind_of(g.piece(x.0).unwrap()) == kind).copied().collect();
        let mut kept = BTreeMap::new();
        for &(_, k, _) in &rows {
            if let Some(p) = g.board.get(k).filter(|p| p.kind == Kind::Chess && kind_of(p) == kind) { kept.insert(k, p.uid); }
        }
        let used: BTreeSet<u32> = kept.values().copied().collect();
        let mut rest: Vec<u32> = rows.iter().map(|x| x.0).filter(|u| !used.contains(u)).collect();
        // Copies already on the board move before one from the hand takes a place.
        rest.sort_by_key(|&u| on_board(g, u).is_none());
        let mut rest = rest.into_iter();
        for (planned_uid, k, d) in rows {
            let u = kept.get(&k).copied().or_else(|| rest.next()).ok_or("too few identical operators")?;
            owners.insert(planned_uid, u);
            out.insert(u, (k, d));
        }
    }
    // A copy that was only stood in for is no longer planned; its summons are nobody's target.
    for t in &mut tokens {
        t.3 = owners.get(&t.3).copied().unwrap_or(t.3);
        if !out.contains_key(&t.3) && planned.contains(&t.3) { return Err(format!("summon owner {} is not placed", t.3)); }
    }
    let mut allowed: Vec<Key> = match tiles_of(own) {
        Some(t) => t,
        None => g.clone().deploy_map_now().iter().map(|x| x.0).collect(),
    };
    allowed.sort_unstable();
    Ok(Goal { chess: out, tokens, allowed })
}

/// Why the target itself can never be reached, if the rules already say so.
fn refused(g: &Game, goal: &Goal) -> Option<String> {
    let mut probe = g.clone();
    if goal.chess.len() as i64 > probe.deploy_cap() { return Some(format!("{} operators exceed the deployment limit", goal.chess.len())); }
    for (&u, &(k, _)) in &goal.chess {
        let p = probe.piece(u)?.clone();
        let name = g.d.ch(p.id).id.clone();
        if !goal.allowed.contains(&k) && on_board(g, u) != Some(k) { return Some(format!("{} is not a usable tile", key_str(k))); }
        if !probe.legal(&p, k.0, k.1, None) { return Some(format!("{name} ({u}) cannot stand at {}", key_str(k))); }
    }
    for &(k, _, id, owner) in &goal.tokens {
        let name = g.d.token_ids[id as usize].clone();
        let Some(&(at, dir)) = goal.chess.get(&owner) else { return Some(format!("{name}: owner {owner} is not in the layout")) };
        let mut p = probe.new_piece(Kind::Token, id);
        p.owner_uid = Some(owner);
        if !probe.legal(&p, k.0, k.1, Some((at, owner, dir))) { return Some(format!("{name} of {owner} cannot stand at {}", key_str(k))); }
    }
    None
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

/// One of the player's moves on a copy, or None when the game refuses it or it would cost something:
/// a piece pushed into the overflow row, or a summon lost by an operator that stays on the board.
fn step<'d>(g: &Game<'d>, uid: u32, to: To) -> Option<Game<'d>> {
    let mut next = g.clone();
    match to {
        To::Board(k, d) => next.move_to_board(uid, k.0, k.1, d).ok()?,
        To::Hand(i) => next.move_to_hand(uid, i).ok()?,
    }
    let overflow = |g: &Game| g.temp.iter().flatten().count();
    if overflow(&next) > overflow(g) { return None; }
    let after = held(&next);
    let lost = held(g).into_iter().any(|((owner, id), n)| {
        on_board(&next, owner).is_some() && after.get(&(owner, id)).copied().unwrap_or(0) < n
    });
    (!lost).then_some(next)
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

fn operators_done(g: &Game, goal: &Goal) -> BTreeSet<u32> {
    goal.chess.iter()
        .filter(|(&u, &(k, d))| g.board.get(k).is_some_and(|p| p.uid == u && p.dir == Some(d)))
        .map(|x| *x.0).collect()
}

/// The board tiles whose summon is already what the layout asks for there.
fn summons_done(g: &Game, goal: &Goal) -> BTreeSet<Key> {
    goal.tokens.iter()
        .filter(|&&(k, d, id, owner)| g.board.get(k).is_some_and(|p| p.kind == Kind::Token && p.id == id && p.owner_uid == Some(owner) && p.dir == Some(d)))
        .map(|x| x.0).collect()
}

/// Free tiles, those the layout has no use for first.
fn free_tiles(g: &Game, goal: &Goal) -> Vec<Key> {
    let wanted = |k: &Key| goal.chess.values().any(|x| x.0 == *k) || goal.tokens.iter().any(|x| x.0 == *k);
    let mut out: Vec<Key> = goal.allowed.iter().copied().filter(|&k| g.board.get(k).is_none()).collect();
    out.sort_by_key(wanted);
    out
}

/// Takes a piece off its tile: onto a free one, or back into the hand.
fn aside(g: &Game, goal: &Goal, uid: u32) -> Vec<(u32, To)> {
    let Some(p) = g.piece(uid) else { return vec![] };
    let dir = dir_of(p);
    let mut out: Vec<(u32, To)> = free_tiles(g, goal).into_iter().map(|k| (uid, To::Board(k, dir))).collect();
    // A summon returns to its stack, so any slot index will do for it.
    // The rightmost slot free once its own summons have left, which is where the withdraw button puts it.
    let own = |q: &Piece| q.kind == Kind::Token && q.owner_uid == Some(uid);
    let slot = (0..HAND_SIZE).rev().find(|&i| g.hand[i].as_ref().is_none_or(own)).or((p.kind == Kind::Token).then_some(0));
    out.extend(slot.map(|i| (uid, To::Hand(i))));
    out
}

/// What may have to give way before `uid` can reach `k`: whatever stands there, the owner of a summon
/// standing there (moved far enough, the summon falls back into the hand), operators that are leaving,
/// and summons, which are placed again afterwards.
fn makes_room(g: &Game, goal: &Goal, uid: u32, k: Key) -> Vec<(u32, To)> {
    let mut first = vec![];
    if let Some(p) = g.board.get(k).filter(|p| p.uid != uid) {
        first.push(p.uid);
        if let Some(owner) = p.owner_uid.filter(|&o| p.kind == Kind::Token && on_board(g, o).is_some()) { first.push(owner); }
    }
    first.extend(g.board.v.iter().map(|x| &x.1)
        .filter(|p| p.uid != uid && (p.kind == Kind::Token || !goal.chess.contains_key(&p.uid)))
        .map(|p| p.uid));
    first.into_iter().flat_map(|u| aside(g, goal, u)).collect()
}

struct Route<'d> { game: Game<'d>, steps: Vec<Value> }

impl<'d> Route<'d> {
    /// Makes the moves if the game takes every one of them and the result passes.
    fn take(&mut self, moves: &[(u32, To)], good: impl Fn(&Game) -> bool) -> bool {
        let mut game = self.game.clone();
        let mut steps = vec![];
        for &(uid, to) in moves {
            let Some(next) = step(&game, uid, to) else { return false };
            let mut sent = action(&game, uid, to);
            // A summon lands on its stack, whatever slot was named.
            if let (To::Hand(_), Some(p)) = (to, game.piece(uid).filter(|p| p.kind == Kind::Token)) {
                let stack = next.hand.iter().position(|q| q.as_ref().is_some_and(|q| q.id == p.id && q.owner_uid == p.owner_uid));
                if let Some(i) = stack { sent["to"]["idx"] = json!(i); }
            }
            steps.push(sent);
            game = next;
        }
        if !good(&game) { return false; }
        self.game = game;
        self.steps.extend(steps);
        true
    }

    /// Brings one more operator to its tile and facing without disturbing those already there.
    fn operator(&mut self, goal: &Goal) -> Result<bool, String> {
        let done = operators_done(&self.game, goal);
        let todo: Vec<(u32, Key, Dir)> = goal.chess.iter().filter(|x| !done.contains(x.0)).map(|(&u, &(k, d))| (u, k, d)).collect();
        if todo.is_empty() { return Ok(false); }
        let better = |u: u32, g: &Game| { let now = operators_done(g, goal); now.contains(&u) && now.is_superset(&done) };
        // One drag: onto a free tile, a swap on the field, or an exchange with the hand.
        for &(u, k, d) in &todo {
            if self.take(&[(u, To::Board(k, d))], |g| better(u, g)) { return Ok(true); }
        }
        for &(u, k, d) in &todo {
            for room in makes_room(&self.game, goal, u, k) {
                if self.take(&[room, (u, To::Board(k, d))], |g| better(u, g)) { return Ok(true); }
            }
        }
        // Hand and field both full: come on in place of an operator that is leaving. That alone is
        // progress; the way to its own tile is cleared on a later round.
        let leaving = |g: &Game| g.board.v.iter().filter(|x| x.1.kind == Kind::Chess && !goal.chess.contains_key(&x.1.uid)).map(|x| x.0).collect::<Vec<Key>>();
        let out = leaving(&self.game);
        let replaced = |g: &Game| leaving(g).len() < out.len() && operators_done(g, goal).is_superset(&done);
        for &(u, _, d) in &todo {
            for &at in &out {
                if self.take(&[(u, To::Board(at, d))], replaced) { return Ok(true); }
            }
        }
        // It may not be able to stand there: the one leaving steps onto a tile where it can.
        for &(u, _, d) in &todo {
            for &at in &out {
                let old = self.game.board.get(at).map_or(0, |p| p.uid);
                for k in free_tiles(&self.game, goal) {
                    if self.take(&[(old, To::Board(k, dir_of_uid(&self.game, old))), (u, To::Board(k, d))], replaced) { return Ok(true); }
                }
            }
        }
        let (u, k, _) = todo[0];
        Err(format!("no room to bring operator {u} to {}", key_str(k)))
    }

    fn summon(&mut self, goal: &Goal) -> Result<bool, String> {
        let done = summons_done(&self.game, goal);
        let Some(&(k, d, id, owner)) = goal.tokens.iter().find(|t| !done.contains(&t.0)) else { return Ok(false) };
        let operators = operators_done(&self.game, goal);
        let better = |g: &Game| {
            let now = summons_done(g, goal);
            now.contains(&k) && now.is_superset(&done) && operators_done(g, goal) == operators
        };
        let like = |p: &Piece| p.kind == Kind::Token && p.id == id && p.owner_uid == Some(owner);
        // One already on the field and not in its place moves before another leaves the hand.
        let mut from: Vec<u32> = self.game.board.v.iter().filter(|x| like(&x.1) && !done.contains(&x.0)).map(|x| x.1.uid).collect();
        from.extend(self.game.hand.iter().chain(self.game.temp.iter()).flatten().filter(|p| like(p)).map(|p| p.uid));
        for &u in &from {
            if self.take(&[(u, To::Board(k, d))], better) { return Ok(true); }
        }
        for &u in &from {
            for room in makes_room(&self.game, goal, u, k) {
                if self.take(&[room, (u, To::Board(k, d))], better) { return Ok(true); }
            }
        }
        Err(format!("no way to put {} of operator {owner} at {}", self.game.d.token_ids[id as usize], key_str(k)))
    }

    /// Withdraws what the layout leaves out. Summons that cannot be taken back may stay; the count is returned.
    fn clear(&mut self, goal: &Goal) -> Result<usize, String> {
        loop {
            let done = summons_done(&self.game, goal);
            let extra: Vec<(Kind, u32)> = self.game.board.v.iter()
                .filter(|(k, p)| match p.kind {
                    Kind::Chess => !goal.chess.contains_key(&p.uid),
                    _ => !done.contains(k),
                })
                .map(|x| (x.1.kind, x.1.uid)).collect();
            // Operators first: a summon sent back could take the only slot one of them needs.
            let mut extra = extra;
            extra.sort_by_key(|x| x.0 != Kind::Chess);
            let moved = extra.iter().any(|&(_, u)| {
                aside(&self.game, goal, u).into_iter().filter(|x| matches!(x.1, To::Hand(_))).any(|m| self.take(&[m], |_| true))
            });
            if moved { continue; }
            if let Some(&(_, u)) = extra.iter().find(|x| x.0 == Kind::Chess) { return Err(format!("no free slot to withdraw operator {u}")); }
            return Ok(extra.len());
        }
    }
}

/// Operators first, then their summons, then whatever is left over. Every round puts one more piece where
/// it belongs for good, so this ends.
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
