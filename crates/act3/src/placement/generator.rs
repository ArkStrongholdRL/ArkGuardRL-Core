//! Placement proposals from native bundles and the legacy generator server.
#[cfg(feature = "native-placement")]
use super::model::PlacementModel;
use super::plan::{gen_check, plan_of_json, sig_of};
use crate::game::{Game, Plan};
use crate::jsv::{self, jn};
use serde_json::{json, Value};

/// W.gen: the generator servers, every round (ECON_REAL_PICK=all) or boss only, ECON_GEN_MODE / ECON_GEN_K (unset: the
/// servers' defaults). ECON_GEN_RS=<bundle> (crate::gen): the generator runs in process for mode b and the search's
/// candidates, ECON_GEN optional (its servers then only serve what the port does not: mode a's v5r pick)
#[derive(Clone, Debug)]
pub struct GenCfg { pub ports: Vec<u16>, pub all: bool, pub mode: Option<String>, pub k: Option<f64> }
impl GenCfg {
    pub fn from_env() -> Option<GenCfg> {
        #[cfg(feature = "native-placement")]
        let rs = crate::gen::rs().is_some();
        #[cfg(not(feature = "native-placement"))]
        let rs = false;
        let ports = match std::env::var("ECON_GEN").ok().filter(|s| !s.is_empty()) {
            Some(p) => p.split(',').map(|x| x.trim().parse::<u16>().unwrap_or_else(|_| panic!("ECON_GEN: bad port {}", x))).collect(),
            None if rs => vec![],
            None => return None,
        };
        Some(GenCfg { ports, all: std::env::var("ECON_REAL_PICK").map(|v| v == "all").unwrap_or(false),
            mode: std::env::var("ECON_GEN_MODE").ok().filter(|s| !s.is_empty()),
            k: std::env::var("ECON_GEN_K").ok().filter(|s| !s.is_empty()).map(|s| jsv::str_to_number(&s)) })
    }
}

/// the in-process generator that answers this prep's request: ECON_GEN_RS_NORMAL at a normal round's prep (as gen_label tells
/// one) when set, else ECON_GEN_RS
#[cfg(feature = "native-placement")]
fn gen_model(g: &Game) -> Option<&'static crate::gen::GenRs> {
    legacy_model(crate::placement::round_kind(g)?)
}
#[cfg(feature = "native-placement")]
fn legacy_model(boss: bool) -> Option<&'static crate::gen::GenRs> {
    if boss { crate::gen::rs() } else { crate::gen::rs_normal().or_else(crate::gen::rs) }
}
/// Applies to the CLI generator. Explicit pool jobs inspect their own weights.
pub fn direct_formation(_boss: bool) -> bool {
    #[cfg(feature = "native-placement")]
    { legacy_model(_boss).is_some_and(|m| m.direct()) }
    #[cfg(not(feature = "native-placement"))]
    { false }
}

/// Ask the native bundle first, falling back to the server selected by match seed.
fn gen_post(g: &Game, gc: &GenCfg, body: &Value) -> Result<(u16, String, Option<Value>), String> {
    #[cfg(feature = "native-placement")]
    return post_generator(gen_model(g), g.seed, gc, body, None);
    #[cfg(not(feature = "native-placement"))]
    post_remote(g.seed, gc, body)
}

#[cfg(feature = "native-placement")]
fn post_generator(m: Option<&crate::gen::GenRs>, seed: u32, gc: &GenCfg, body: &Value, prep: Option<&crate::placement::Prep>) -> Result<(u16, String, Option<Value>), String> {
    if let Some(m) = m {
        match m.respond_with_prep(body, prep) {
            Ok(v) => return Ok((200, String::new(), Some(v))),
            Err(e) if gc.ports.is_empty() => return Err(format!("gen: {} (ECON_GEN_RS without ECON_GEN servers)", e)),
            Err(_) => {}
        }
    }
    post_remote(seed, gc, body)
}

