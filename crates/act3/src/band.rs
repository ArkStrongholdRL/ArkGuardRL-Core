//! Generic 规程 strategy commands (bandCommands.js / bandCommandEffects.js).
//! The first vertical slice implements the command lifecycle and skill_mark_char_inst_tag;
//! other effect keys are added by table-driven handlers in later passes.
use crate::game::*;
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandTarget {
    None,
    Chess(u32),
    Shop(usize),
    Tile(i64, i64),
}

impl CommandTarget {
    pub fn json(&self) -> Value {
        match self {
            CommandTarget::None => json!({}),
            CommandTarget::Chess(uid) => json!({"uid": uid}),
            CommandTarget::Shop(slot) => json!({"slot": slot}),
            CommandTarget::Tile(row, col) => json!({"row": row, "col": col}),
        }
    }
}

pub fn params_of(buff: &Value) -> Map<String, Value> {
    let mut p = buff.get("bb").and_then(|x| x.as_object()).cloned().unwrap_or_default();
    if let Some(s) = buff.get("bbStr").and_then(|x| x.as_object()) {
        for (k, v) in s { p.insert(k.clone(), v.clone()); }
    }
    p
}

impl<'d> Game<'d> {
    pub fn skill_row_by_effect(&self, effect: &str) -> Option<Value> {
        let bands = self.d.file("bands")?.as_object()?;
        for b in bands.values() {
            for s in b.get("skills").and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) {
                if s.get("effectId").and_then(|x| x.as_str()) == Some(effect) { return Some(s.clone()); }
            }
        }
        None
    }

    pub fn command_skill_row(&self) -> Option<Value> {
        let effect = self.command.as_ref()?.current_effect_id.as_ref()?;
        self.skill_row_by_effect(effect)
    }

    /// commandView's usable check, without constructing the UI view.
    pub fn command_usable(&self) -> bool {
        let Some(skill) = self.command_skill_row() else { return false; };
        if skill.get("type").and_then(|x| x.as_str()) != Some("ACTIVE") { return false; }
        let Some(cmd) = self.command.as_ref() else { return false; };
        let Some(st) = cmd.records.iter().find(|r| Some(&r.effect_id) == cmd.current_effect_id.as_ref()) else { return false; };
        let round = self.round;
        let used = if st.round == round { st.used } else { 0 };
        let uses_left = match skill.get("availType").and_then(|x| x.as_str()).unwrap_or("DEFAULT") {
            "ALL_LIMIT" => Some((skill.get("availCount").and_then(|x| x.as_i64()).unwrap_or(0) - st.total_used).max(0)),
            "ROUND_RESET" => Some((skill.get("availCount").and_then(|x| x.as_i64()).unwrap_or(0) - used).max(0)),
            _ => None,
        };
        if uses_left == Some(0) || st.ready_round > round { return false; }
        if skill.get("unusableAtSpecialRecruit").and_then(|x| x.as_bool()).unwrap_or(false) && !self.offers.is_empty() { return false; }
        self.funds + 1e-9 >= st.current_cost
    }

    pub fn command_cost(&self) -> f64 {
        let cmd = match self.command.as_ref() { Some(c) => c, None => return 0.0 };
        let effect = match cmd.current_effect_id.as_ref() { Some(e) => e, None => return 0.0 };
        cmd.records.iter().find(|r| &r.effect_id == effect).map(|r| r.current_cost).unwrap_or(0.0)
    }

    /// commandTargets for the current skill. MAP_TILE is completed in the C3 pass.
    pub fn command_targets(&self) -> Vec<CommandTarget> {
        let Some(skill) = self.command_skill_row() else { return vec![]; };
        if !self.command_usable() { return vec![]; }
        match skill.get("targetType").and_then(|x| x.as_str()).unwrap_or("NO_TARGET") {
            "NO_TARGET" => vec![CommandTarget::None],
            "COMMON_CHESS" => {
                let mut out = vec![];
                for (_, p) in &self.board.v { if p.kind == Kind::Chess && crate::band_c3::valid_chess_target(self, &skill, p.uid) { out.push(CommandTarget::Chess(p.uid)); } }
                for p in self.hand.iter().flatten() { if p.kind == Kind::Chess && crate::band_c3::valid_chess_target(self, &skill, p.uid) { out.push(CommandTarget::Chess(p.uid)); } }
                out
            }
            "SHOP_SLOT" => {
                let want_item = skill.get("targetFilterType").and_then(|x| x.as_str()) == Some("EQUIP");
                self.shop.slots.iter().enumerate().filter_map(|(i, s)| {
                    let s = s.as_ref()?;
                    if s.sold { return None; }
                    if want_item && s.kind != Kind::Item { return None; }
                    if !want_item && s.kind != Kind::Chess { return None; }
                    if !crate::band_c3::valid_shop_target(self, &skill, i) { return None; }
                    Some(CommandTarget::Shop(i))
                }).collect()
            }
            "MAP_TILE" => {
                let mut out = vec![];
                for row in 9..=12 { for col in 2..=10 {
                    if crate::band_c3::valid_tile_target(self, &skill, row, col) { out.push(CommandTarget::Tile(row, col)); }
                } }
                out
            }
            _ => vec![],
        }
    }

    /// useCommand: validate, pay, update the command record, then apply the effect.
    pub fn use_command(&mut self, target: CommandTarget) -> bool {
        self.sync_command();
        if !self.command_targets().contains(&target) { return false; }
        let Some(skill) = self.command_skill_row() else { return false; };
        let Some(st_idx) = self.command.as_ref().and_then(|c| c.records.iter().position(|r| Some(&r.effect_id) == c.current_effect_id.as_ref())) else { return false; };
        let cost = self.command.as_ref().unwrap().records[st_idx].current_cost;
        if !self.spend(cost) { return false; }
        {
            let cmd = self.command.as_mut().unwrap();
            let st = &mut cmd.records[st_idx];
            st.used += 1; st.total_used += 1;
            if skill.get("availType").and_then(|x| x.as_str()) == Some("COOLDOWN") {
                st.ready_round = self.round + skill.get("availCount").and_then(|x| x.as_i64()).unwrap_or(1);
            }
            for b in skill.get("buffs").and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) {
                let key = b.get("key").and_then(|x| x.as_str()).unwrap_or("");
                if matches!(key, "skill_cost_round_grow_reset_on_use" | "skill_cost_reduce_on_buy_bond") {
                    st.current_cost = skill.get("cost").and_then(|x| x.as_f64()).unwrap_or(0.0);
                }
                if key == "skill_cost_grow_per_use" {
                    st.current_cost += params_of(b).get("count").and_then(|x| x.as_f64()).unwrap_or(0.0);
                }
            }
        }
        let ok = self.apply_command_effect(&skill, &target);
        self.recompute();
        ok
    }

    fn apply_command_effect(&mut self, skill: &Value, target: &CommandTarget) -> bool {
        let _ = crate::band_c4::command_effect(self, skill, target);
        if let Some(ok) = crate::band_c1::command_effect(self, skill, target) { return ok; }
        if let Some(ok) = crate::band_c3::command_effect(self, skill, target) { return ok; }
        for b in skill.get("buffs").and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) {
            let key = b.get("key").and_then(|x| x.as_str()).unwrap_or("");
            if let Some(ok) = crate::band_c2::command_effect(self, key, b, *target) { return ok; }
            if key == "skill_mark_char_inst_tag" {
                let CommandTarget::Chess(uid) = target else { return false; };
                if self.piece(*uid).is_none() { return false; }
                let p = params_of(b);
                let tag = p.get("tag").and_then(|x| x.as_str()).unwrap_or("").to_string();
                if tag.is_empty() { return false; }
                let id = self.uid_seq; self.uid_seq += 1;
                self.command_marks.push(json!({"id": id, "round": self.round, "uid": uid, "tag": tag}));
                return true;
            }
        }
        false
    }

    pub(crate) fn activate_command_effect(&mut self, skill: &Value) {
        let Some(effect) = skill.get("effectId").and_then(|x| x.as_str()).map(|x| x.to_string()) else { return; };
        let Some(cmd) = self.command.as_mut() else { return; };
        cmd.current_effect_id = Some(effect.clone());
        let idx = if let Some(i) = cmd.records.iter().position(|r| r.effect_id == effect) {
            i
        } else {
            cmd.records.push(CommandRecord {
                effect_id: effect.clone(),
                current_cost: skill.get("cost").and_then(|x| x.as_f64()).unwrap_or(0.0),
                used: 0, round: self.round, ready_round: 0, total_used: 0,
            });
            cmd.records.len() - 1
        };
        let st = &mut cmd.records[idx];
        if st.round != self.round { st.round = self.round; st.used = 0; }
    }

    /// Full syncCommand: follow next/unlock chains instead of only taking skills[0].
    pub fn sync_command_full(&mut self) {
        let Some(band_id) = self.band_id.clone() else { self.command = None; return; };
        let Some(band) = self.d.rec("bands", &band_id).cloned() else { self.command = None; return; };
        let skills = band.get("skills").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        if skills.is_empty() { self.command = None; return; }
        if self.command.as_ref().map(|c| c.band_id != band_id).unwrap_or(true) {
            self.command = Some(Command { band_id: band_id.clone(), current_effect_id: None, records: vec![], swapped: false });
            self.activate_command_effect(&skills[0]);
        }
        for _ in 0..74 {
            let Some(cur) = self.command_skill_row() else { break; };
            let Some(next_id) = cur.get("next").and_then(|x| x.as_str()).map(|x| x.to_string()) else { break; };
            if !self.command_unlocked(&cur) { break; }
            let Some(next) = self.skill_row_by_effect(&next_id) else { break; };
            let old = self.command.as_ref().and_then(|cmd| {
                let effect = cmd.current_effect_id.as_ref()?;
                cmd.records.iter().find(|r| &r.effect_id == effect).map(|r| (r.round, r.used))
            });
            self.activate_command_effect(&next);
            if let (Some(cmd), Some((round, used))) = (self.command.as_mut(), old) {
                if round == self.round {
                    if let Some(st) = cmd.records.iter_mut().find(|r| Some(&r.effect_id) == cmd.current_effect_id.as_ref()) { st.used = used; }
                }
            }
        }
    }
}
