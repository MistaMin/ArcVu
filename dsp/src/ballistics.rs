//! The ballistics of the meter: the per-sample detectors (galvanometer, PPM, EBU, numeric peak and clip holds).

use super::*;

/// The constants of the detectors for one block, computed before its sample loop.
#[derive(Clone, Copy)]
pub(super) struct MeterCoeffs {
    pub(super) channels: usize,
    pub(super) dt: f32,
    release: f32,
    hold_for: f32,
    rms_a: f32,
    ppm_atk: f32,
    ppm_rel: f32,
    ebu_c1: f32,
    ebu_c2: f32,
    ebu_c3: f32,
    ebu_release: f32,
    ebu_slow_c: f32,
    clip_lin: f32,
    numeric_hold_for: f32,
    clip_hold: f32,
    wn_sq: f32,
    damp_wn: f32,
    fall_wn_sq: f32,
    fall_damp_wn: f32,
}

impl Meter {
    /// Time constants, galvanometer model, PPM and EBU coefficients, computed once per block. They are recomputed only
    /// when one of their inputs changes bit for bit.
    pub(super) fn meter_coeffs(&mut self, channels: usize) -> MeterCoeffs {
        let key = [self.sample_rate.to_bits(), self.peak_hold_s.to_bits(), self.rise_ms.to_bits(), self.fall_ms.to_bits(), self.overshoot.to_bits(), self.rms_ms.to_bits(), self.clip_db.to_bits(), self.peak_mode as u32, self.vu_model as u32, self.kind as u32, self.value_hold_s.to_bits(), self.clip_hold_s.to_bits()];
        if let Some((cached_key, c)) = self.meter_cache {
            if cached_key == key { return MeterCoeffs { channels, ..c }; }
        }
        let dt = 1.0 / self.sample_rate;
        let release_seconds = if self.peak_mode == PeakMode::Follow { FOLLOW_RELEASE_SECONDS } else { PEAK_RELEASE_SECONDS };
        // Hold mode never decays the peak: a release of 1 keeps it, since the sample is below it wherever the decay runs.
        let release = if self.peak_mode == PeakMode::Hold { 1.0 } else { (-dt / release_seconds).exp() };
        let configured_hold = if self.peak_hold_s < 0.0 { f32::MAX } else { self.peak_hold_s.max(0.0) };
        let hold_for = match self.peak_mode {
            PeakMode::Follow => 0.0,
            PeakMode::Auto => configured_hold,
            PeakMode::Hold => f32::MAX,
        };
        let (wn, zeta, fall_wn) = match self.vu_model {
            // Models 1 and 2 must also meet IEC 268-17 at their defaults. Model 1 is the standard response.
            1 => (WN, ZETA, WN),
            2 => {
                // Overshoot setting 1.0 gives the standard damping; higher settings overshoot more.
                let wn = 300.0 / self.rise_ms * WN;
                let fall_wn = 300.0 / self.fall_ms * WN;
                let zeta = (ZETA + 0.15 * (1.0 - self.overshoot)).clamp(0.45, 0.95);
                (wn, zeta, fall_wn)
            }
            _ => (WN, ZETA, WN),
        };
        let rms_a = 1.0 - (-1.0 / (self.rms_ms * 0.001 * self.sample_rate)).exp();
        let (ppm_atk, ppm_rel) = ppm_coeff(self.kind, self.sample_rate);
        // EBU (8): three amplitude stages (2.18 ms, 0.44 ms, 0.12 ms) fitted to Tech 3205 Table 2 and the 10 +/-2 ms integration time on the rectified signal.
        // Each stage releases 24 dB in 2.8 s (ITU-R BS.645-2 Table 1).
        let ebu_c1 = 1.0 - (-1.0 / (2.1834e-3 * self.sample_rate)).exp();
        let ebu_c2 = 1.0 - (-1.0 / (0.4374e-3 * self.sample_rate)).exp();
        let ebu_c3 = 1.0 - (-1.0 / (0.1167e-3 * self.sample_rate)).exp();
        let ebu_release = 10f32.powf(-24.0 / 2.8 / 20.0 / self.sample_rate);
        let ebu_slow_c = 1.0 - (-1.0 / (1.15 * self.sample_rate)).exp();
        let clip_lin = 10f32.powf(self.clip_db / 20.0);
        let numeric_hold_for = if self.value_hold_s < 0.0 { 1.0e9 } else { self.value_hold_s.max(0.0) };
        let clip_hold = if self.clip_hold_s < 0.0 { 1.0e9 } else { self.clip_hold_s.max(0.05) };
        // Keep the products in the same order as their former per-sample expressions.
        let wn_sq = wn * wn;
        let damp_wn = 2.0 * zeta * wn;
        let fall_wn_sq = fall_wn * fall_wn;
        let fall_damp_wn = 2.0 * zeta * fall_wn;
        let c = MeterCoeffs { channels, dt, release, hold_for, rms_a, ppm_atk, ppm_rel, ebu_c1, ebu_c2, ebu_c3, ebu_release, ebu_slow_c, clip_lin, numeric_hold_for, clip_hold, wn_sq, damp_wn, fall_wn_sq, fall_damp_wn };
        self.meter_cache = Some((key, c));
        c
    }