fn post_remote(seed: u32, gc: &GenCfg, body: &Value) -> Result<(u16, String, Option<Value>), String> {
    if gc.ports.is_empty() { return Err("no generator server configured".into()); }
    let port = gc.ports[(seed as usize) % gc.ports.len()];
    let (status, out) = post_sync(port, &body.to_string(), "gen")?;
    let r = serde_json::from_str(&out).ok();
    Ok((status, out, r))
}

/// The compatibility path for command-line environments. Explicit providers need no process globals.
pub fn gen_pick(g: &mut Game, gc: &GenCfg) -> Result<Option<Value>, String> {
    let Some(boss) = crate::placement::round_kind(g) else { return Ok(None) };
    crate::placement::decide(g, &mut Generator::legacy(gc, boss))
}

pub struct Generator<'a> {
    cfg: &'a GenCfg,
    /// Also return the layouts a direct bundle ranked below its choice.
    pub alternatives: bool,
    #[cfg(feature = "native-placement")]
    backend: NativeGenerator<'a>,
}

#[cfg(feature = "native-placement")]
struct NativeGenerator<'a> {
    model: Option<&'a crate::gen::GenRs>,
    scoring_model: Option<&'a crate::gen::GenRs>,
    scorer: Option<&'a crate::gen::ScorerRs>,
    samples: f64,
    gate: f64,
}

