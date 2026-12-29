//! Persistent effects from builtinMeta.js and the content/choices.js tactic gates.
use super::context::bint;
use crate::ev::{Ev, Hook};
use crate::game::Game;
use serde_json::{json, Value};

impl Game<'_> {
    /// Effects can expire or change during a hook. Dispatch from the initial snapshot.
    pub(super) fn run_persistent_effects(&mut self, hook: Hook, ev: &Ev, skip_key: Option<&str>) {
        let refs: Vec<Value> = self.effects.iter().cloned().map(Value::Object).collect();
        for r in refs {
            let key = r.get("key").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if Some(key.as_str()) == skip_key { continue; }
            let id = r.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            match key.as_str() {
                "effect:builtin_round_coin" => if hook == Hook::RoundStart {
                    let n = bint(r.get("params").and_then(|p| p.get("count")), 0.0);
                    if n > 0.0 { self.add_funds(n); }
                },
                // 信标's gift: another seat's gain, so crate::coop delivers it right after this dispatch (Coop::deliver_gifts). Solo never
                // has one (no teammate)
                "effect:builtin_gift" => {}
                "effect:builtin_next_buy_golden_item" => if hook == Hook::Buy {
                    if ev.kind == Some("item") { if let Some(p) = ev.piece.clone() { if !self.d.it(p.id).is_golden && self.upgrade_item(p.uid) { self.effect_counter_down(&id, &r); } } }
                },
                "effect:builtin_next_buy_elite" => if hook == Hook::Buy {
                    if ev.kind == Some("chess") { if let Some(p) = ev.piece.clone() { if !self.d.ch(p.id).is_golden && self.promote(p.uid) { self.effect_counter_down(&id, &r); } } }
                },
                k if k.starts_with("choice:") => if hook == Hook::PrepEnd { self.tactic_prep_end(&r); },
                _ => {}
            }
        }
    }

    fn effect_counter_down(&mut self, id: &str, snap: &Value) {
        let cur = self.effects.iter().find(|e| e.get("id").and_then(|x| x.as_str()) == Some(id)).and_then(|e| e.get("counter").cloned()).unwrap_or_else(|| snap.get("counter").cloned().unwrap_or(Value::Null));
        let c = match cur.as_f64() { Some(x) if x != 0.0 && !x.is_nan() => x, _ => 1.0 };
        let next = (c - 1.0).max(0.0);
        if let Some(e) = self.effects.iter_mut().find(|e| e.get("id").and_then(|x| x.as_str()) == Some(id)) { e.insert("counter".into(), json!(next)); }
        if next <= 0.0 { self.remove_effect(id); }
    }

    fn tactic_prep_end(&mut self, r: &Value) {
        let eff_id = r.get("data").and_then(|d| d.get("effectId")).and_then(|x| x.as_str()).map(|s| s.to_string()).unwrap_or_else(|| r.get("key").and_then(|x| x.as_str()).unwrap_or("").trim_start_matches("choice:").to_string());
        let gate = crate::choices::gate_of(self.d, &eff_id);
        if gate.0 != "benchAtLeast" && gate.0 != "benchAtMost" { return; }
        let n = self.hand.iter().flatten().count() + self.temp.iter().flatten().count();
        let ok = if gate.0 == "benchAtLeast" { n as i64 >= gate.1 } else { n as i64 <= gate.1 };
        let mut params = r.get("params").and_then(|x| x.as_object()).cloned().unwrap_or_default();
        params.insert("prepOk".into(), json!(ok));
        params.insert("bench".into(), json!(n));
        let mut upd = serde_json::Map::new();
        upd.insert("id".into(), r["id"].clone());
        upd.insert("params".into(), Value::Object(params));
        self.add_effect(upd);
    }
}
