//! Physical observations. Omitted cells are untouched, null is a vacancy,
//! and occupied without an identity is never a sale target.
use super::*;

#[derive(Clone)]
pub(super) struct Read {
    pub area: &'static str,
    pub path: String,
    index: usize,
    tile: Option<(i64, i64)>,
    pub value: Value,
}

fn tile(p: &Value) -> Option<(i64, i64)> {
    Some((int(p, "row")?, int(p, "col")?))
}

pub(super) fn parse(req: &Value) -> Res<Vec<Read>> {
    let mut reads = Vec::new();
    for (key, area, size) in [
        ("hand", "hand", HAND_SIZE),
        ("rack", "temp", TEMP_SIZE),
        ("board", "board", 0),
    ] {
        if req[key].is_null() {
            continue;
        }
        let cells = req[key].as_object().ok_or("expected slot map")?;
        if req["state"]["self"].get(area).is_some() {
            return Err(format!("cannot mix full and partial {area}"));
        }
        for (slot, raw) in cells {
            let mut value = raw.clone();
            if !value.is_null() && !value.is_object() {
                return Err("invalid cell".into());
            }
            let mut index = 0;
            let mut pos = None;
            if area == "board" {
                let (r, c) = slot.split_once(',').ok_or("expected row,col")?;
                let r = r.parse::<u16>().map_err(|_| "invalid row")?;
                let c = c.parse::<u16>().map_err(|_| "invalid col")?;
                if *slot != format!("{r},{c}") {
                    return Err("invalid board key".into());
                }
                pos = Some((r.into(), c.into()));
                if !value.is_null() {
                    value["row"] = json!(r);
                    value["col"] = json!(c);
                }
            } else {
                index = slot.parse().map_err(|_| "invalid slot")?;
                if index >= size || *slot != index.to_string() {
                    return Err(format!("invalid {key} slot"));
                }
            }
            reads.push(Read {
                area,
                index,
                tile: pos,
                path: format!("/self/{area}/{slot}"),
                value,
            });
        }
    }
    Ok(reads)
}

// Interpret a complete row in the same physical coordinates as sparse
// reads. An omitted board tile is a measured vacancy only on a full scan.
fn full_cells(view: &View, own: &Value) -> Res<Vec<Read>> {
    let mut cells = Vec::new();
    for area in AREAS {
        if !complete_row(area, &own[area]) {
            continue;
        }
        let row = list(own, area);
        for (index, value) in row.iter().enumerate() {
            let pos = if area == "board" {
                Some(tile(value).ok_or("missing board coordinates")?)
            } else {
                None
            };
            let slot = pos.map_or_else(|| index.to_string(), |(r, c)| format!("{r},{c}"));
            cells.push(Read {
                area,
                index,
                tile: pos,
                path: format!("/self/{area}/{slot}"),
                value: value.clone(),
            });
        }
        if area == "board" {
            for pos in list(&view.state["self"], area).iter().filter_map(tile) {
                if !row.iter().any(|v| tile(v) == Some(pos)) {
                    cells.push(Read {
                        area,
                        index: row.len(),
                        tile: Some(pos),
                        path: format!("/self/board/{},{}", pos.0, pos.1),
                        value: Value::Null,
                    });
                }
            }
        }
    }
    Ok(cells)
}

// Explicit destinations win over same-slot guesses. Only a uniquely
// displaced copy can follow an ID-only read to a different physical cell.
pub(super) fn resolve_frame(
    view: &View,
    delta: &mut Value,
    reads: &mut [Read],
    high: &mut u64,
) -> Res<()> {
    let own = &delta["self"];
    let mut complete = full_cells(view, own)?;
    let mut claimed = BTreeSet::new();
    let full = AREAS.iter().flat_map(|a| list(own, a));
    for piece in full.chain(reads.iter().map(|r| &r.value)) {
        for uid in piece.get("uid").into_iter().chain(list(piece, "itemUids")) {
            if let Some(uid) = uid.as_u64() {
                claimed.insert(uid);
                *high = (*high).max(uid);
            }
        }
    }
    *high = (*high).max(own["uidBase"].as_u64().unwrap_or(0));
    if *high > 1_000_000_000 {
        return Err("invalid uid or uidBase".into());
    }
    let mut displaced = Vec::new();
    let mut incoming = std::collections::BTreeMap::new();
    for read in reads.iter().chain(&complete) {
        if let Some(id) = text(&read.value, "id") {
            // Several newly visible copies, even identified ones, can
            // mean a replacement rather than a unique relocation.
            if read.get(&view.state).and_then(|p| text(p, "id")) != Some(id) {
                *incoming.entry(id.to_owned()).or_insert(0) += 1;
            }
        }
        if let Some(old) = read.get(&view.state) {
            // A different explicit UID displaces even a copy of the same card.
            let replaced = read.value["uid"].is_u64() && read.value["uid"] != old["uid"];
            if old["uid"].is_u64()
                && (replaced
                    || read.value.is_null()
                    || text(&read.value, "id").is_some() && old["id"] != read.value["id"])
            {
                displaced.push(old);
            }
        }
    }
    if list(own, "temp").len() <= TEMP_SIZE {
        displaced.extend(list(&view.state["self"], "temp").iter().skip(TEMP_SIZE));
    }
    let mut unresolved: Vec<_> = reads
        .iter_mut()
        .chain(
            complete
                .iter_mut()
                .filter(|r| text(&r.value, "id").is_some() && r.value.get("uid").is_none()),
        )
        .collect();
    unresolved.sort_by(|a, b| a.path.cmp(&b.path));
    for read in unresolved {
        let ambiguous = text(&read.value, "id")
            .and_then(|id| incoming.get(id))
            .is_some_and(|&n| n > 1);
        let candidates = if ambiguous {
            &[][..]
        } else {
            displaced.as_slice()
        };
        read.resolve(view, candidates, &mut claimed, high)?;
    }
    for cell in complete {
        if !cell.value.is_null() {
            delta["self"][cell.area][cell.index] = cell.value;
        }
    }
    Ok(())
}

