//! Economy rules, gains, candidates, observations and scoring.
pub mod tables;
pub mod tabs;
pub mod gains;
pub mod rules;
pub mod cands;
pub mod encode;
pub mod score;
pub mod tokens;

// The external seat chooses its own actions. Only the legacy rollout tools run an economy net.
#[cfg(feature = "legacy-tools")]
pub mod policy;
#[cfg(feature = "legacy-tools")]
pub mod team;
#[cfg(feature = "legacy-tools")]
pub mod attn;
#[cfg(all(feature = "legacy-tools", unix))]
pub mod remote;
/// the forward server speaks over a unix socket: without one every forward stays on this CPU
#[cfg(all(feature = "legacy-tools", not(unix)))]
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

#[cfg(feature = "legacy-tools")]
pub use policy::Fwd;

/// Zero-sized workspace for the shared decision loop when no economy network is compiled.
#[cfg(not(feature = "legacy-tools"))]
#[derive(Default)]
pub struct Fwd;
#[cfg(not(feature = "legacy-tools"))]
impl Fwd {
    pub fn new() -> Self { Self }
}
