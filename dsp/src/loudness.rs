//! Loudness: ITU-R BS.1770-5 K-weighting, gating and true peak, with the EBU Tech 3341 time scales
//! (momentary 0.4 s, short-term 3 s) and the EBU Tech 3342 loudness range.
//!
//! Energy is kept in 1 ms sub-blocks, so every window is a sliding rectangular window and the
//! 400 ms gating blocks (75 % overlap, one every 100 ms) are exact at any sample rate.
//! A mono input is one channel with weight 1, as BS.1770 defines it. Stereo is L + R, both weight 1.

pub const FLOOR: f32 = -200.0;
const RING: usize = 30_008;
const BINS: usize = 10_000; // 0.01 LU steps from -70 to +30 LUFS
const BIN_LU: f64 = 0.01;
const ABS_GATE: f64 = -70.0;
const OFFSET: f64 = -0.691;

#[derive(Clone, Copy, Default)]
struct Biquad { b0: f64, b1: f64, b2: f64, a1: f64, a2: f64, z1: f64, z2: f64 }

impl Biquad {
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[cfg(target_arch = "aarch64")]
mod v2 {
    use core::arch::aarch64::*;
    pub type V2 = float64x2_t;
    #[inline(always)] pub unsafe fn load2(p: *const f32) -> V2 { unsafe { vcvt_f64_f32(vld1_f32(p)) } }
    #[inline(always)] pub fn pair(a: f64, b: f64) -> V2 { unsafe { vsetq_lane_f64::<1>(b, vsetq_lane_f64::<0>(a, vdupq_n_f64(0.0))) } }
    #[inline(always)] pub fn lanes(v: V2) -> [f64; 2] { unsafe { [vgetq_lane_f64::<0>(v), vgetq_lane_f64::<1>(v)] } }
    #[inline(always)] pub fn add(a: V2, b: V2) -> V2 { unsafe { vaddq_f64(a, b) } }
    #[inline(always)] pub fn sub(a: V2, b: V2) -> V2 { unsafe { vsubq_f64(a, b) } }
    #[inline(always)] pub fn mul(a: V2, b: V2) -> V2 { unsafe { vmulq_f64(a, b) } }
}

#[cfg(target_arch = "x86_64")]
mod v2 {
    use core::arch::x86_64::*;
    pub type V2 = __m128d;
    #[inline(always)] pub unsafe fn load2(p: *const f32) -> V2 { unsafe { _mm_cvtps_pd(_mm_castsi128_ps(_mm_loadl_epi64(p as *const __m128i))) } }
    #[inline(always)] pub fn pair(a: f64, b: f64) -> V2 { unsafe { _mm_set_pd(b, a) } }
    #[inline(always)] pub fn lanes(v: V2) -> [f64; 2] { unsafe { [_mm_cvtsd_f64(v), _mm_cvtsd_f64(_mm_unpackhi_pd(v, v))] } }
    #[inline(always)] pub fn add(a: V2, b: V2) -> V2 { unsafe { _mm_add_pd(a, b) } }
    #[inline(always)] pub fn sub(a: V2, b: V2) -> V2 { unsafe { _mm_sub_pd(a, b) } }
    #[inline(always)] pub fn mul(a: V2, b: V2) -> V2 { unsafe { _mm_mul_pd(a, b) } }
}

/// Stage 1 (head shelf) and stage 2 (RLB high-pass). At 48 kHz these are the BS.1770 Table 1 and 2
/// values; other rates keep the same frequency response through the analogue prototype.
pub fn k_weighting(sr: f64) -> ([f64; 5], [f64; 5]) {
    if (sr - 48_000.0).abs() < 0.5 {
        return ([1.53512485958697, -2.69169618940638, 1.19839281085285, -1.69065929318241, 0.73248077421585],
                [1.0, -2.0, 1.0, -1.99004745483398, 0.99007225036621]);
    }
    let (f0, g, q) = (1681.974450955533_f64, 3.999843853973347_f64, 0.7071752369554196_f64);
    let k = (std::f64::consts::PI * f0 / sr).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let s1 = [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0,
              2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
    let (f0, q) = (38.13547087602444_f64, 0.5003270373238773_f64);
    let k = (std::f64::consts::PI * f0 / sr).tan();
    let a0 = 1.0 + k / q + k * k;
    let s2 = [1.0, -2.0, 1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
    (s1, s2)
}

fn biquad(c: [f64; 5]) -> Biquad { Biquad { b0: c[0], b1: c[1], b2: c[2], a1: c[3], a2: c[4], z1: 0.0, z2: 0.0 } }

/// BS.1770-5 Annex 2, 4x interpolating FIR, 12 taps per phase (rows are taps, columns are phases).
/// Every value is a multiple of 2^-16, so f32 holds it exactly.
const TP_FIR: [[f32; 4]; 12] = [
    [0.0017089843750, -0.0291748046875, -0.0189208984375, -0.0083007812500],
    [0.0109863281250, 0.0292968750000, 0.0330810546875, 0.0148925781250],
    [-0.0196533203125, -0.0517578125000, -0.0582275390625, -0.0266113281250],
    [0.0332031250000, 0.0891113281250, 0.1015625000000, 0.0476074218750],
    [-0.0594482421875, -0.1665039062500, -0.2003173828125, -0.1022949218750],
    [0.1373291015625, 0.4650878906250, 0.7797851562500, 0.9721679687500],
    [0.9721679687500, 0.7797851562500, 0.4650878906250, 0.1373291015625],
    [-0.1022949218750, -0.2003173828125, -0.1665039062500, -0.0594482421875],
    [0.0476074218750, 0.1015625000000, 0.0891113281250, 0.0332031250000],
    [-0.0266113281250, -0.0582275390625, -0.0517578125000, -0.0196533203125],
    [0.0148925781250, 0.0330810546875, 0.0292968750000, 0.0109863281250],
    [-0.0083007812500, -0.0189208984375, -0.0291748046875, 0.0017089843750],
];
/// Largest sum of |taps| over the four phases (2.02283), rounded up: a chunk whose largest sample times this cannot lift tp_max.
const TP_GAIN: f64 = 2.0235;
/// Margin of the f32 screen: a 12-tap f32 sum is within 1.5e-6 of the largest input, this is twice that.
const TP_SCREEN: f64 = 3.0e-6;

/// The twelve taps of TP_FIR as the screen's operands, built once per chunk so the frame loop keeps them in registers.
#[cfg(target_arch = "aarch64")]
type Fir = [std::arch::aarch64::float32x4_t; 12];
#[cfg(not(target_arch = "aarch64"))]
type Fir = [[f32; 4]; 12];

#[cfg(target_arch = "aarch64")]
fn fir_operands() -> Fir {
    unsafe {
        std::array::from_fn(|k| {
            let mut v = std::arch::aarch64::vld1q_f32(TP_FIR[k].as_ptr());
            // An empty asm pins the vector in a register: without it the compiler reloads each tap from the table in every frame.
            std::arch::asm!("/* {0:v} */", inout(vreg) v, options(nomem, nostack, preserves_flags));
            v
        })
    }
}
#[cfg(not(target_arch = "aarch64"))]
fn fir_operands() -> Fir { TP_FIR }

/// The screen's limit for tp_max, rounded to f32 and lowered a little: a phase below it is below tp_max - margin.
fn screen_limit(tp_max: f64, margin: f64) -> f32 { ((tp_max - margin).min(1.0e38) as f32) * 0.99999 }

/// True if every phase of the 12-tap window is below `limit` in absolute value (NaN is not). The phases are
/// f32 lanes, NEON on arm64 and SSE on x86_64, and only a screen: see TP_SCREEN.
#[inline(always)]
fn screen_below(fir: &Fir, w: &[f32], limit: f32) -> bool {
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        debug_assert_eq!(w.len(), 12); // the raw loads below read exactly these twelve values
        let t = [vld1q_f32(w.as_ptr()), vld1q_f32(w.as_ptr().add(4)), vld1q_f32(w.as_ptr().add(8))];
        let mut acc = vdupq_n_f32(0.0);
        macro_rules! tap { ($k:literal) => { acc = vaddq_f32(acc, vmulq_laneq_f32::<{ $k % 4 }>(fir[$k], t[$k / 4])); }; }
        tap!(0); tap!(1); tap!(2); tap!(3); tap!(4); tap!(5); tap!(6); tap!(7); tap!(8); tap!(9); tap!(10); tap!(11);
        vminvq_u32(vcltq_f32(vabsq_f32(acc), vdupq_n_f32(limit))) != 0
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        use std::arch::x86_64::*;
        let mut acc = _mm_setzero_ps();
        for k in 0..12 { acc = _mm_add_ps(acc, _mm_mul_ps(_mm_loadu_ps(fir[k].as_ptr()), _mm_set1_ps(w[k]))); }
        _mm_movemask_ps(_mm_cmplt_ps(_mm_andnot_ps(_mm_set1_ps(-0.0), acc), _mm_set1_ps(limit))) == 0xF
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        let mut acc = [0f32; 4];
        for k in 0..12 { for p in 0..4 { acc[p] += fir[k][p] * w[k]; } }
        acc.iter().all(|a| a.abs() < limit)
    }
}

/// Counts and energies of block loudness values in 0.01 LU bins, for the gated statistics.
struct Histogram { count: Vec<u32>, energy: Vec<f64>, lo: usize, hi: usize, dirty: std::cell::Cell<bool> }

impl Histogram {
    fn new() -> Self {
        Self { count: vec![0; BINS], energy: vec![0.0; BINS], lo: BINS, hi: 0, dirty: std::cell::Cell::new(false) }
    }
    fn clear(&mut self) {
        self.count.iter_mut().for_each(|c| *c = 0);
        self.energy.iter_mut().for_each(|e| *e = 0.0);
        self.lo = BINS; self.hi = 0;
        self.dirty.set(false);
    }
    fn add(&mut self, loudness: f64, z: f64) {
        if loudness <= ABS_GATE { return; }
        let i = (((loudness - ABS_GATE) / BIN_LU) as usize).min(BINS - 1);
        self.count[i] += 1;
        self.energy[i] += z;
        self.lo = self.lo.min(i);
        self.hi = self.hi.max(i);
        self.dirty.set(true);
    }
    /// First bin above the threshold that sits `rel` LU below the absolute-gated mean, or None when empty.
    fn relative_start(&self, rel: f64) -> Option<usize> {
        if self.lo > self.hi { return None; }
        let (mut n, mut e) = (0u64, 0.0f64);
        for i in self.lo..=self.hi { n += self.count[i] as u64; e += self.energy[i]; }
        if n == 0 { return None; }
        let threshold = OFFSET + 10.0 * (e / n as f64).log10() + rel;
        Some((((threshold - ABS_GATE) / BIN_LU).floor() + 1.0).clamp(0.0, BINS as f64) as usize)
    }
    fn integrated(&self) -> Option<f64> {
        let start = self.relative_start(-10.0)?;
        let from = start.max(self.lo);
        let (mut n, mut e) = (0u64, 0.0f64);
        for i in from..=self.hi { n += self.count[i] as u64; e += self.energy[i]; }
        if n == 0 { return None; }
        Some(OFFSET + 10.0 * (e / n as f64).log10())
    }
    fn range(&self) -> Option<f64> {
        let start = self.relative_start(-20.0)?;
        let from = start.max(self.lo);
        let mut n: u64 = 0;
        for i in from..=self.hi { n += self.count[i] as u64; }
        if n == 0 { return None; }
        let pick = |percent: f64| -> f64 {
            // Tech 3342 reference: sorted(round((n - 1) * p / 100 + 1)), one-based.
            let rank = (((n - 1) as f64) * percent / 100.0 + 1.0).round() as u64;
            let mut seen = 0u64;
            for i in from..=self.hi {
                seen += self.count[i] as u64;
                if seen >= rank { return ABS_GATE + (i as f64 + 0.5) * BIN_LU; }
            }
            ABS_GATE + (BINS as f64) * BIN_LU
        };
        Some(pick(95.0) - pick(10.0))
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
pub struct Readings {
    pub momentary: f32,
    pub short_term: f32,
    pub sliding: f32,
    pub integrated: f32,
    pub range: f32,
    pub true_peak: f32,
    pub max_momentary: f32,
    pub max_short_term: f32,
    /// 1 once 60 s have been measured since the reset (the range reading is not stable before that).
    pub range_stable: i32,
    /// Seconds measured since the reset.
    pub elapsed: f32,
    /// Highest absolute sample value since the reset, in dBFS.
    pub sample_peak: f32,
}

pub struct Loudness {
    sr: f64,
    stage1: [Biquad; 2],
    stage2: [Biquad; 2],
    tp_hist: [[f32; 24]; 2],
    tp_pos: usize,
    tp_max: f64,
    sample_max: f64,
    ring_e: Vec<f64>,
    ring_n: Vec<u32>,
    n_sub: u64,
    sub_energy: f64,
    sub_start: u64,
    samples: u64,
    edge: f64,
    win: [usize; 3],
    win_e: [f64; 3],
    win_n: [u64; 3],
    integrated_hist: Histogram,
    range_hist: Histogram,
    integrated: std::cell::Cell<f64>,
    range: std::cell::Cell<f64>,
    max_m: f64,
    max_s: f64,
}

fn db(z: f64) -> f64 { if z < 1.0e-14 { FLOOR as f64 } else { OFFSET + 10.0 * z.log10() } }

impl Loudness {
    pub fn new(sample_rate: f64) -> Self {
        let mut l = Self {
            sr: 48_000.0, stage1: [Biquad::default(); 2], stage2: [Biquad::default(); 2],
            tp_hist: [[0.0; 24]; 2], tp_pos: 0, tp_max: 0.0, sample_max: 0.0,
            ring_e: vec![0.0; RING], ring_n: vec![0; RING], n_sub: 0, sub_energy: 0.0, sub_start: 0,
            samples: 0, edge: 48.0, win: [400, 3000, 10_000], win_e: [0.0; 3], win_n: [0; 3],
            integrated_hist: Histogram::new(), range_hist: Histogram::new(),
            integrated: std::cell::Cell::new(FLOOR as f64), range: std::cell::Cell::new(0.0), max_m: FLOOR as f64, max_s: FLOOR as f64,
        };
        l.set_sample_rate(sample_rate);
        l
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        self.sr = sample_rate.clamp(8_000.0, 768_000.0);
        let (s1, s2) = k_weighting(self.sr);
        self.stage1 = [biquad(s1); 2];
        self.stage2 = [biquad(s2); 2];
        self.reset();
    }

    pub fn sample_rate(&self) -> f64 { self.sr }

    /// Length of the extra sliding window, 1 to 30 s.
    pub fn set_window(&mut self, seconds: f32) {
        let w = ((seconds.clamp(1.0, 30.0) * 1000.0).round() as usize).min(RING - 8);
        if w == self.win[2] { return; }
        self.win[2] = w;
        let (mut e, mut n) = (0.0, 0u64);
        let have = (self.n_sub as usize).min(w);
        for k in 0..have {
            let i = (self.n_sub as usize - 1 - k) % RING;
            e += self.ring_e[i];
            n += self.ring_n[i] as u64;
        }
        self.win_e[2] = e;
        self.win_n[2] = n;
    }

    pub fn reset(&mut self) {
        for c in 0..2 {
            self.stage1[c].z1 = 0.0; self.stage1[c].z2 = 0.0;
            self.stage2[c].z1 = 0.0; self.stage2[c].z2 = 0.0;
        }
        self.tp_hist = [[0.0; 24]; 2];
        self.tp_max = 0.0;
        self.sample_max = 0.0;
        self.ring_e.iter_mut().for_each(|v| *v = 0.0);
        self.ring_n.iter_mut().for_each(|v| *v = 0);
        self.n_sub = 0; self.sub_energy = 0.0; self.sub_start = 0; self.samples = 0;
        self.edge = self.sr / 1000.0;
        self.win_e = [0.0; 3];
        self.win_n = [0; 3];
        self.integrated_hist.clear();
        self.range_hist.clear();
        self.integrated.set(FLOOR as f64);
        self.range.set(0.0);
        self.max_m = FLOOR as f64;
        self.max_s = FLOOR as f64;
    }

    /// One frame. With `stereo` false only `l` is measured (a mono input, weight 1).
    pub fn process(&mut self, l: f32, r: f32, stereo: bool) {
        if stereo { self.process_interleaved(&[l, r], 2); } else { self.process_interleaved(&[l], 1); }
    }

    /// Measures a block in pieces that end at each 1 ms edge; a piece runs its stages one after another.
    pub fn process_interleaved(&mut self, samples: &[f32], channels: usize) {
        if channels == 0 { return; }
        let frames = samples.len() / channels;
        let mut done = 0;
        while done < frames {
            // The first sample count that satisfies `samples as f64 >= edge - 1e-9`.
            let reach = ((self.edge - 1.0e-9).ceil() as u64).max(self.samples + 1);
            let take = ((reach - self.samples) as usize).min(frames - done);
            let chunk = &samples[done * channels..(done + take) * channels];
            self.k_weight(chunk, channels);
            self.sample_peak(chunk, channels);
            self.true_peak(chunk, channels);
            done += take;
            self.samples += take as u64;
            if self.samples as f64 >= self.edge - 1.0e-9 {
                let n = (self.samples - self.sub_start) as u32;
                self.sub_start = self.samples;
                let e = std::mem::take(&mut self.sub_energy);
                self.push(e, n);
                self.edge = (self.n_sub + 1) as f64 * self.sr / 1000.0;
            }
        }
    }

    /// K-weighting of each frame: the channel energies are summed first, then added to the sub-block.
    fn k_weight(&mut self, chunk: &[f32], channels: usize) {
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        {
            if channels == 2 {
                unsafe {
                    let (s1, s2) = (self.stage1, self.stage2);
                    let (b01, b11, b21, a11, a21) = (v2::pair(s1[0].b0, s1[1].b0), v2::pair(s1[0].b1, s1[1].b1), v2::pair(s1[0].b2, s1[1].b2), v2::pair(s1[0].a1, s1[1].a1), v2::pair(s1[0].a2, s1[1].a2));
                    let (b02, b12, b22, a12, a22) = (v2::pair(s2[0].b0, s2[1].b0), v2::pair(s2[0].b1, s2[1].b1), v2::pair(s2[0].b2, s2[1].b2), v2::pair(s2[0].a1, s2[1].a1), v2::pair(s2[0].a2, s2[1].a2));
                    let (mut z11, mut z21, mut z12, mut z22) = (v2::pair(s1[0].z1, s1[1].z1), v2::pair(s1[0].z2, s1[1].z2), v2::pair(s2[0].z1, s2[1].z1), v2::pair(s2[0].z2, s2[1].z2));
                    let mut energy = self.sub_energy;
                    let mut p = chunk.as_ptr();
                    for _ in 0..chunk.len() / 2 {
                        let x = v2::load2(p);
                        p = p.add(2);
                        let y1 = v2::add(v2::mul(b01, x), z11);
                        let n11 = v2::add(v2::sub(v2::mul(b11, x), v2::mul(a11, y1)), z21);
                        let n21 = v2::sub(v2::mul(b21, x), v2::mul(a21, y1));
                        z11 = n11; z21 = n21;
                        let y2 = v2::add(v2::mul(b02, y1), z12);
                        let n12 = v2::add(v2::sub(v2::mul(b12, y1), v2::mul(a12, y2)), z22);
                        let n22 = v2::sub(v2::mul(b22, y1), v2::mul(a22, y2));
                        z12 = n12; z22 = n22;
                        let sq = v2::mul(y2, y2);
                        let [l, r] = v2::lanes(sq);
                        let e = (0.0 + l) + r;
                        energy += e;
                    }
                    let (l11, l21, l12, l22) = (v2::lanes(z11), v2::lanes(z21), v2::lanes(z12), v2::lanes(z22));
                    for c in 0..2 {
                        self.stage1[c].z1 = l11[c]; self.stage1[c].z2 = l21[c];
                        self.stage2[c].z1 = l12[c]; self.stage2[c].z2 = l22[c];
                    }
                    self.sub_energy = energy;
                    return;
                }
            }
        }
        for frame in chunk.chunks_exact(channels) {
            let input = [frame[0] as f64, if channels > 1 { frame[1] as f64 } else { 0.0 }];
            let mut energy = 0.0;
            for c in 0..channels.min(2) {
                let y = self.stage2[c].run(self.stage1[c].run(input[c]));
                energy += y * y;
            }
            self.sub_energy += energy;
        }
    }

    /// Highest absolute sample per channel since the reset.
    fn sample_peak(&mut self, chunk: &[f32], channels: usize) {
        if channels == 2 {
            let mut m = self.sample_max;
            for frame in chunk.chunks_exact(2) {
                m = m.max((frame[0] as f64).abs());
                m = m.max((frame[1] as f64).abs());
            }
            self.sample_max = m;
            return;
        }
        for frame in chunk.chunks_exact(channels) {
            for c in 0..channels.min(2) {
                self.sample_max = self.sample_max.max((frame[c] as f64).abs());
            }
        }
    }

    /// True peak: the four interpolated phases of the unweighted signal, from a 12-sample history.
    /// A chunk whose largest sample, history included, cannot lift a phase above tp_max skips the FIR.
    /// Otherwise each frame is screened in f32, and only a frame that may lift tp_max is computed in f64.
    fn true_peak(&mut self, chunk: &[f32], channels: usize) {
        // f32::max ignores NaN, as tp_max does: a window holding a NaN has NaN phases, which never count.
        let mut m = 0f32;
        for &x in chunk { m = m.max(x.abs()); }
        for h in &self.tp_hist { for &x in &h[..12] { m = m.max(x.abs()); } }
        let fir = f64::from(m) * TP_GAIN > self.tp_max;
        let margin = f64::from(m) * TP_SCREEN + 1.0e-30; // the last term covers f32 flush-to-zero
        let mut limit = screen_limit(self.tp_max, margin);
        let operands = fir_operands();
        let mut pos = self.tp_pos % 12; // a local lets the compiler see the ring index stays below 12, so it drops the bounds checks
        for frame in chunk.chunks_exact(channels) {
            for c in 0..channels.min(2) {
                let h = &mut self.tp_hist[c];
                h[pos] = frame[c];
                h[pos + 12] = frame[c];
                if !fir { continue; }
                let taps = &h[pos + 1..pos + 13];
                if screen_below(&operands, taps, limit) { continue; }
                let mut exact = [0f64; 4];
                for k in 0..12 { for p in 0..4 { exact[p] += f64::from(TP_FIR[k][p]) * f64::from(taps[k]); } }
                for y in exact { self.tp_max = self.tp_max.max(y.abs()); }
                limit = screen_limit(self.tp_max, margin);
            }
            pos = (pos + 1) % 12;
        }
        self.tp_pos = pos;
    }

    fn push(&mut self, e: f64, n: u32) {
        let index = self.n_sub as usize % RING;
        self.ring_e[index] = e;
        self.ring_n[index] = n;
        for w in 0..3 {
            self.win_e[w] += e;
            self.win_n[w] += n as u64;
            if self.n_sub as usize >= self.win[w] {
                let old = (self.n_sub as usize - self.win[w]) % RING;
                self.win_e[w] = (self.win_e[w] - self.ring_e[old]).max(0.0);
                self.win_n[w] -= self.ring_n[old] as u64;
            }
        }
        self.n_sub += 1;
        if self.n_sub >= 400 { self.max_m = self.max_m.max(self.window_db(0)); }
        if self.n_sub >= 3000 { self.max_s = self.max_s.max(self.window_db(1)); }
        self.gate_blocks();
    }

    /// Every 100 ms the 400 ms block that ends now enters the integrated and range histograms.
    fn gate_blocks(&mut self) {
        if self.n_sub % 100 == 0 {
            if self.n_sub >= 400 {
                let z = self.win_e[0] / self.win_n[0].max(1) as f64;
                self.integrated_hist.add(db(z), z);
            }
            if self.n_sub >= 3000 {
                let z = self.win_e[1] / self.win_n[1].max(1) as f64;
                self.range_hist.add(db(z), z);
            }
        }
    }

    fn window_db(&self, w: usize) -> f64 {
        db(self.win_e[w] / self.win_n[w].max(1) as f64)
    }

    pub fn readings(&self) -> Readings {
        if self.integrated_hist.dirty.get() {
            self.integrated.set(self.integrated_hist.integrated().unwrap_or(FLOOR as f64));
            self.integrated_hist.dirty.set(false);
        }
        if self.range_hist.dirty.get() {
            self.range.set(self.range_hist.range().unwrap_or(0.0));
            self.range_hist.dirty.set(false);
        }
        let heard = self.n_sub > 0;
        let tp = if self.tp_max > 1.0e-9 { 20.0 * self.tp_max.log10() } else { FLOOR as f64 };
        Readings {
            momentary: if heard { self.window_db(0) as f32 } else { FLOOR },
            short_term: if heard { self.window_db(1) as f32 } else { FLOOR },
            sliding: if heard { self.window_db(2) as f32 } else { FLOOR },
            integrated: self.integrated.get() as f32,
            range: self.range.get() as f32,
            true_peak: tp as f32,
            max_momentary: self.max_m as f32,
            max_short_term: self.max_s as f32,
            range_stable: (self.n_sub >= 60_000) as i32,
            elapsed: (self.n_sub as f32) / 1000.0,
            sample_peak: if self.sample_max > 1.0e-9 { (20.0 * self.sample_max.log10()) as f32 } else { FLOOR },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48_000.0;

    fn tone(l: &mut Loudness, seconds: f64, dbfs: f64) {
        tone_at(l, seconds, dbfs, 1000.0, 0.0);
    }

    fn tone_at(l: &mut Loudness, seconds: f64, dbfs: f64, hz: f64, phase_deg: f64) {
        let amp = 10f64.powf(dbfs / 20.0);
        let n = (seconds * l.sample_rate()).round() as usize;
        let p = phase_deg.to_radians();
        for i in 0..n {
            let v = (amp * (std::f64::consts::TAU * hz * i as f64 / l.sample_rate() + p).sin()) as f32;
            l.process(v, v, true);
        }
    }

    fn silence(l: &mut Loudness, seconds: f64) {
        for _ in 0..(seconds * l.sample_rate()).round() as usize { l.process(0.0, 0.0, true); }
    }

    fn near(value: f32, expect: f64, tol: f64, what: &str) {
        assert!((value as f64 - expect).abs() <= tol, "{what}: {value} vs {expect} +/- {tol}");
    }

    #[test]
    fn k_weighting_at_other_rates_matches_the_48k_table_where_both_exist() {
        // The analogue prototype evaluated at 48 kHz must reproduce BS.1770 Tables 1 and 2.
        let (f0, g, q) = (1681.974450955533_f64, 3.999843853973347_f64, 0.7071752369554196_f64);
        let k = (std::f64::consts::PI * f0 / SR).tan();
        let vh = 10f64.powf(g / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let a0 = 1.0 + k / q + k * k;
        let b0 = (vh + vb * k / q + k * k) / a0;
        let a1 = 2.0 * (k * k - 1.0) / a0;
        let (table1, _) = k_weighting(SR);
        assert!((b0 - table1[0]).abs() < 1.0e-6 && (a1 - table1[3]).abs() < 1.0e-6);
    }

    #[test]
    fn ebu_3341_case_1_to_2_calibration_tone() {
        let mut l = Loudness::new(SR);
        tone(&mut l, 20.0, -23.0);
        let r = l.readings();
        near(r.momentary, -23.0, 0.1, "M"); near(r.short_term, -23.0, 0.1, "S"); near(r.integrated, -23.0, 0.1, "I");
        let mut l = Loudness::new(SR);
        tone(&mut l, 20.0, -33.0);
        near(l.readings().integrated, -33.0, 0.1, "I at -33");
    }

    #[test]
    fn ebu_3341_case_3_and_4_the_relative_gate() {
        let mut l = Loudness::new(SR);
        tone(&mut l, 10.0, -36.0); tone(&mut l, 60.0, -23.0); tone(&mut l, 10.0, -36.0);
        near(l.readings().integrated, -23.0, 0.1, "case 3");
        let mut l = Loudness::new(SR);
        tone(&mut l, 20.0, -26.0); tone(&mut l, 20.1, -20.0); tone(&mut l, 20.0, -26.0);
        near(l.readings().integrated, -23.0, 0.1, "case 4");
    }

    #[test]
    fn ebu_3341_case_9_short_term_of_alternating_tones() {
        // 1.34 s at -20 dBFS, 1.66 s at -30 dBFS, repeated: S is constant at -23 LUFS once 3 s have passed.
        let mut l = Loudness::new(SR);
        for _ in 0..5 { tone(&mut l, 1.34, -20.0); tone(&mut l, 1.66, -30.0); }
        near(l.readings().short_term, -23.0, 0.1, "S");
    }

    #[test]
    fn ebu_3341_case_12_momentary_of_alternating_tones() {
        let mut l = Loudness::new(SR);
        for _ in 0..25 { tone(&mut l, 0.18, -20.0); tone(&mut l, 0.22, -30.0); }
        near(l.readings().momentary, -23.0, 0.1, "M");
    }

    #[test]
    fn ebu_3341_case_10_and_13_the_maximum_over_bursts() {
        // 400 ms bursts at -23 dBFS at 20 ms offsets: the held momentary maximum is -23 LUFS each time.
        for i in 0..20 {
            let mut l = Loudness::new(SR);
            silence(&mut l, i as f64 * 0.02);
            tone(&mut l, 0.4, -23.0);
            silence(&mut l, 1.0);
            near(l.readings().max_momentary, -23.0, 0.1, "max M");
        }
        for i in [0usize, 7, 19] {
            let mut l = Loudness::new(SR);
            silence(&mut l, i as f64 * 0.15);
            tone(&mut l, 3.0, -23.0);
            silence(&mut l, 1.0);
            near(l.readings().max_short_term, -23.0, 0.1, "max S");
        }
    }

    #[test]
    fn ebu_3342_loudness_range_cases_1_to_4() {
        let run = |levels: &[f64]| -> f32 {
            let mut l = Loudness::new(SR);
            for lv in levels { tone(&mut l, 20.0, *lv); }
            l.readings().range
        };
        near(run(&[-20.0, -30.0]), 10.0, 1.0, "case 1");
        near(run(&[-20.0, -15.0]), 5.0, 1.0, "case 2");
        near(run(&[-40.0, -20.0]), 20.0, 1.0, "case 3");
        near(run(&[-50.0, -35.0, -20.0, -35.0, -50.0]), 15.0, 1.0, "case 4");
    }

    #[test]
    fn true_peak_matches_ebu_3341_cases_15_to_19() {
        let tp = |hz_div: f64, amp_db: f64, phase: f64| -> f32 {
            // The EBU signals are tapered with a 10 ms fade in and out, so the onset adds no overshoot.
            let mut l = Loudness::new(SR);
            let amp = 10f64.powf(amp_db / 20.0);
            let n = (0.2 * SR) as usize;
            let fade = (0.01 * SR) as usize;
            for i in 0..n {
                let edge = i.min(n - 1 - i);
                let w = if edge < fade { 0.5 - 0.5 * (std::f64::consts::PI * edge as f64 / fade as f64).cos() } else { 1.0 };
                let v = (w * amp * (std::f64::consts::TAU * i as f64 / hz_div + phase.to_radians()).sin()) as f32;
                l.process(v, v, true);
            }
            l.readings().true_peak
        };
        // +0.2 / -0.4 dB around the expected level.
        let within = |v: f32, expect: f64, what: &str| assert!(v as f64 >= expect - 0.4 && v as f64 <= expect + 0.2, "{what}: {v} vs {expect}");
        within(tp(4.0, -6.0206, 0.0), -6.0, "case 15");
        within(tp(4.0, -6.0206, 45.0), -6.0, "case 16");
        within(tp(6.0, -6.0206, 60.0), -6.0, "case 17");
        within(tp(8.0, -6.0206, 67.5), -6.0, "case 18");
        within(tp(4.0, 20.0 * 1.41f64.log10(), 45.0), 3.0, "case 19");
    }

    #[test]
    fn true_peak_screen_matches_the_full_fir() {
        // Every frame's four phases in f64, taps in order, from the frames since the last reset.
        fn running_peak(frames: &[[f32; 2]], channels: usize) -> Vec<f64> {
            let mut max = 0f64;
            (0..frames.len()).map(|i| {
                for c in 0..channels {
                    let taps: [f64; 12] = std::array::from_fn(|k| if i + k >= 11 { f64::from(frames[i + k - 11][c]) } else { 0.0 });
                    for p in 0..4 {
                        let mut acc = 0f64;
                        for k in 0..12 { acc += f64::from(TP_FIR[k][p]) * taps[k]; }
                        max = max.max(acc.abs());
                    }
                }
                max
            }).collect()
        }
        // Noise, bursts above full scale, a tone at the peak, silence, NaN and infinity; a reset after 14000 frames.
        let mut s = 7u32;
        let mut noise = move || { s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (s >> 8) as f32 / 8_388_608.0 - 1.0 };
        let frames: Vec<[f32; 2]> = (0..24_000usize).map(|i| {
            let loud = if (i / 3000) % 2 == 1 { 4.0 } else { 0.7 };
            let mut f = [noise() * loud, noise() * loud];
            if (i / 1000) % 7 == 3 { f = [0.0, 0.0]; }
            if (i / 1000) % 7 == 5 { f = [0.99 * (i as f32 * 0.13).sin(), 0.99 * (i as f32 * 0.13).cos()]; }
            if i == 5000 { f[0] = f32::NAN; }
            if i == 9001 { f[1] = f32::NEG_INFINITY; }
            if i == 16_500 { f[0] = f32::NAN; }
            f
        }).collect();
        for stereo in [true, false] {
            let channels = if stereo { 2 } else { 1 };
            for block in [1usize, 7, 48, 513, 2000] {
                let mut l = Loudness::new(SR);
                for seg in [0..14_000, 14_000..frames.len()] {
                    let part = &frames[seg.clone()];
                    let want = running_peak(part, channels);
                    let mut at = 0;
                    while at < part.len() {
                        let end = (at + block).min(part.len());
                        let samples: Vec<f32> = part[at..end].iter().flat_map(|f| f[..channels].iter().copied()).collect();
                        l.process_interleaved(&samples, channels);
                        assert_eq!(l.tp_max.to_bits(), want[end - 1].to_bits(), "block {block}, stereo {stereo}, frame {}", seg.start + end);
                        at = end;
                    }
                    l.reset();
                }
            }
        }
    }

    #[test]
    fn the_sliding_window_follows_its_length() {
        let mut l = Loudness::new(SR);
        l.set_window(10.0);
        tone(&mut l, 10.0, -30.0); tone(&mut l, 5.0, -20.0);
        let r = l.readings();
        // After 5 s at -20 the 10 s window holds half old, half new: mean energy of -30 and -20.
        let expect = 10.0 * ((10f64.powf(-2.0) + 10f64.powf(-3.0)) / 2.0).log10();
        near(r.sliding, expect, 0.15, "10 s window");
        l.set_window(2.0);
        near(l.readings().sliding, -20.0, 0.1, "2 s window");
    }

    #[test]
    fn other_sample_rates_read_the_same_level() {
        for sr in [44_100.0, 88_200.0, 96_000.0] {
            let mut l = Loudness::new(sr);
            tone(&mut l, 12.0, -23.0);
            near(l.readings().integrated, -23.0, 0.15, &format!("I at {sr}"));
        }
    }

    #[test]
    fn mono_is_a_single_channel_and_reset_clears() {
        let mut l = Loudness::new(SR);
        let amp = 10f32.powf(-23.0 / 20.0);
        for i in 0..(SR as usize * 6) { l.process(amp * (std::f32::consts::TAU * 1000.0 * i as f32 / SR as f32).sin(), 0.0, false); }
        near(l.readings().short_term, -26.0, 0.15, "mono reads 3 dB under dual mono");
        l.reset();
        let r = l.readings();
        assert!(r.integrated <= FLOOR && r.true_peak <= FLOOR && r.elapsed == 0.0);
    }
}