impl<'a> Generator<'a> {
    #[cfg(not(feature = "native-placement"))]
    pub fn legacy(cfg: &'a GenCfg, _boss: bool) -> Self { Self { cfg, alternatives: false } }

    #[cfg(feature = "native-placement")]
    pub fn legacy(cfg: &'a GenCfg, boss: bool) -> Self {
        let model = legacy_model(boss);
        let scorer = if model.is_some_and(|m|m.direct()) || (boss && !scorer_leader()) { None } else { crate::gen::scorer() };
        let scoring_model = scorer.and_then(|_| crate::gen::rs_normal().or_else(crate::gen::rs));
        Self { cfg, alternatives: false, backend: NativeGenerator { model, scoring_model, scorer, samples: scorer_k(), gate: scorer_gate() } }
    }

    #[cfg(feature = "native-placement")]
    pub fn native(cfg: &'a GenCfg, model: &'a crate::gen::GenRs, scorer: Option<&'a crate::gen::ScorerRs>) -> Self {
        let scorer = if model.direct() { None } else { scorer };
        Self { cfg, alternatives: false, backend: NativeGenerator { model: Some(model), scoring_model: Some(model), scorer, samples: 16.0, gate: 0.0 } }
    }
}

impl crate::placement::PlacementProvider for Generator<'_> {
    fn propose(&mut self, request: crate::placement::Request<'_>) -> Result<crate::placement::Proposal, String> {
        let gc = self.cfg;
        #[cfg(feature = "native-placement")]
        let boss = request.boss;
        let mut body = json!({ "state": request.state, "seed": request.seed });
        if let Some(m) = &gc.mode { body["mode"] = json!(m); }
        if let Some(k) = gc.k { body["K"] = jn(k); }
        if self.alternatives { body["alternatives"] = json!(true); }
        // ECON_GEN_SCORER=<bundle> (2026-12-13, placement plan; stronghold-rl serve_gen.py mode a with --a-leader greedy): at a
        // normal prep the scorer picks among the built-in layout, the generator's greedy and ECON_GEN_SCORER_K (16) of its samples —
        // the best by its objective, the built-in one unless that beats it by more than ECON_GEN_SCORER_GATE (0); leader preps keep
        // the greedy layout
        // ECON_GEN_SCORER_LEADER=1 (2026-12-14): the scorer picks at leader preps too (its leader head, objective_b; the argmax, no gate)
        #[cfg(feature = "native-placement")]
        let (status, out, r) = {
            let scorer = self.backend.scorer;
            if self.backend.model.is_some_and(|m| m.direct()) {
                body["mode"] = json!("b");
            }
            if scorer.is_some() { body["mode"] = json!("a"); body["K"] = jn(self.backend.samples); body["plans"] = json!(true); }
            // the summon phase (2026-12-18): a generator that has it gets the seat's summons with the state and answers with a layout that
            // fields them (not with the scorer's candidate pick: the scorer has no summon input)
            if scorer.is_none() && self.backend.model.map(|m| m.has_summon()).unwrap_or(false) { body["state"]["summons"] = request.summons; }
            #[cfg(feature="legacy-tools")]
            if self.backend.model.is_some_and(|m| m.direct()) {
                static SAMPLE: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
                if let Some(salt)=SAMPLE.get_or_init(||std::env::var("ECON_FORMATION_SAMPLE").ok()?.parse().ok()){
                    body["formation_sample"]=json!(request.seed ^ *salt);
                }
            }
            post_generator(self.backend.model, request.game_seed, gc, &body, Some(request.prep))?
        };
        #[cfg(not(feature = "native-placement"))]
        let (status, out, r) = post_remote(request.game_seed, gc, &body)?;
        let plan = match r.as_ref().filter(|_| status == 200).and_then(|r| r.get("plan")).and_then(|p| p.as_array()) {
            Some(p) => p.clone(),
            None => return Err(format!("gen: {}", out.chars().take(200).collect::<String>())),
        };
        let r = r.unwrap();
        #[cfg(not(feature = "native-placement"))]
        let picked: Option<(f64, String)> = None;
        #[cfg(feature = "native-placement")]
        let (plan, picked) = if let (Some(sc), Some(cands)) = (self.backend.scorer, r.get("plans").and_then(|p| p.as_array())) {
            let gm = self.backend.scoring_model.ok_or_else(|| "ECON_GEN_SCORER needs ECON_GEN_RS".to_string())?;
            let plans: Vec<Vec<Value>> = cands.iter().map(|p| p.as_array().cloned().unwrap_or_default()).collect();
            if plans.is_empty() { return Err("empty generator candidates".into()); }
            let h = sc.heads(gm, &body["state"], &plans)?;
            let v: Vec<f32> = if boss { h.iter().map(|x| sc.objective_b(&x.1)).collect() }
                else { h.iter().zip(&plans).map(|(x, p)| sc.objective(&x.0, plan_of_json(&Value::Array(p.clone())).map(|pl| (request.positional)(&pl)).unwrap_or(0.0))).collect() };
            let mut k = 0;
            for i in 1..v.len() { if v[i] > v[k] { k = i; } }
            if !boss && (v[k] - v[0]) as f64 <= self.backend.gate { k = 0; }
            (plans[k].clone(), Some(((v[k] - v[0]) as f64, format!("scorer:{}/{}", k, plans.len()))))
        } else { (plan, None) };
        let truthy = |v: Option<&Value>| v.filter(|x| jsv::truthy(Some(x))).cloned();
        let gain = match (&picked, r.get("gain")) { (Some((gv, _)), _) => jn(crate::jsmath::fixed_num(*gv, 3)), (None, None | Some(Value::Null)) => Value::Null, (None, Some(x)) => jn(crate::jsmath::fixed_num(jsv::to_number(Some(x)), 3)) };
        let mode = truthy(r.get("mode")).or_else(|| gc.mode.as_ref().map(|m| json!(m))).unwrap_or(Value::Null);
        let src = match &picked { Some((_, s)) => json!(s), None => truthy(r.get("src")).unwrap_or(Value::Null) };
        let plan=crate::placement::parse_plan(&Value::Array(plan))?;
        #[cfg(all(feature="legacy-tools",feature="native-placement"))]
        let gain=if let Some(exp)=r.get("experience").filter(|_|body.get("formation_sample").is_some()){
            let mut row=exp.clone();
            row["position"]=jn((request.positional)(&plan));
            row
        }else{gain};
        Ok(crate::placement::Proposal {
            plan, gain, mode, source: src, fallback: truthy(r.get("fallback")).unwrap_or(Value::Null),
            alternatives: r["alternatives"].as_array().into_iter().flatten()
                .filter_map(|x| Some((x[0].as_str()?.to_owned(), crate::placement::parse_plan(&x[1]).ok()?))).collect(),
        })
    }
}

