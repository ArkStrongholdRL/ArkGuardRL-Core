//! Check a version's raw records before loading the rest of the simulation.
//! Use the dispatcher's own keys and hook resolution, including timing overrides.
use super::{bnum, rules::RULES};
use crate::ev::Hook;
use serde_json::{json, Value};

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
        let rule = RULES.iter().find(|r| r.key == key);
        if event == "IN_BATTLE" && rule.is_none() { return; }
        self.economy += 1;
        let label = format!("{id} {key}");
        let hook = Hook::of_garrison_event(event);
        if hook.is_none() {
            self.errors.push(format!("{label}: unknown eventType {}", row["eventType"]));
        }
        let Some(rule) = rule else {
            self.errors.push(format!("{id}: unknown effectKey {}", row["effectKey"]));
            return;
        };
        if let Err(expected) = rule.hook(hook) {
            self.errors.push(format!("{label}: {event}, expected {expected:?}"));
        }
        if let Some(reason) = rule.desc {
            self.notes.push(format!("{label}: desc ({reason})"));
        }
        if let Some(name) = rule.required_string {
            if row["bbStr"].get(name).is_none() {
                self.errors.push(format!("{label}: missing bbStr.{name}"));
            }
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
                    let ignored = rule.ignored == Some(name);
                    if ignored {
                        self.notes.push(format!("{label}: unused bb.{name}={value}"));
                    }
                    (ignored || rule.bb.contains(&name)) && bnum(Some(value), f64::NAN).is_finite()
                } else if let Some(s) = value.as_str() {
                    (name == "conditionkey" && s == "character_target_inboard")
                        || rule.strings.contains(&name)
                        || rule.enums.iter().any(|(k, check)| *k == name && check(s))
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
    keys.sort_unstable();
    assert!(keys.windows(2).all(|w| w[0] != w[1]), "duplicate handler key");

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
        ("bbStr", json!({"bond":"new_bond"}), "missing bbStr.add_method"),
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

#[test]
fn validates_retrigger_events_and_ignored_fields_by_rule() {
    let mut row = json!({"eventType":"SERVER_GAIN", "effectKey":"SERVER_TRIGGER_ANOTHER",
        "bb":{}, "bbStr":{"event":"SERVER_PREP_FIN"}});
    let mut audit = Audit::default();
    audit.check("new", &row);
    row["bbStr"]["event"] = json!("SERVER_PRICE");
    audit.check("price", &row);
    assert_eq!(audit.errors.len(), 1);
    assert!(audit.errors[0].contains("price SERVER_TRIGGER_ANOTHER: unsupported bbStr.event"));
    let mut audit = Audit::default();
    audit.check("new", &json!({"eventType":"SERVER_GAIN",
        "effectKey":"SERVER_ADD_BOND_POSITION_COUNT_SELL_PRICE",
        "bb":{"count":3, "multi":1}, "bbStr":{"dir":"front"}}));
    assert!(audit.errors.is_empty());
    assert!(audit.notes[0].contains("unused bb.count=3"));
}