impl Read {
    pub fn get<'a>(&self, state: &'a Value) -> Option<&'a Value> {
        let row = state["self"][self.area].as_array()?;
        match self.tile {
            Some(pos) => Some(
                row.iter()
                    .find(|p| tile(p) == Some(pos))
                    .unwrap_or(&Value::Null),
            ),
            None => row.get(self.index),
        }
    }

    fn resolve(
        &mut self,
        view: &View,
        displaced: &[&Value],
        claimed: &mut BTreeSet<u64>,
        high: &mut u64,
    ) -> Res<()> {
        if self.value.is_null() || text(&self.value, "id").is_none() {
            return Ok(());
        }
        let old = self.get(&view.state).unwrap_or(&Value::Null);
        let value = &mut self.value;
        let unnumbered = value.get("uid").is_none();
        let mut previous = view.slot_hints.get(&self.path).unwrap_or(old);
        if value.get("uid").is_none() {
            let available = |p: &Value| {
                p["id"] == value["id"]
                    && p["uid"].as_u64().is_some_and(|uid| !claimed.contains(&uid))
            };
            if !available(previous) {
                let mut matches = displaced.iter().copied().filter(|p| available(p));
                if let (Some(candidate), None) = (matches.next(), matches.next()) {
                    previous = candidate;
                }
            }
            let uid = if available(previous) {
                previous["uid"].as_u64().unwrap()
            } else {
                *high += 1;
                *high
            };
            claimed.insert(uid);
            value["uid"] = json!(uid);
        }
        let known = previous["id"] == value["id"] && previous["uid"].is_u64();
        if known && previous["uid"] == value["uid"] {
            for k in ["kind", "items", "meta", "boughtRound", "itemUids"] {
                if value.get(k).is_none()
                    && previous.get(k).is_some()
                    && (k != "itemUids" || previous["items"] == value["items"])
                {
                    value[k] = previous[k].clone();
                }
            }
        }
        view.carry_identity(value);
        if unnumbered && value.get("itemUids").is_none() && !list(value, "items").is_empty() {
            let count = list(value, "items").len() as u64;
            value["itemUids"] = json!(((*high + 1)..=(*high + count)).collect::<Vec<_>>());
            *high += count;
        }
        if !value["uid"].is_u64() || text(value, "kind").is_none() {
            return Err("missing piece kind or uid".into());
        }

        Ok(())
    }

    pub fn apply(&self, view: &mut View) -> Res<()> {
        if view.needs.contains_key(&path(self.area)) {
            return Ok(());
        }
        let old = self
            .get(&view.state)
            .ok_or("missing row for slot observation")?;
        let mut value = self.value.clone();
        if !value.is_null() && text(&value, "id").is_none() {
            if !flag(&value, "occupied") {
                return Err("missing observed identity or occupied flag".into());
            }
            if old["uid"].is_u64() {
                view.slot_hints.insert(self.path.clone(), old.clone());
            }
            value = json!({"occupied":true});
            if let Some((r, c)) = self.tile {
                value["row"] = json!(r);
                value["col"] = json!(c);
            }
            view.needs
                .insert(self.path.clone(), "occupied, identity unknown".into());
        } else {
            view.slot_hints.remove(&self.path);
            view.needs.remove(&self.path);
        }
        let row = view.state["self"][self.area]
            .as_array_mut()
            .ok_or("missing row")?;
        if let Some(pos) = self.tile {
            let i = row.iter().position(|p| tile(p) == Some(pos));
            match (i, value.is_null()) {
                (Some(i), true) => {
                    row.remove(i);
                }
                (Some(i), false) => row[i] = value,
                (None, false) => row.push(value),
                _ => (),
            }
        } else {
            row[self.index] = value;
        }
        Ok(())
    }
}

impl View {
    // A five-cell rack is only the visible prefix. A UID observed in a visible
    // destination has left the queue, even when the rack was not observed.
    pub(super) fn reconcile_overflow(&mut self, previous: &[Value]) {
        let own = &mut self.state["self"];
        let mut visible = BTreeSet::new();
        for area in AREAS {
            let limit = if area == "temp" {
                TEMP_SIZE
            } else {
                usize::MAX
            };
            for p in list(own, area).iter().take(limit) {
                visible.extend(p["uid"].as_u64());
                visible.extend(list(p, "itemUids").iter().filter_map(Value::as_u64));
            }
        }
        if let Some(row) = own["temp"].as_array_mut() {
            if row.len() == TEMP_SIZE {
                row.extend_from_slice(previous);
            }
            if row.len() > TEMP_SIZE {
                let tail = row.split_off(TEMP_SIZE);
                row.extend(
                    tail.into_iter()
                        .filter(|p| !p["uid"].as_u64().is_some_and(|u| visible.contains(&u))),
                );
            }
        }
    }
}