#[cfg(feature = "native-placement")]
fn scorer_leader() -> bool { static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *C.get_or_init(|| std::env::var("ECON_GEN_SCORER_LEADER").map(|v| v == "1").unwrap_or(false)) }
#[cfg(feature = "native-placement")]
fn scorer_k() -> f64 { static C: std::sync::OnceLock<f64> = std::sync::OnceLock::new(); *C.get_or_init(|| std::env::var("ECON_GEN_SCORER_K").ok().and_then(|x| x.parse().ok()).unwrap_or(16.0)) }
#[cfg(feature = "native-placement")]
fn scorer_gate() -> f64 { static C: std::sync::OnceLock<f64> = std::sync::OnceLock::new(); *C.get_or_init(|| std::env::var("ECON_GEN_SCORER_GATE").ok().and_then(|x| x.parse().ok()).unwrap_or(0.0)) }

/// ECON_GEN_SEARCH=K:M: (K samples, M seeds) or None
pub fn gen_search_cfg() -> Option<(usize, usize)> {
    static C: std::sync::OnceLock<Option<(usize, usize)>> = std::sync::OnceLock::new();
    *C.get_or_init(|| { let v = std::env::var("ECON_GEN_SEARCH").ok()?; let (a, b) = v.split_once(':')?; Some((a.trim().parse().ok()?, b.trim().parse().ok()?)) })
}

/// ECON_GEN_SEARCH_NORMAL=K:M (K samples, M seeds) or None
pub fn gen_search_normal_cfg() -> Option<(usize, usize)> {
    static C: std::sync::OnceLock<Option<(usize, usize)>> = std::sync::OnceLock::new();
    *C.get_or_init(|| { let v = std::env::var("ECON_GEN_SEARCH_NORMAL").ok()?; let (a, b) = v.split_once(':')?; Some((a.trim().parse().ok()?, b.trim().parse().ok()?)) })
}

/// Keep the current layout first, then the first valid sample of each signature in response order.
pub(crate) fn gen_candidates(g: &mut Game, gc: &GenCfg, start: &Plan, state: &Value, seed: u32, k: usize) -> Result<Vec<Plan>, String> {
    let body = json!({ "state": state, "seed": seed, "mode": "a", "K": k, "plans": true });
    let (status, out, response) = gen_post(g, gc, &body)?;
    let r = response.filter(|_| status == 200).ok_or_else(|| format!("gen: {}", out.chars().take(200).collect::<String>()))?;
    let mut cands = vec![start.clone()];
    let mut seen = std::collections::BTreeSet::from([sig_of(start)]);
    for sample in r["plans"].as_array().into_iter().flatten() {
        let Some(rows) = sample.as_array() else { continue };
        if gen_check(g, rows).is_some() { continue; }
        let Some(plan) = plan_of_json(sample) else { continue };
        if seen.insert(sig_of(&plan)) { cands.push(plan); }
    }
    Ok(cands)
}

/// postSync(port, body): one raw HTTP POST to 127.0.0.1:port → (status, body); `tag` names the server in errors
pub(crate) fn post_sync(port: u16, body: &str, tag: &str) -> Result<(u16, String), String> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("{} :{}: {}", tag, port, e))?;
    let head = format!("POST / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", port, body.len());
    s.write_all(head.as_bytes()).and_then(|_| s.write_all(body.as_bytes())).map_err(|e| format!("{} :{}: {}", tag, port, e))?;
    let mut buf = vec![];
    s.read_to_end(&mut buf).map_err(|e| format!("{} :{}: {}", tag, port, e))?;
    let at = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4).unwrap_or(0);
    let status = std::str::from_utf8(&buf[..at.min(buf.len())]).ok().and_then(|h| h.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok((status, String::from_utf8_lossy(&buf[at..]).to_string()))
}
