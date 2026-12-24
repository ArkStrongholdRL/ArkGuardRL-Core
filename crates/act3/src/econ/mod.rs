//! The economy env's own code (stronghold-rl/econ): rules, gains, candidates, observation, score, policy.
pub mod tables;
pub mod tabs;
pub mod gains;
pub mod rules;
pub mod cands;
pub mod encode;
pub mod score;
pub mod policy;
pub mod tokens;
pub mod team;
pub mod attn;
#[cfg(unix)]
pub mod remote;
/// the forward server speaks over a unix socket: without one every forward stays on this CPU
#[cfg(not(unix))]
pub mod remote {
    pub enum Remote {}
    impl Remote { pub fn forward(&self, _: &super::tokens::Toks, _: &[super::cands::Cand]) -> (Vec<f32>, f32) { match *self {} } }
    pub fn init(_net: &str, _dyn_w: usize) -> Option<&'static Remote> {
        if std::env::var("ECON_INFER_SOCK").is_ok_and(|s| !s.is_empty()) { panic!("ECON_INFER_SOCK needs unix sockets"); }
        None
    }
    pub fn get() -> Option<&'static Remote> { None }
    pub fn stats() -> (u64, u64, u64) { (0, 0, 0) }
}