    /// The per-sample detector loop over one block, for each channel of every frame.
    pub(super) fn ballistics(&mut self, interleaved: &[f32], channels: usize, c: &MeterCoeffs) {
        // Only VU model 2 can have different rise and fall constants; elsewhere the select would sit on the chain for nothing.
        let split = c.fall_wn_sq != c.wn_sq || c.fall_damp_wn != c.damp_wn;
        match (self.kind == 8, split) {
            (false, false) => self.ballistics_mode::<false, false>(interleaved, channels, c),
            (false, true) => self.ballistics_mode::<false, true>(interleaved, channels, c),
            (true, false) => self.ballistics_mode::<true, false>(interleaved, channels, c),
            (true, true) => self.ballistics_mode::<true, true>(interleaved, channels, c),
        }
    }

    #[inline]
    fn ballistics_mode<const EBU: bool, const SPLIT: bool>(&mut self, interleaved: &[f32], channels: usize, c: &MeterCoeffs) {
        let mut left = self.channels[0];
        let mut overs = self.overs;
        if channels == 1 {
            for &sample in interleaved {
                overs = overs.saturating_add(update::<EBU, SPLIT>(&mut left, sample, c) as u32);
            }
        } else {
            let mut right = self.channels[1];
            for frame in interleaved.chunks_exact(2) {
                let left_over = update::<EBU, SPLIT>(&mut left, frame[0], c);
                let right_over = update::<EBU, SPLIT>(&mut right, frame[1], c);
                overs = overs.saturating_add(left_over as u32 + right_over as u32);
            }
            self.channels[1] = right;
        }
        self.channels[0] = left;
        self.overs = overs;
    }
}

