//! Both sparse and complete observations are sets of physical cells.
use super::*;
use crate::game::{key_str, Loc};

pub(super) fn path_of(loc: Loc) -> String {
    let cell = match loc {
        Loc::Hand(i) | Loc::Temp(i) => i.to_string(),
        Loc::Board(k) => key_str(k),
        Loc::Equipped { .. } => unreachable!(),
    };
    format!("/self/{}/{cell}", loc.area())
}

fn at<'a>(g: &'a Game, loc: Loc) -> Option<&'a Piece> {
    match loc {
        Loc::Hand(i) => g.hand[i].as_ref(),
        Loc::Temp(i) => g.temp.get(i)?.as_ref(),
        Loc::Board(k) => g.board.get(k),
        Loc::Equipped { .. } => unreachable!(),
    }
}

fn cells(g: &Game, screen: &mut Screen, req: &Value) -> Res<Vec<(Loc, Value)>> {
    let own = &req["state"]["self"];
    let mut out = vec![];
    for (area, key, size) in [("hand", "hand", HAND_SIZE), ("temp", "rack", TEMP_SIZE), ("board", "board", 0)] {
        let field = path(area);
        let prefix = format!("{field}/");
        let row_loc = |i| if area == "hand" { Loc::Hand(i) } else { Loc::Temp(i) };
        if !req[key].is_null() {
            if own.get(area).is_some() {
                return Err(format!("cannot mix full and partial {area}"));
            }
            for (slot, v) in req[key].as_object().ok_or("expected slot map")? {
                let loc = if area == "board" {
                    let (r, c) = slot.split_once(',').ok_or("expected row,col")?;
                    let coord = |s: &str| s.parse::<u16>().map(i32::from).map_err(|_| "invalid coordinate");
                    Loc::Board((coord(r)?, coord(c)?))
                } else {
                    row_loc(slot.parse::<usize>().ok().filter(|i| *i < size).ok_or("invalid slot")?)
                };
                if path_of(loc) != format!("{prefix}{slot}") {
                    return Err("invalid slot".into());
                }
                out.push((loc, v.clone()));
            }
        } else if let Some(row) = own.get(area) {
            if flag(req, "layout") && screen.needs.keys().any(|k| k == &field || k.starts_with(&prefix)) {
                continue;
            }
            let row = row.as_array().ok_or("invalid row")?;
            if row.len() < size || area == "hand" && row.len() != size {
                return Err("invalid row size".into());
            }
            screen.needs.retain(|k, _| k != &field && !k.starts_with(&prefix));
            if area == "board" {
                let mut seen = BTreeSet::new();
                for v in row {
                    let coord = |k| int(v, k).and_then(|n| i32::try_from(n).ok()).ok_or("missing board coordinate");
                    let pos = (coord("row")?, coord("col")?);
                    if !seen.insert(pos) {
                        return Err("duplicate tile".into());
                    }
                    out.push((Loc::Board(pos), v.clone()));
                }
                for pos in g.board.order().into_iter().filter(|k| !seen.contains(k)) {
                    out.push((Loc::Board(pos), Value::Null));
                }
            } else {
                out.extend(row.iter().enumerate().map(|(i, p)| (row_loc(i), p.clone())));
            }
        }
    }
    Ok(out)
}

fn uid(v: &Value) -> Res<u32> {
    v.as_u64().filter(|x| (1..=1_000_000_000).contains(x)).map(|x| x as u32).ok_or("invalid uid".into())
}

