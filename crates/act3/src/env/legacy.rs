//! Economy policy inference and diagnostics for the historical CLI.
use super::*;
use crate::econ::policy::{self, Fwd};
use crate::econ::encode::EncCache;
use crate::game::Phase;
pub(super) struct Inputs {
    pub(super) ec: EncCache,
    pub(super) fwd: Fwd,
    pub(super) bans: bool,
    pub(super) diy: bool,
}

impl Inputs {
    pub(super) fn new(sh: &Shared, cfg: &Cfg, g: &Game, base: usize) -> (Self,usize) {
        let ban = Game::ban_size(&sh.tabs);
        let pol = sh.policy.as_ref();
        let full = base + ban + crate::diy::DIY_OBS;
        let diy = pol.map(|p| p.in_dim == full).unwrap_or(sh.attn.is_some() && cfg.diy);
        let bans = pol.map(|p| p.in_dim == base + ban || diy).unwrap_or(sh.attn.is_some());
        if let Some(p) = pol.filter(|_| cfg.diy && !diy) {
            panic!("ECON_DIY=1: the net's input is {} wide, not {} (bans + 选择自编 block): widen it with rl/widen_diy.py",p.in_dim,full);
        }
        let dim = if diy { full } else if bans { base + ban } else { base };
        (Self{ec:g.enc_cache(), fwd:Fwd::new(), bans,diy},dim)
    }
}


thread_local! {
    /// 联合模拟 ECON_COOP_NETS (crate::coop): the acting seat's own net, in place of `Shared::attn` for its decisions
    static NET_OV: std::cell::RefCell<Option<std::sync::Arc<crate::econ::attn::AttnNet>>> = const { std::cell::RefCell::new(None) };
}
/// the net `decide` uses on this thread in place of `Shared::attn` (None: Shared's own); crate::coop sets it around a seat's
/// decisions. With one set, the forward stays on the CPU (no ECON_INFER_SOCK batcher: it serves the main net only).
pub fn set_net_override(n: Option<std::sync::Arc<crate::econ::attn::AttnNet>>) { NET_OV.with(|c| *c.borrow_mut() = n); }
pub fn net_override() -> Option<std::sync::Arc<crate::econ::attn::AttnNet>> { NET_OV.with(|c| c.borrow().clone()) }
thread_local! {
    /// 联合模拟 ECON_COOP_POOL_EPS (crate::coop): the acting seat's probability of a uniformly random candidate in place of its net's
    static RAND_EPS: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}
/// the probability with which `decide` on this thread replaces the net's choice by a uniformly random candidate (0: never); crate::coop
/// sets it around a seat's decisions (a pool seat: ECON_COOP_POOL_EPS, every other seat 0)
pub fn set_rand_eps(e: f64) { RAND_EPS.with(|c| c.set(e)); }
pub fn rand_eps() -> f64 { RAND_EPS.with(|c| c.get()) }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum CoreChoice { Off, Probe, Model }
/// SH_CORE_CHOICE: unset / 0 = group 0 (the bot default), probe = group 0 with both groups' values recorded, model = the net's pick
pub(super) fn core_choice_cfg() -> CoreChoice {
    static C: std::sync::OnceLock<CoreChoice> = std::sync::OnceLock::new();
    *C.get_or_init(|| match std::env::var("SH_CORE_CHOICE").unwrap_or_default().trim() {
        "" | "0" | "off" => CoreChoice::Off, "probe" => CoreChoice::Probe, "model" | "1" => CoreChoice::Model,
        o => panic!("SH_CORE_CHOICE={}: expected off, probe or model", o),
    })
}
/// The net's value of the match with each core group kept, read where the match's first decision is read: the 选择自编 step
/// (round 0, its first tier; the value does not depend on the candidates). On copies; the game itself is untouched.
pub(super) fn core_group_values<'d>(g: &Game<'d>, sh: &'d Shared, cfg: &Cfg, groups: &[Vec<crate::data::BId>; 2]) -> Option<[f32; 2]> {
    let an = sh.attn.as_ref()?;
    let tab = if cfg.diy { sh.diy? } else { return None };
    let d = g.d;
    let mut out = [0f32; 2];
    for pick in 0..2 {
        let mut gc = g.clone();
        super::setup::apply_core_group(&mut gc, groups.clone(), pick);
        gc.band_id = Some(cfg.band.clone());
        gc.lp = d.start_lp(&cfg.band) as f64;
        gc.phase = Phase::BattleCheck;
        let bst = crate::diy::BringSt { tier: crate::diy::DIY_TIERS[0], picks: vec![], used_owned: vec![], off: gc.diy_off(), tab };
        let cands = gc.diy_candidates(&sh.tabs, &bst);
        let ctx = gc.cctx(&sh.tabs);
        let tok = gc.tokens(&sh.tabs, &ctx, &St::default(), "diy", None, &cands);
        let mut w = crate::econ::attn::AttnWork::default();
        out[pick] = crate::econ::attn::forward_toks(an, &mut w, &tok, &cands).1;
    }
    Some(out)
}

