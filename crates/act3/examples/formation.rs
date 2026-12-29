//! Standalone lower policy. One public preparation snapshot in, one deployment out.
//! No environment, economy policy, RNG seed, battle engine or training hooks.
#[cfg(feature = "native-placement")]
use serde_json::{json, Value};
#[cfg(feature = "native-placement")]
use stronghold_rs::gen::GenRs;

#[cfg(feature = "native-placement")]
fn main() -> Result<(), String> {
    use std::io::{self, BufRead, Write};
    let path = match std::env::args_os().nth(1) {
        Some(path) => std::path::PathBuf::from(path),
        None => std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("formation.genrs"),
    };
    let model = GenRs::load(path.to_str().ok_or("invalid model path")?)?;
    if !model.is_formation() {
        return Err("expected a direct formation bundle".into());
    }
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let raw = line.map_err(|e| e.to_string())?;
        let mut result = match serde_json::from_str::<Value>(&raw) {
            Ok(mut req) => {
                let id = req.get("id").cloned();
                let mut row = model
                    .place_snapshot(&mut req)
                    .unwrap_or_else(|error| json!({"error":error}));
                if let Some(id) = id {
                    row["id"] = id;
                }
                row
            }
            Err(error) => json!({"error":error.to_string()}),
        };
        result["version"] = json!(model.version);
        if writeln!(out, "{result}").and_then(|_| out.flush()).is_err() {
            break;
        }
    }
    Ok(())
}

#[cfg(not(feature = "native-placement"))]
fn main() {
    panic!("formation requires native-placement");
}
