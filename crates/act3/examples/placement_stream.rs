//! Line-oriented teacher and latency runner for captured Act3Pool requests.
#[cfg(feature = "native-placement")]
fn main() -> Result<(), String> {
    use serde_json::{json, Value};
    use std::io::{self, BufRead};
    use std::time::Instant;
    use stronghold_rs::gen::GenRs;
    let mut args = std::env::args().skip(1);
    let model = GenRs::load_current(&args.next().ok_or("expected model path")?)?;
    let action = args.next().unwrap_or_else(|| "bench".into());
    if action == "timing" {
        // One OS thread, resident models and the identical public board in a
        // rotating order. Never starts a game or reads combat data.
        let mut models = vec![model];
        for path in args {
            models.push(GenRs::load_current(&path)?);
        }
        let n = models.len();
        for (i, line) in io::stdin().lock().lines().enumerate() {
            let state: Value = serde_json::from_str(&line.map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            let query = json!({"mode":"b","state":state});
            let mut times = vec![Value::Null; n];
            for j in 0..n {
                let k = (i + j) % n;
                let thread = thread_ms();
                let clock = Instant::now();
                let reply = models[k].respond(&query)?;
                let wall = clock.elapsed().as_secs_f64() * 1000.;
                let cpu = thread_ms() - thread;
                if !reply["fallback"].is_null() {
                    return Err(format!("fallback in model {k}"));
                }
                times[k] = json!({"cpu":cpu,"wall":wall,"src":reply["src"],"plan":reply["plan"]});
            }
            println!("{}", Value::Array(times));
        }
        return Ok(());
    }
    let learner = if action == "transfer" {
        args.next()
            .map(|name| GenRs::load_current(&name))
            .transpose()?
    } else {
        None
    };
    // Only the offline encoder may recover missing schedule data. Live play reads
    // the public wave on the preparation screen and has no dependency on a seed.
    let data = if action == "encode-archive" || action == "audit" || action == "rank" {
        Some(stronghold_rs::data::Data::load(
            &args.next().ok_or("data directory")?,
            "mode_single_20",
        ))
    } else {
        None
    };
    let mut restored = [0usize; 2];
    let mut elapsed = Vec::new();
    let mut fallback = 0;
    let mut sources = std::collections::BTreeMap::new();
    for line in io::stdin().lock().lines() {
        let mut r: Value =
            serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if r.get("state").is_none() {
            r = json!({"state":r});
        }
        if model.has_summon() && r.get("summons").is_some() {
            r["state"]["summons"] = r["summons"].take();
        }
        if action == "transfer" {
            use std::io::Write;
            let bytes = model.transfer_steps(&r["state"], learner.as_ref())?;
            io::stdout()
                .lock()
                .write_all(&bytes)
                .map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(d) = &data {
            let s = &mut r["state"];
            if !s["wave"]["groups"].is_array() {
                if let Some(groups) = restore_groups(d, s) {
                    s["wave"]["groups"] = groups;
                    restored[0] += 1;
                } else {
                    restored[1] += 1;
                }
            }
        }
        if action == "encode" || action == "encode-archive" {
            use std::io::Write;
            let frame = model
                .encode_formations(&r["state"])
                .unwrap_or_else(|| vec![0; 16]);
            io::stdout()
                .lock()
                .write_all(&frame)
                .map_err(|e| e.to_string())?;
            continue;
        }
        if action == "rank" {
            let candidates = r["state"]["cands"].take();
            println!(
                "{}",
                json!(candidates
                    .as_array()
                    .and_then(|c| model.formation_rank(&r["state"], c)))
            );
            continue;
        }
        if action == "egir" {
            let state = &r["state"];
            println!(
                "{}",
                state["cands"]
                    .as_array()
                    .and_then(|c| model.formation_egir(state, c))
                    .unwrap_or(Value::Null)
            );
            continue;
        }
        if action == "audit" {
            println!(
                "{}",
                model
                    .formation_audit(&r["state"], &r["state"]["cands"][0]["plan"])
                    .unwrap_or(Value::Null)
            );
            continue;
        }
        if action == "options" {
            println!(
                "{}",
                model
                    .formation_options(&r["state"], &r["target"])
                    .unwrap_or(Value::Null)
            );
            continue;
        }
        if action == "features" {
            let best = r["state"]["cands"].as_array().and_then(|a| {
                a.iter()
                    .filter(|c| c["v"].is_number())
                    .max_by(|a, b| a["v"].as_f64().partial_cmp(&b["v"].as_f64()).unwrap())
            });
            let target = best.map(|c| &c["plan"]).unwrap_or(&r["target"]);
            if let Some(x) = model.student_example(&r["state"], target) {
                println!("{}", x);
            }
            continue;
        }
        let t = Instant::now();
        let reply = model.respond(&r)?;
        elapsed.push(t.elapsed().as_secs_f64() * 1000.);
        *sources
            .entry(reply["src"].as_str().unwrap_or("?").to_string())
            .or_insert(0usize) += 1;
        if !reply["fallback"].is_null() {
            fallback += 1;
        }
        if action == "predict" {
            println!(
                "{}",
                json!({"id":r["id"],"plan": reply["plan"], "source":reply["src"],
              "fallback":reply["fallback"],"ms":elapsed.last().unwrap()})
            );
        }
        if action == "label" && reply["fallback"].is_null() {
            r["target"] = reply["plan"].clone();
            println!("{}", r);
        }
    }
    if data.is_some() {
        eprintln!(
            "wave schedule recovered {} unmatched {}",
            restored[0], restored[1]
        );
    }
    if !elapsed.is_empty() {
        elapsed.sort_by(f64::total_cmp);
        let n = elapsed.len();
        eprintln!(
            "{}",
            json!({"n":n,"fallback":fallback,"sources":sources,
            "mean_ms":elapsed.iter().sum::<f64>()/n as f64,"p95_ms":elapsed[n*95/100]})
        );
    }
    Ok(())
}
#[cfg(not(feature = "native-placement"))]
fn main() {
    panic!("requires native-placement");
}

#[cfg(feature = "native-placement")]
fn restore_groups(
    d: &stronghold_rs::data::Data,
    s: &serde_json::Value,
) -> Option<serde_json::Value> {
    use stronghold_rs::{
        rng::{derive_seed, Rng},
        placement::snapshot::formation_groups,
        waves::{self, field},
    };
    let seed = s["match"]["seed"].as_u64()? as u32;
    let mut rng = Rng::new(derive_seed(seed.max(1), "setup"));
    let setup = waves::setup_match_waves(d, &mut rng);
    let round = s["round"].as_i64()?;
    let wave = if s["boss"] == true {
        field::boss_wave(d, &setup, round, s["bossId"].as_str()?)
    } else {
        field::normal_wave(d, &setup, round)
    };
    if wave.template_id.as_deref() != s["wave"]["id"].as_str() {
        return None;
    }
    let mut counts = std::collections::HashMap::new();
    for sp in &wave.spawns {
        *counts.entry(sp["enemyKey"].as_str()?).or_insert(0u64) += sp["count"].as_f64()? as u64;
    }
    let en = s["wave"]["enemies"].as_object()?;
    (counts.len() == en.len()
        && counts
            .iter()
            .all(|(key, &n)| en.get(*key).and_then(serde_json::Value::as_f64) == Some(n as f64)))
    .then(|| formation_groups(&wave))
}

#[cfg(all(
    feature = "native-placement",
    target_os = "linux",
    target_arch = "x86_64"
))]
fn thread_ms() -> f64 {
    unsafe extern "C" {
        fn clock_gettime(id: i32, ts: *mut [i64; 2]) -> i32;
    }
    let mut ts = [0i64; 2];
    // Linux x86_64 timespec is two signed longs. 3 is CLOCK_THREAD_CPUTIME_ID.
    // SAFETY: the pointer is to a writable, aligned pair of 64-bit integers.
    assert_eq!(unsafe { clock_gettime(3, &mut ts) }, 0);
    ts[0] as f64 * 1000. + ts[1] as f64 / 1e6
}
#[cfg(all(
    feature = "native-placement",
    not(all(target_os = "linux", target_arch = "x86_64"))
))]
fn thread_ms() -> f64 {
    0.
}