/// Reserve every explicit identity before matching. Prefer the same cell, then
/// match a single unclaimed copy to a single unexplained observation.
pub(super) fn correct(g: &mut Game, screen: &mut Screen, req: &Value) -> Res<()> {
    let own = &req["state"]["self"];
    let base = own["uidBase"].as_u64().unwrap_or(0);
    if base > 1_000_000_000 {
        return Err("invalid uidBase".into());
    }
    g.uid_seq = g.uid_seq.max(base as u32);
    let mut high = g.uid_seq;
    let mut reads = cells(g, screen, req)?;
    if reads.is_empty() {
        return Ok(());
    }
    let mut claimed = BTreeSet::new();
    for (_, v) in &reads {
        if !v.is_null() && !v.is_object() {
            return Err("invalid cell".into());
        }
        for id in v.get("uid").into_iter().chain(list(v, "itemUids")) {
            let id = uid(id)?;
            high = high.max(id);
            if !claimed.insert(id) {
                return Err("duplicate uid".into());
            }
        }
    }
    let explicit = claimed.clone();
    let mut old = reads
        .iter()
        .filter_map(|(loc, _)| at(g, *loc))
        .chain(g.temp.iter().skip(TEMP_SIZE).flatten())
        .map(|p| (p.uid, p))
        .collect::<BTreeMap<_, _>>();
    let mut unexplained = BTreeMap::new();
    for (loc, v) in &mut reads {
        let observed_uid = v["uid"].as_u64();
        if v.is_null() || observed_uid.is_some_and(|id| g.find(id as u32).is_some()) {
            continue;
        }
        if text(v, "id").is_none() {
            if !flag(v, "occupied") {
                return Err("missing observed identity".into());
            }
            continue;
        }
        let card = kind_id(g.d, v)?;
        if let Some(p) = at(g, *loc).filter(|p| observed_uid.is_none() && (p.kind, p.id) == card && claimed.insert(p.uid)) {
            v["uid"] = json!(p.uid);
        } else {
            *unexplained.entry(v["id"].to_string()).or_insert(0) += 1;
        }
    }
    // A holder may still move to an ID-only destination in this frame.
    // Only expose attachments from measured departures to the same matcher.
    for (loc, v) in &reads {
        let Some(p) = at(g, *loc) else { continue };
        if p.items.is_empty() || claimed.contains(&p.uid) || flag(v, "occupied") && text(v, "id").is_none() {
            continue;
        }
        if reads.iter().any(|(_, dest)| dest.get("uid").is_none() && text(dest, "id") == Some(&g.d.ch(p.id).id)) {
            continue;
        }
        old.extend(p.items.iter().filter(|it| it.uid != 0).map(|it| (it.uid, it)));
    }
    let mut changes = Vec::new();
    for (loc, mut v) in reads {
        let key = path_of(loc);
        screen.needs.remove(&key);
        if v.is_null() || flag(&v, "occupied") && text(&v, "id").is_none() {
            if !v.is_null() {
                screen.needs.insert(key, OCCUPIED.into());
            }
            changes.push((loc, None));
            continue;
        }
        let card = kind_id(g.d, &v)?;
        let previous = if let Some(id) = v.get("uid") {
            g.piece(uid(id)?).filter(|p| (p.kind, p.id) == card)
        } else {
            let mut matches = old.values().copied().filter(|p| (p.kind, p.id) == card && !claimed.contains(&p.uid));
            let only = matches.next().filter(|_| matches.next().is_none() && unexplained[&v["id"].to_string()] == 1);
            let id = only.map_or_else(
                || {
                    high += 1;
                    high
                },
                |p| p.uid,
            );
            claimed.insert(id);
            v["uid"] = json!(id);
            only
        };
        let supplied = explicit.contains(&uid(&v["uid"])?);
        let p = import::piece(g.d, &v, previous, || {
            // Zero marks an attachment missing its externally assigned identity.
            if supplied {
                return 0;
            }
            high += 1;
            high
        })?;
        changes.push((loc, p));
    }
    let len = list(own, "temp").len();
    if len > TEMP_SIZE || flag(req, "layout") && len == TEMP_SIZE {
        g.temp.resize(len, None);
    }
    for (loc, p) in changes {
        match loc {
            Loc::Hand(i) => g.hand[i] = p,
            Loc::Temp(i) => g.temp[i] = p,
            Loc::Board(k) => {
                if let Some(p) = p {
                    g.board.set(k, p);
                } else {
                    g.board.delete(k);
                }
            }
            Loc::Equipped { .. } => unreachable!(),
        }
    }
    let mut ids = BTreeSet::new();
    let visible = g.hand.iter().chain(g.temp.iter().take(TEMP_SIZE)).flatten().chain(g.board.v.iter().map(|(_, p)| p));
    for p in visible {
        for u in std::iter::once(p.uid).chain(p.items.iter().map(|it| it.uid).filter(|&u| u != 0)) {
            if !ids.insert(u) {
                return Err("duplicate uid".into());
            }
        }
    }
    // A five-slot observation only covers the visible prefix.
    let mut tail = g.temp.split_off(TEMP_SIZE);
    tail.retain(|p| p.as_ref().is_some_and(|p| !ids.contains(&p.uid)));
    g.temp.extend(tail);
    if high > 1_000_000_000 {
        return Err("invalid uidBase".into());
    }
    g.uid_seq = high;
    import::summon_owners(g);
    g.bonds = g.compute_bonds();
    Ok(())
}