/// SH_CORE_BIAS=<bondId>:<bias> (diagnostic, ceiling test U3): (bond index, bias) or None
fn core_bias(g: &Game) -> Option<(crate::data::BId, f32)> {
    static CFG: std::sync::OnceLock<Option<(String, f32)>> = std::sync::OnceLock::new();
    let c = CFG.get_or_init(|| std::env::var("SH_CORE_BIAS").ok().and_then(|v| { let (b, x) = v.split_once(':')?; Some((b.trim().to_string(), x.trim().parse().ok()?)) }));
    let (b, x) = c.as_ref()?;
    Some((g.d.bid(b)?, *x))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn decide<'d>(g: &mut Game<'d>, sh: &Shared, cfg: &Cfg, ctx: &crate::econ::cands::Ctx, phase: &str, cands: &[Cand], ec: &mut EncCache, st: &St, last: Option<&ScoreOut>, bans_on: bool, diy_obs: bool, bring: Option<&crate::diy::BringSt>, obs_dim: usize,
          fwd: &mut Fwd, rs: &mut DoubleLcg, steps: &mut Vec<Step>, phi: f64, tr: &mut Vec<String>, dec_n: &mut usize, replay: Option<&Replay>) -> usize {
    let base = g.obs_base_size(); let ext = Game::extra_size(&sh.tabs);
    let mut obs = vec![0f32; obs_dim];
    g.encode_gf(ec, st, &mut obs[..base]);
    g.encode_extra(&sh.tabs, ctx, phase, last.map(|s| (s.total, s.dmg, s.surv, s.pen)), &mut obs[base..base + ext]);
    let ban = Game::ban_size(&sh.tabs);
    if bans_on { if ec.ban.is_none() { ec.ban = Some(g.encode_bans(&sh.tabs)); } obs[base + ext..base + ext + ban].copy_from_slice(ec.ban.as_ref().unwrap()); }
    if diy_obs { g.encode_diy(bring, &mut obs[base + ext + ban..base + ext + ban + crate::diy::DIY_OBS]); }
    // tokens: for the attention net's forward and SH_TOK's output
    let ov = net_override();
    let attn = ov.as_deref().or(sh.attn.as_ref());
    let tok = if attn.is_some() || crate::econ::tokens::on() { Some(g.tokens(&sh.tabs, ctx, st, phase, last.map(|s| (s.total, s.dmg, s.surv, s.pen)), cands)) } else { None };
    let (a, logp, value, logits) = if cands.len() == 1 { (0usize, 0.0f64, 0.0f32, None) } else {
        let tp = crate::tprof::start();
        let (logits, value) = match attn {
            // the GPU batcher serves the main net, and only without the teammate input (its server has no team pathway)
            Some(an) => match crate::econ::remote::get().filter(|_| ov.is_none() && !(an.has_team() && tok.as_ref().map(|t| t.tm.is_some()).unwrap_or(false))) {
                Some(r) => r.forward(tok.as_ref().unwrap(), cands),
                None => crate::econ::attn::forward_toks(an, &mut fwd.attn, tok.as_ref().unwrap(), cands),
            },
            None => policy::forward(sh.policy.as_ref().expect("policy"), fwd, &obs, cands),
        };
        let mut logits = logits;
        if let Some((bid, bias)) = core_bias(g) {
            for (k, c) in cands.iter().enumerate() {
                let (cid, w): (Option<u16>, f32) = match c.act {
                    crate::econ::cands::Act::Buy(i) => (g.shop.slots.get(i).and_then(|s| s.as_ref()).filter(|s| matches!(s.kind, crate::game::Kind::Chess)).map(|s| s.id), 1.0),
                    crate::econ::cands::Act::Offer(i) => (g.offers.first().and_then(|o| o.slots.get(i)).filter(|s| matches!(s.kind, crate::game::Kind::Chess)).map(|s| s.id), 1.0),
                    crate::econ::cands::Act::Field(u) => (g.piece(u).filter(|p| matches!(p.kind, crate::game::Kind::Chess)).map(|p| p.id), 0.5),
                    crate::econ::cands::Act::Sell(u) => (g.piece(u).filter(|p| matches!(p.kind, crate::game::Kind::Chess)).map(|p| p.id), -1.0),
                    _ => (None, 0.0),
                };
                if let Some(cid) = cid { if g.d.chess.get(cid as usize).map(|ch| ch.bonds.contains(&bid)).unwrap_or(false) { logits[k] += bias * w; } }
            }
        }
        crate::tprof::stop(tp, crate::tprof::FWD);
        let mut rnd = || rs.next();
        let (mut a, logp) = policy::sample(&logits, &mut rnd, cfg.greedy);
        // ECON_COOP_POOL_EPS: a pool seat (a weaker teammate) takes a uniformly random candidate with that probability; the seat's own
        // stream draws it, so seats without it (eps 0) play exactly as before. Its steps are frozen (out of every update): logp stays the net's.
        let eps = rand_eps();
        if eps > 0.0 && rnd() < eps { a = ((rnd() * cands.len() as f64) as usize).min(cands.len() - 1); }
        if let Some(rp) = replay { if rp.use_actions { if let Some(&ja) = rp.actions.get(*dec_n) { if ja < cands.len() { a = ja; } } } }
        // Test-only hook for the command vertical slice: always take the first available command.
        if std::env::var("SH_FORCE_COMMAND").as_deref() == Ok("1") {
            if let Some(i) = cands.iter().position(|c| matches!(c.act, crate::econ::cands::Act::Command(_))) { a = i; }
        }
        (a, logp, value, Some(logits))
    };
    if cfg.trace {
        let nz: Vec<Value> = obs.iter().enumerate().filter(|(_, v)| **v != 0.0).map(|(i, v)| json!([i, *v as f64])).collect();
        tr.push(json!({"ev": "dec", "r": g.round, "step": *dec_n, "k": cands.len(),
            "cands": cands.iter().map(|c| { let mut v = vec![json!(c.t), json!(c.a), json!(c.b), json!(c.i), json!(c.y)]; v.extend(c.dyv().iter().map(|x| json!(*x as f64))); v.push(json!(c.act.json())); Value::Array(v) }).collect::<Vec<_>>(),
            "obs": nz, "a": a, "logp": logp, "value": value as f64, "logits": logits.as_ref().map(|l| l.iter().map(|x| *x as f64).collect::<Vec<_>>()), "st": g.state_json(&sh.tabs)}).to_string());
    }
    *dec_n += 1;
    let (tok, lg) = if crate::econ::tokens::on() { (tok.map(Box::new), logits.unwrap_or_else(|| vec![0.0; cands.len()])) } else { (None, vec![]) };
    steps.push(Step { obs, cands: cands.to_vec(), a: a as i16, logp: logp as f32, value, round: g.round as i16, phi: phi as f32, tok, lg });
    a
}
