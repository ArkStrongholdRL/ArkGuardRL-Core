//! NumPy default_rng(seed) draws shared by the generator and formation policy.
pub(in crate::gen) struct Pcg64 { state: u128, inc: u128 }
impl Pcg64 {
    const MULT: u128 = 0x2360ED051FC65DA44385DF649FCCF645;
    fn step(&mut self) { self.state = self.state.wrapping_mul(Self::MULT).wrapping_add(self.inc); }
    pub(in crate::gen) fn new(seed: u32) -> Pcg64 {
        let w = seed_seq(&[seed], 8);
        let v: Vec<u64> = (0..4).map(|i| w[2 * i] as u64 | ((w[2 * i + 1] as u64) << 32)).collect();
        let (s, i) = (((v[0] as u128) << 64) | v[1] as u128, ((v[2] as u128) << 64) | v[3] as u128);
        let mut r = Pcg64 { state: 0, inc: (i << 1) | 1 };
        r.step();
        r.state = r.state.wrapping_add(s);
        r.step();
        r
    }
    fn next_u64(&mut self) -> u64 { self.step(); let s = self.state; (((s >> 64) as u64) ^ (s as u64)).rotate_right((s >> 122) as u32) }
    pub(in crate::gen) fn next_f64(&mut self) -> f64 { (self.next_u64() >> 11) as f64 * (1.0 / 9007199254740992.0) }
}
/// numpy SeedSequence(entropy).generate_state(n_words, uint32) (pool size 4, no spawn key)
fn seed_seq(entropy: &[u32], n_words: usize) -> Vec<u32> {
    const INIT_A: u32 = 0x43b0d7e5;
    const MULT_A: u32 = 0x931e8875;
    const INIT_B: u32 = 0x8b51f9dd;
    const MULT_B: u32 = 0x58f38ded;
    const MIX_L: u32 = 0xca01f9dd;
    const MIX_R: u32 = 0x4973f715;
    let mut hc = INIT_A;
    let mut hash = |v: u32| -> u32 { let mut v = v ^ hc; hc = hc.wrapping_mul(MULT_A); v = v.wrapping_mul(hc); v ^ (v >> 16) };
    let mix = |x: u32, y: u32| -> u32 { let r = MIX_L.wrapping_mul(x).wrapping_sub(MIX_R.wrapping_mul(y)); r ^ (r >> 16) };
    let mut pool = [0u32; 4];
    for i in 0..4 { pool[i] = hash(*entropy.get(i).unwrap_or(&0)); }
    for s in 0..4 { for dst in 0..4 { if s != dst { let h = hash(pool[s]); pool[dst] = mix(pool[dst], h); } } }
    for &e in entropy.iter().skip(4) { for dst in 0..4 { let h = hash(e); pool[dst] = mix(pool[dst], h); } }
    let mut hb = INIT_B;
    (0..n_words).map(|i| { let mut v = pool[i % 4] ^ hb; hb = hb.wrapping_mul(MULT_B); v = v.wrapping_mul(hb); v ^ (v >> 16) }).collect()
}
