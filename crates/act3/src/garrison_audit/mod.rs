//! Check a version's raw records before loading the rest of the simulation.
//! Use the dispatcher's own keys and hook resolution, including timing overrides.
use super::{
    bnum, garrison_hooks_override, garrison_named_hook, has_garrison_handler, GARRISON_KEYS,
};
use crate::ev::Hook;
use serde_json::{json, Value};

mod rules;
use rules::RULES;

struct Rule {
    key: &'static str,
    bb: &'static [&'static str],
    strings: &'static [&'static str],
    enums: &'static [(&'static str, &'static [&'static str])],
}

fn text_dependency(key: &str) -> Option<&'static str> {
    match key {
        "SERVER_ADD_BOND" => Some("require_active_of + sibling description equality"),
        "SERVER_ADD_BOND_CHESS_ALL"
        | "SERVER_ADD_BOND_METHOD"
        | "SERVER_ADD_BOND_ROUND_COIN_COST"
        | "SERVER_ADD_REFRESH_CNT_MULTIPLIER_BOND_LAYER"
        | "SERVER_GAIN_BOND_LAYER_BY_REFRESH_CNT"
        | "SERVER_ADD_BOND_UPGRADE_LAYER"
        | "SERVER_ADD_BOND_BOARD_SELL_PRICE"
        | "SERVER_ADD_BOND_BOARD_EQUIP_CHAR" => Some("require_active_of"),
        "SERVER_MOST_BOND" => Some("self exclusion"),
        "SERVER_SELF_SELL_PRICE_DELTA" => Some("text_cap"),
        _ => None,
    }
}

#[derive(Default)]
struct Audit {
    economy: usize,
    errors: Vec<String>,
    notes: Vec<String>,
}

impl Audit {
    fn check(&mut self, id: &str, row: &Value) {
        let key = row["effectKey"].as_str().unwrap_or("");
        let event = row["eventType"].as_str().unwrap_or("");
        if event == "IN_BATTLE" && !has_garrison_handler(key) {
            return;
        }
        self.economy += 1;
        let label = format!("{id} {key}");
        match Hook::of_garrison_event(event) {
            None => self
                .errors
                .push(format!("{label}: unknown eventType {}", row["eventType"])),
            Some(raw) => {
                let actual = garrison_hooks_override(key).unwrap_or(raw);
                if let Some(expected) = garrison_named_hook(key) {
                    if expected != actual {
                        self.errors.push(format!(
                            "{label}: {event} dispatches to {actual:?}, expected {expected:?}"
                        ));
                    }
                }
            }
        }
        let Some(rule) = RULES.iter().find(|r| r.key == key) else {
            self.errors
                .push(format!("{id}: unknown effectKey {}", row["effectKey"]));
            return;
        };
        if let Some(reason) = text_dependency(key) {
            self.notes.push(format!("{label}: desc ({reason})"));
        }
        for field in ["bb", "bbStr"] {
            let Some(params) = row[field].as_object() else {
                self.errors
                    .push(format!("{label}: expected object for {field}"));
                continue;
            };
            for (name, value) in params {
                let name = name.as_str();
                let valid = if field == "bb" {
                    // Both reference and Core only use multi for these two records.
                    if key == "SERVER_ADD_BOND_POSITION_COUNT_SELL_PRICE"
                        && name == "count"
                        && matches!(id, "garrison_28_a" | "garrison_28_b")
                        && value == 1
                    {
                        self.notes.push(format!("{label}: unused bb.count=1"));
                        continue;
                    }
                    rule.bb.contains(&name) && bnum(Some(value), f64::NAN).is_finite()
                } else if let Some(s) = value.as_str() {
                    (name == "conditionkey" && s == "character_target_inboard")
                        || rule.strings.contains(&name)
                        || rule
                            .enums
                            .iter()
                            .any(|(k, choices)| *k == name && choices.contains(&s))
                } else {
                    false
                };
                if !valid {
                    self.errors
                        .push(format!("{label}: unsupported {field}.{name}={value}"));
                }
            }
        }
    }
}

#[test]
fn economy_garrisons() {
    let mut keys: Vec<_> = RULES.iter().map(|r| r.key).collect();
    let mut handlers = GARRISON_KEYS.to_vec();
    keys.sort_unstable();
    handlers.sort_unstable();
    assert_eq!(keys, handlers, "audit and runtime handler sets differ");

    let path = std::path::Path::new(&crate::data::version_dir()).join("garrisons.json");
    let table: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let mut audit = Audit::default();
    for (id, row) in table.as_object().expect("garrisons must be an object") {
        audit.check(id, row);
    }
    assert!(audit.economy > 0, "no economy garrisons found");
    for note in &audit.notes {
        println!("{note}");
    }
    println!(
        "{} economy garrisons, {} notes, {} errors",
        audit.economy,
        audit.notes.len(),
        audit.errors.len()
    );
    assert!(audit.errors.is_empty(), "{}", audit.errors.join("\n"));
}

#[test]
fn rejects_schema_drift() {
    let mut row = json!({"eventType":"SERVER_GAIN", "effectKey":"SERVER_ADD_BOND_METHOD",
        "bb":{"multi":2}, "bbStr":{"add_method":"shoplv","bond":"new_bond"}});
    for (field, value, message) in [
        ("effectKey", json!("NEW"), "unknown effectKey"),
        ("eventType", json!("NEW"), "unknown eventType"),
        ("effectKey", json!("SERVER_CHESS_PRICE"), "expected Price"),
        ("bb", json!({"extra": 1}), "bb.extra"),
        ("bbStr", json!({"extra":"value"}), "bbStr.extra"),
        ("bbStr", json!({"add_method":"new"}), "bbStr.add_method"),
    ] {
        let mut changed = row.clone();
        changed[field] = value;
        let mut audit = Audit::default();
        audit.check("sample", &changed);
        assert!(
            audit.errors.iter().any(|e| e.contains(message)),
            "{:?}",
            audit.errors
        );
    }
    let mut audit = Audit::default();
    audit.check("sample", &row);
    row["eventType"] = json!("SERVER_PREP_FIN");
    audit.check("reused", &row);
    assert!(audit.errors.is_empty(), "{:?}", audit.errors);
}