#[inline(always)]
fn update<const EBU: bool, const SPLIT: bool>(state: &mut Channel, sample: f32, c: &MeterCoeffs) -> bool {
    let rectified = sample.abs() * SINE_TO_RMS;
    let falling = SPLIT && rectified < state.x;
    let wn_sq = if falling { c.fall_wn_sq } else { c.wn_sq };
    let damp_wn = if falling { c.fall_damp_wn } else { c.damp_wn };
    let accel = wn_sq * (rectified - state.x) - damp_wn * state.v;
    state.v += accel * c.dt;
    state.x = (state.x + state.v * c.dt).max(1.0e-9);

    let mag = sample.abs().max(1.0e-9);
    if mag >= state.peak {
        state.peak = mag;
        state.hold = c.hold_for;
    } else if state.hold > 0.0 {
        state.hold = (state.hold - c.dt).max(0.0);
    } else {
        state.peak = (state.peak * c.release).max(mag);
    }
    if mag >= state.numeric_peak {
        state.numeric_peak = mag;
        state.numeric_peak_hold_t = c.numeric_hold_for;
    } else if state.numeric_peak_hold_t > 0.0 {
        state.numeric_peak_hold_t = (state.numeric_peak_hold_t - c.dt).max(0.0);
    } else {
        state.numeric_peak = mag;
    }
    let over = if mag > 1.0 {
        state.over_run += 1;
        state.over_run == 3
    } else {
        state.over_run = 0;
        false
    };
    state.rms += c.rms_a * (sample * sample - state.rms);
    state.rms = state.rms.max(1.0e-16);
    if EBU {
        // EBU type IIb: two power stages (9.0 ms, then 0.4 ms) fitted to Tech 3205 Table 2.
        let level = sample.abs();
        if level > state.ppm_slow { state.ppm_slow += c.ebu_c1 * (level - state.ppm_slow); } else { state.ppm_slow *= c.ebu_release; }
        if state.ppm_slow > state.ppm_fast { state.ppm_fast += c.ebu_c2 * (state.ppm_slow - state.ppm_fast); } else { state.ppm_fast *= c.ebu_release; }
        if state.ppm_fast > state.ppm_third { state.ppm_third += c.ebu_c3 * (state.ppm_fast - state.ppm_third); } else { state.ppm_third *= c.ebu_release; }
        state.ppm = state.ppm_third.max(1.0e-9);
        // Slow mode (Tech 3205-E Fig. 2): one-pole of 1.15 s on the amplitude, read only when slow_mode is set.
        state.ppm_slow_out += c.ebu_slow_c * (state.ppm - state.ppm_slow_out);
    } else {
        let coeff = if mag > state.ppm { c.ppm_atk } else { c.ppm_rel };
        state.ppm += coeff * (mag - state.ppm);
        state.ppm = state.ppm.max(1.0e-9);
    }
    if mag >= c.clip_lin { state.clip_t = c.clip_hold; }
    else { state.clip_t = (state.clip_t - c.dt).max(0.0); }
    over
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scalar detector loop this file replaced: the reference the new loop must match bit for bit.
    fn reference(m: &mut Meter, interleaved: &[f32], channels: usize, c: &MeterCoeffs) {
        // The VU and EBU slow constants as the scalar code formed them, so the reference does not depend on the precomputed products.
        let (wn, zeta, fall_wn) = match m.vu_model {
            1 => (WN, ZETA, WN),
            2 => (300.0 / m.rise_ms * WN, (ZETA + 0.15 * (1.0 - m.overshoot)).clamp(0.45, 0.95), 300.0 / m.fall_ms * WN),
            _ => (WN, ZETA, WN),
        };
        let ebu_slow_c = 1.0 - (-1.0 / (1.15 * m.sample_rate)).exp();
        let &MeterCoeffs { dt, release, hold_for, rms_a, ppm_atk, ppm_rel, ebu_c1, ebu_c2, ebu_c3, ebu_release, clip_lin, .. } = c;
        let frames = interleaved.len() / channels;
        for frame in 0..frames {
            for ch in 0..channels {
                let sample = interleaved[frame * channels + ch];
                let rectified = sample.abs() * SINE_TO_RMS;
                let state = &mut m.channels[ch];
                let wn_now = if rectified < state.x { fall_wn } else { wn };
                let accel = wn_now * wn_now * (rectified - state.x) - (2.0 * zeta * wn_now) * state.v;
                state.v += accel * dt;
                state.x = (state.x + state.v * dt).max(1.0e-9);

                let mag = sample.abs().max(1.0e-9);
                if mag >= state.peak {
                    state.peak = mag;
                    state.hold = hold_for;
                } else if state.hold > 0.0 {
                    state.hold = (state.hold - dt).max(0.0);
                } else if m.peak_mode != PeakMode::Hold {
                    state.peak = (state.peak * release).max(mag);
                }
                if mag >= state.numeric_peak {
                    state.numeric_peak = mag;
                    state.numeric_peak_hold_t = if m.value_hold_s < 0.0 { 1.0e9 } else { m.value_hold_s.max(0.0) };
                } else if state.numeric_peak_hold_t > 0.0 {
                    state.numeric_peak_hold_t = (state.numeric_peak_hold_t - dt).max(0.0);
                } else {
                    state.numeric_peak = mag;
                }
                if mag > 1.0 {
                    state.over_run += 1;
                    if state.over_run == 3 { m.overs = m.overs.saturating_add(1); }
                } else {
                    state.over_run = 0;
                }
                state.rms += rms_a * (sample * sample - state.rms);
                state.rms = state.rms.max(1.0e-16);
                if m.kind == 8 {
                    let level = sample.abs();
                    if level > state.ppm_slow { state.ppm_slow += ebu_c1 * (level - state.ppm_slow); } else { state.ppm_slow *= ebu_release; }
                    if state.ppm_slow > state.ppm_fast { state.ppm_fast += ebu_c2 * (state.ppm_slow - state.ppm_fast); } else { state.ppm_fast *= ebu_release; }
                    if state.ppm_fast > state.ppm_third { state.ppm_third += ebu_c3 * (state.ppm_fast - state.ppm_third); } else { state.ppm_third *= ebu_release; }
                    state.ppm = state.ppm_third.max(1.0e-9);
                    state.ppm_slow_out += ebu_slow_c * (state.ppm - state.ppm_slow_out);
                } else {
                    let coeff = if mag > state.ppm { ppm_atk } else { ppm_rel };
                    state.ppm += coeff * (mag - state.ppm);
                    state.ppm = state.ppm.max(1.0e-9);
                }
                let clip_hold = if m.clip_hold_s < 0.0 { 1.0e9 } else { m.clip_hold_s.max(0.05) };
                if mag >= clip_lin { state.clip_t = clip_hold; } else { state.clip_t = (state.clip_t - dt).max(0.0); }
            }
        }
    }

    fn same(p: f32, q: f32) -> bool {
        p.to_bits() == q.to_bits() || (p.is_nan() && q.is_nan())
    }

    #[test]
    fn matches_the_scalar_reference_bit_for_bit() {
        // Random settings, block sizes and settings changed between blocks. A fresh pair every 10 blocks, so no fault hides
        // behind an earlier NaN: every second pair also gets NaN and infinity, and all pairs get exact 1.0 and clip-level samples.
        let mut seed = 0x2545_F491u32;
        let mut next = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        let (mut a, mut b) = (Meter::new(48_000.0), Meter::new(48_000.0));
        for block in 0..400 {
            if block % 10 == 0 {
                a = Meter::new(48_000.0);
                b = Meter::new(48_000.0);
            }
            let poisoned = (block / 10) % 2 == 1;
            let channels = 1 + next(2) as usize;
            let frames = 1 + next(700) as usize;
            let kind = next(9) as i32;
            let mode = next(3) as i32;
            let vu_model = next(3) as i32;
            let rise = 50.0 + next(900) as f32;
            let fall = 50.0 + next(1500) as f32;
            let overshoot = 0.2 + next(70) as f32 / 10.0;
            let value_hold = if next(4) == 0 { -1.0 } else { next(10) as f32 };
            let clip_hold = if next(4) == 0 { -1.0 } else { next(3) as f32 };
            let peak_hold = if next(4) == 0 { -1.0 } else { next(6) as f32 };
            let clip_db = -(next(12) as f32);
            for m in [&mut a, &mut b] {
                m.kind = kind;
                m.set_peak_mode(mode);
                m.vu_model = vu_model;
                m.rise_ms = rise;
                m.fall_ms = fall;
                m.overshoot = overshoot;
                m.value_hold_s = value_hold;
                m.clip_hold_s = clip_hold;
                m.peak_hold_s = peak_hold;
                m.clip_db = clip_db;
            }
            let c = a.meter_coeffs(channels);
            let input: Vec<f32> = (0..frames * channels)
                .map(|i| match next(60) {
                    0 if poisoned => f32::NAN,
                    1 if poisoned => f32::INFINITY,
                    2 if poisoned => f32::NEG_INFINITY,
                    3..=9 => 1.1 + 0.4 * ((i + block) % 7) as f32 / 7.0,
                    10..=12 => 1.0,
                    13..=15 => c.clip_lin,
                    _ => 0.9 * ((i as f32) * 0.37 + block as f32).sin(),
                })
                .collect();
            a.ballistics(&input, channels, &c);
            reference(&mut b, &input, channels, &c);
            assert_eq!(a.overs, b.overs, "block {block}: overs");
            for (x, y) in a.channels.iter().zip(&b.channels) {
                let pairs = [(x.x, y.x), (x.v, y.v), (x.peak, y.peak), (x.hold, y.hold), (x.numeric_peak, y.numeric_peak), (x.numeric_peak_hold_t, y.numeric_peak_hold_t), (x.rms, y.rms), (x.ppm, y.ppm), (x.ppm_slow, y.ppm_slow), (x.ppm_fast, y.ppm_fast), (x.ppm_third, y.ppm_third), (x.ppm_slow_out, y.ppm_slow_out), (x.clip_t, y.clip_t)];
                for (p, q) in pairs {
                    assert!(same(p, q), "block {block} kind {kind} mode {mode} model {vu_model}: {p} vs {q}");
                }
                assert_eq!(x.over_run, y.over_run, "block {block}: over run");
            }
        }
    }

    fn bits(c: &MeterCoeffs) -> [u32; 19] {
        [c.channels as u32, c.dt.to_bits(), c.release.to_bits(), c.hold_for.to_bits(), c.rms_a.to_bits(), c.ppm_atk.to_bits(), c.ppm_rel.to_bits(), c.ebu_c1.to_bits(), c.ebu_c2.to_bits(), c.ebu_c3.to_bits(), c.ebu_release.to_bits(), c.ebu_slow_c.to_bits(), c.clip_lin.to_bits(), c.numeric_hold_for.to_bits(), c.clip_hold.to_bits(), c.wn_sq.to_bits(), c.damp_wn.to_bits(), c.fall_wn_sq.to_bits(), c.fall_damp_wn.to_bits()]
    }

    /// Moves input `i` of the meter_coeffs cache key to a new value (`alt`) or back to the base value.
    fn set_input(m: &mut Meter, i: usize, alt: bool) {
        match i {
            0 => m.sample_rate = if alt { 44_100.0 } else { 48_000.0 },
            1 => m.peak_hold_s = if alt { 1.5 } else { 3.0 },
            2 => m.rise_ms = if alt { 120.0 } else { 300.0 },
            3 => m.fall_ms = if alt { 90.0 } else { 300.0 },
            4 => m.overshoot = if alt { 2.0 } else { 1.0 },
            5 => m.rms_ms = if alt { 600.0 } else { 300.0 },
            6 => m.clip_db = if alt { -3.0 } else { 0.0 },
            7 => m.peak_mode = if alt { PeakMode::Hold } else { PeakMode::Auto },
            8 => m.vu_model = if alt { 2 } else { 0 },
            9 => m.kind = if alt { 8 } else { 0 },
            10 => m.value_hold_s = if alt { 1.5 } else { 5.0 },
            _ => m.clip_hold_s = if alt { 0.5 } else { 2.0 },
        }
    }

    /// Every input changes in turn, and back again, so each change is seen by the cache.
    #[test]
    fn cached_meter_coeffs_match_a_fresh_meter() {
        let mut m = Meter::new(48_000.0);
        for i in 0..12 {
            for alt in [true, false] {
                set_input(&mut m, i, alt);
                let mut fresh = Meter::new(48_000.0);
                fresh.sample_rate = m.sample_rate;
                fresh.peak_hold_s = m.peak_hold_s;
                fresh.rise_ms = m.rise_ms;
                fresh.fall_ms = m.fall_ms;
                fresh.overshoot = m.overshoot;
                fresh.rms_ms = m.rms_ms;
                fresh.clip_db = m.clip_db;
                fresh.peak_mode = m.peak_mode;
                fresh.vu_model = m.vu_model;
                fresh.kind = m.kind;
                fresh.value_hold_s = m.value_hold_s;
                fresh.clip_hold_s = m.clip_hold_s;
                assert_eq!(bits(&m.meter_coeffs(2)), bits(&fresh.meter_coeffs(2)), "input {i} alt {alt}");
            }
        }
    }
}
