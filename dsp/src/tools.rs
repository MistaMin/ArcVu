//! The tools of the meter (trims, filters, mono maker, dynamic filter, correlation, monitor, output).
//! Each stage runs over the whole block, in the order the old per-frame loop ran them.

use super::*;

/// Gains and one-pole coefficients that stay the same for a whole block.
#[derive(Clone, Copy)]
pub(super) struct ToolCoeffs {
    gl: f32,
    gr: f32,
    gm: f32,
    gs: f32,
    hp_c: f32,
    lp_c: f32,
    mono_c: f32,
    dyn_c: f32,
    bpf_narrow: (f32, f32),
    bpf_wide: (f32, f32),
}

impl Meter {
    /// Gains and filter coefficients, computed once per block before its stages run. They are recomputed only when
    /// one of their inputs changes bit for bit.
    pub(super) fn tool_coeffs(&mut self) -> ToolCoeffs {
        let key = [self.trim[0], self.trim[1], self.trim[2], self.trim[3], self.hpf_hz, self.lpf_hz, self.mono_hz, self.dyn_hz, self.sample_rate].map(f32::to_bits);
        if let Some((cached_key, c)) = self.tool_cache {
            if cached_key == key { return c; }
        }
        let sr = self.sample_rate;
        let c = ToolCoeffs {
            gl: db_lin(self.trim[0]),
            gr: db_lin(self.trim[1]),
            gm: db_lin(self.trim[2]),
            gs: db_lin(self.trim[3]),
            hp_c: one_pole_coeff(self.hpf_hz, sr),
            lp_c: one_pole_coeff(self.lpf_hz, sr),
            mono_c: one_pole_coeff(self.mono_hz, sr),
            dyn_c: one_pole_coeff(self.dyn_hz, sr),
            // Band-pass edges: narrow uses two poles at /1.5 and x1.5, wide uses one pole at /4 and x4.
            bpf_narrow: (one_pole_coeff(self.dyn_hz / 1.5, sr), one_pole_coeff(self.dyn_hz * 1.5, sr)),
            bpf_wide: (one_pole_coeff(self.dyn_hz / 4.0, sr), one_pole_coeff(self.dyn_hz * 4.0, sr)),
        };
        self.tool_cache = Some((key, c));
        c
    }

    /// Two working values per frame; a mono input, or force_mono, gives the right channel the left value.
    pub(super) fn load(&mut self, interleaved: &[f32], channels: usize) {
        self.work.clear();
        if channels == 1 || self.force_mono {
            if channels == 1 {
                self.work.extend(interleaved.iter().map(|&l| [l, l]));
            } else {
                self.work.extend(interleaved.chunks_exact(2).map(|f| [f[0], f[0]]));
            }
        } else {
            self.work.extend(interleaved.chunks_exact(2).map(|f| [f[0], f[1]]));
        }
    }

    /// Mid/side or left/right gains, polarity and mutes; the trimmed values go to scratch and back to the working pairs.
    pub(super) fn trims(&mut self, c: &ToolCoeffs, channels: usize) {
        let frames = self.work.len();
        let pol_l = if self.polarity[0] { -1.0 } else { 1.0 };
        let pol_r = if self.polarity[1] { -1.0 } else { 1.0 };
        let mute_l = self.mute[0];
        let mute_r = self.mute[1];
        if self.mid_side && channels > 1 {
            let gm = c.gm * pol_l;
            let gs = c.gs * pol_r;
            self.scratch.resize(frames * 2, 0.0);
            for (pair, out) in self.work.iter_mut().zip(self.scratch.chunks_exact_mut(2)) {
                let (l, r) = (pair[0], pair[1]);
                let m = 0.5 * (l + r) * gm;
                let s = 0.5 * (l - r) * gs;
                let m = if mute_l { 0.0 } else { m };
                let s = if mute_r { 0.0 } else { s };
                out[0] = m;
                out[1] = s;
                *pair = [m + s, m - s];
            }
        } else {
            let gl = c.gl * pol_l;
            let gr = c.gr * pol_r;
            if channels > 1 {
                self.scratch.resize(frames * 2, 0.0);
                for (pair, out) in self.work.iter_mut().zip(self.scratch.chunks_exact_mut(2)) {
                    let mut l = pair[0] * gl;
                    let mut r = pair[1] * gr;
                    if mute_l { l = 0.0; }
                    if mute_r { r = 0.0; }
                    out[0] = l;
                    out[1] = r;
                    *pair = [l, r];
                }
            } else {
                self.scratch.resize(frames, 0.0);
                for (pair, out) in self.work.iter_mut().zip(self.scratch.iter_mut()) {
                    let mut l = pair[0] * gl;
                    let mut r = pair[1] * gr;
                    if mute_l { l = 0.0; }
                    if mute_r { r = 0.0; }
                    *out = l;
                    *pair = [l, r];
                }
            }
        }
    }

    /// High-pass and low-pass cascades on both working channels; the right one also runs for a mono input.
    pub(super) fn filters(&mut self, c: &ToolCoeffs) {
        // Left and right run side by side in one two-lane loop per pole; high-pass and low-pass share one
        // pass over the block and the state stays in locals. Pole counts are chosen once per block.
        fn lanes<const H: usize, const L: usize>(work: &mut [[f32; 2]], hs: &mut [[f32; 2]; 4], ls: &mut [[f32; 2]; 4], hc: f32, lc: f32) {
            for pair in work.iter_mut() {
                let mut x = *pair;
                for i in 0..H {
                    let s = hs[i];
                    let d = [x[0] - s[0], x[1] - s[1]];
                    let ns = [s[0] + hc * d[0], s[1] + hc * d[1]];
                    hs[i] = ns;
                    x = [x[0] - ns[0], x[1] - ns[1]];
                }
                for i in 0..L {
                    let s = ls[i];
                    let d = [x[0] - s[0], x[1] - s[1]];
                    let ns = [s[0] + lc * d[0], s[1] + lc * d[1]];
                    ls[i] = ns;
                    x = ns;
                }
                *pair = x;
            }
        }
        fn by_lp<const H: usize>(work: &mut [[f32; 2]], hs: &mut [[f32; 2]; 4], ls: &mut [[f32; 2]; 4], hc: f32, lc: f32, lp: usize) {
            match lp {
                0 => lanes::<H, 0>(work, hs, ls, hc, lc),
                1 => lanes::<H, 1>(work, hs, ls, hc, lc),
                2 => lanes::<H, 2>(work, hs, ls, hc, lc),
                3 => lanes::<H, 3>(work, hs, ls, hc, lc),
                _ => lanes::<H, 4>(work, hs, ls, hc, lc),
            }
        }
        let hp = self.hpf_poles.clamp(0, 4) as usize;
        let lp = self.lpf_poles.clamp(0, 4) as usize;
        if hp == 0 && lp == 0 { return; }
        let mut hs = [[0.0f32; 2]; 4];
        let mut ls = [[0.0f32; 2]; 4];
        for i in 0..4 {
            hs[i] = [self.channels[0].hp[i], self.channels[1].hp[i]];
            ls[i] = [self.channels[0].lp[i], self.channels[1].lp[i]];
        }
        let (work, hc, lc) = (&mut self.work, c.hp_c, c.lp_c);
        match hp {
            0 => by_lp::<0>(work, &mut hs, &mut ls, hc, lc, lp),
            1 => by_lp::<1>(work, &mut hs, &mut ls, hc, lc, lp),
            2 => by_lp::<2>(work, &mut hs, &mut ls, hc, lc, lp),
            3 => by_lp::<3>(work, &mut hs, &mut ls, hc, lc, lp),
            _ => by_lp::<4>(work, &mut hs, &mut ls, hc, lc, lp),
        }
        for i in 0..4 {
            self.channels[0].hp[i] = hs[i][0];
            self.channels[1].hp[i] = hs[i][1];
            self.channels[0].lp[i] = ls[i][0];
            self.channels[1].lp[i] = ls[i][1];
        }
    }

    /// Mono maker: the side signal below the mono frequency is scaled by the mono amount, in stereo only.
    pub(super) fn mono_maker(&mut self, c: &ToolCoeffs, channels: usize) {
        if self.mono_amt > 0.0 && channels > 1 {
            let mut state = self.mono_lp[0];
            let amt1 = 1.0 - self.mono_amt;
            for pair in self.work.iter_mut() {
                let mid = 0.5 * (pair[0] + pair[1]);
                let side = 0.5 * (pair[0] - pair[1]);
                state += c.mono_c * (side - state);
                let low = state;
                let high = side - low;
                let side = high + low * amt1;
                *pair = [mid + side, mid - side];
            }
            self.mono_lp[0] = state;
        }
    }

    /// Dynamic filter: its band or slope ducks the signal by its level, or passes only itself when listening.
    pub(super) fn dynamics(&mut self, c: &ToolCoeffs) {
        if !(self.dyn_on && self.dyn_depth > 0.0 && self.dyn_type > 0) { return; }
        // Left and right run side by side; pole counts and listen are chosen once per block, state stays in locals.
        fn lanes<const H: usize, const L: usize, const LISTEN: bool>(
            work: &mut [[f32; 2]], mem: &mut [[f32; 4]; 4], env: &mut f32,
            hc: f32, lc: f32, dyn_c: f32, depth: f32,
        ) {
            let mut hs = [[mem[0][0], mem[1][0]], [mem[0][1], mem[1][1]]];
            let mut ls = [[mem[2][0], mem[3][0]], [mem[2][1], mem[3][1]]];
            let mut e = *env;
            macro_rules! step {
                ($pair:expr) => {{
                    let pair = $pair;
                    let mut x = *pair;
                    for i in 0..H {
                        let s = hs[i];
                        let d = [x[0] - s[0], x[1] - s[1]];
                        let ns = [s[0] + hc * d[0], s[1] + hc * d[1]];
                        hs[i] = ns;
                        x = [x[0] - ns[0], x[1] - ns[1]];
                    }
                    for i in 0..L {
                        let s = ls[i];
                        let d = [x[0] - s[0], x[1] - s[1]];
                        let ns = [s[0] + lc * d[0], s[1] + lc * d[1]];
                        ls[i] = ns;
                        x = ns;
                    }
                    let (bl, br) = (x[0], x[1]);
                    e += dyn_c * (0.5 * (bl.abs() + br.abs()) - e);
                    let g = 1.0 - (e * 6.0).clamp(0.0, 1.0) * depth;
                    if LISTEN { *pair = [bl, br]; }
                    else {
                        // When both operands are NaN, x86 keeps the first one's bits, so a NaN filter output must win here.
                        let (mut l, mut r) = (pair[0], pair[1]);
                        let pl = if bl.is_nan() { bl } else { bl * g };
                        let pr = if br.is_nan() { br } else { br * g };
                        l = (l - bl) + pl;
                        r = (r - br) + pr;
                        *pair = [l, r];
                    }
                }};
            }
            // Four-frame chunks measured 0.84% faster on dsp/all than one plain loop; the recurrence latency stays.
            let mut chunks = work.chunks_exact_mut(4);
            for chunk in &mut chunks {
                for pair in chunk.iter_mut() { step!(pair); }
            }
            for pair in chunks.into_remainder().iter_mut() { step!(pair); }
            mem[0][0] = hs[0][0]; mem[1][0] = hs[0][1];
            mem[0][1] = hs[1][0]; mem[1][1] = hs[1][1];
            mem[2][0] = ls[0][0]; mem[3][0] = ls[0][1];
            mem[2][1] = ls[1][0]; mem[3][1] = ls[1][1];
            *env = e;
        }
        fn run<const H: usize, const L: usize>(
            work: &mut [[f32; 2]], mem: &mut [[f32; 4]; 4], env: &mut f32,
            hc: f32, lc: f32, dyn_c: f32, depth: f32, listen: bool,
        ) {
            if listen { lanes::<H, L, true>(work, mem, env, hc, lc, dyn_c, depth); }
            else { lanes::<H, L, false>(work, mem, env, hc, lc, dyn_c, depth); }
        }
        let (hc, lc, hp, lp) = match self.dyn_type {
            1 => (c.dyn_c, 0.0, 2, 0),
            2 => (0.0, c.dyn_c, 0, 2),
            3 => (c.bpf_narrow.0, c.bpf_narrow.1, 2, 2),
            _ => (c.bpf_wide.0, c.bpf_wide.1, 1, 1),
        };
        let (dyn_c, depth, listen) = (c.dyn_c, self.dyn_depth, self.dyn_listen);
        let (work, mem, env) = (&mut self.work, &mut self.dyn_mem, &mut self.dyn_env);
        match (hp, lp) {
            (2, 0) => run::<2, 0>(work, mem, env, hc, lc, dyn_c, depth, listen),
            (0, 2) => run::<0, 2>(work, mem, env, hc, lc, dyn_c, depth, listen),
            (2, 2) => run::<2, 2>(work, mem, env, hc, lc, dyn_c, depth, listen),
            _ => run::<1, 1>(work, mem, env, hc, lc, dyn_c, depth, listen),
        }
    }

    /// Correlation of the two working channels: decaying sums, then the phase reading of the last frame.
    pub(super) fn correlate(&mut self) {
        for pair in self.work.iter() {
            let (l, r) = (pair[0], pair[1]);
            self.corr_xx = self.corr_xx * 0.9995 + l * l;
            self.corr_yy = self.corr_yy * 0.9995 + r * r;
            self.corr_xy = self.corr_xy * 0.9995 + l * r;
            let denom = (self.corr_xx * self.corr_yy).sqrt().max(1.0e-12);
            self.correlation = extra::correlation_db(self.corr_xy / denom);
        }
    }

    /// Monitor choice: left, right, one side only, mid, or side.
    pub(super) fn monitor_select(&mut self) {
        match self.monitor {
            1 => {
                for pair in self.work.iter_mut() {
                    *pair = [pair[1], pair[0]];
                }
            }
            2 => {
                if self.in_place {
                    for pair in self.work.iter_mut() {
                        pair[1] = 0.0;
                    }
                } else {
                    for pair in self.work.iter_mut() {
                        pair[1] = pair[0];
                    }
                }
            }
            3 => {
                if self.in_place {
                    for pair in self.work.iter_mut() {
                        pair[0] = 0.0;
                    }
                } else {
                    for pair in self.work.iter_mut() {
                        pair[0] = pair[1];
                    }
                }
            }
            4 => {
                for pair in self.work.iter_mut() {
                    let m = 0.5 * (pair[0] + pair[1]);
                    *pair = [m, m];
                }
            }
            5 => {
                for pair in self.work.iter_mut() {
                    let s = 0.5 * (pair[0] - pair[1]);
                    *pair = [s, -s];
                }
            }
            _ => {}
        }
    }

    /// Writes the working pairs to the output: one value per frame for mono, two for stereo.
    pub(super) fn store(&self, interleaved: &mut [f32], channels: usize) {
        if channels > 1 {
            for (pair, frame) in self.work.iter().zip(interleaved.chunks_exact_mut(2)) {
                frame[0] = pair[0];
                frame[1] = pair[1];
            }
        } else {
            for (pair, out) in self.work.iter().zip(interleaved.iter_mut()) {
                *out = pair[0];
            }
        }
    }

    /// Bounce log: measures the output and writes one row per second, while the log is on.
    pub(super) fn bounce_block(&mut self, interleaved: &[f32], channels: usize) {
        // The log is of what the plug-in outputs, so it measures after the trims, filters and monitor choice.
        let sr = self.sample_rate as f64;
        let frames = interleaved.len() / channels;
        let mut done = 0;
        while done < frames {
            if self.bounce_rows.len() == BOUNCE_ROWS || !(sr > 0.0) {
                self.bounce.process_interleaved(&interleaved[done * channels..], channels);
                self.bounce_frames += (frames - done) as u64;
                break;
            }
            let current = self.bounce_frames;
            let second = (current as f64 / sr).floor();
            let is_row_frame = |frame: u64| (frame as f64 / sr).floor() > ((frame - 1) as f64 / sr).floor();
            let mut next = ((second + 1.0) * sr).ceil() as u64;
            while next <= current || !is_row_frame(next) { next += 1; }
            while next > current + 1 && is_row_frame(next - 1) { next -= 1; }
            let take = ((next - current) as usize).min(frames - done);
            self.bounce.process_interleaved(&interleaved[done * channels..(done + take) * channels], channels);
            self.bounce_frames += take as u64;
            done += take;
            if self.bounce_frames == next {
                let r = self.bounce.readings();
                self.bounce_rows.push([(self.bounce_frames as f64 / sr) as f32, r.momentary, r.short_term, r.integrated, r.true_peak]);
            }
        }
    }

    /// Single meter: the left scratch value of each pair becomes the mean of both channels.
    pub(super) fn sum_single(&mut self) {
        let pairs = self.scratch.len() / 2;
        for i in 0..pairs {
            let other = self.scratch[i * 2 + 1];
            let mid = 0.5 * (self.scratch[i * 2] + other);
            self.scratch[i * 2] = mid;
            self.scratch[i * 2 + 1] = other;
        }
    }

    /// Weighting filters on the scratch values, one filter chain per channel.
    pub(super) fn weigh(&mut self, channels: usize) {
        for (index, sample) in self.scratch.iter_mut().enumerate() {
            let channel = if channels > 1 { index % channels } else { 0 };
            let mut weighted = *sample;
            for section in self.weight_filters[channel].iter_mut().take(self.weight_filter_count) {
                weighted = section.process(weighted);
            }
            *sample = weighted * self.weight_gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(c: &ToolCoeffs) -> [u32; 12] {
        [c.gl, c.gr, c.gm, c.gs, c.hp_c, c.lp_c, c.mono_c, c.dyn_c, c.bpf_narrow.0, c.bpf_narrow.1, c.bpf_wide.0, c.bpf_wide.1].map(f32::to_bits)
    }

    /// Moves input `i` of the tool_coeffs cache key to a new value (`alt`) or back to the base value.
    fn set_input(m: &mut Meter, i: usize, alt: bool) {
        match i {
            0 => m.trim[0] = if alt { 2.5 } else { 0.0 },
            1 => m.trim[1] = if alt { -1.5 } else { 0.0 },
            2 => m.trim[2] = if alt { 3.0 } else { 0.0 },
            3 => m.trim[3] = if alt { -6.0 } else { 0.0 },
            4 => m.hpf_hz = if alt { 40.0 } else { 80.0 },
            5 => m.lpf_hz = if alt { 8000.0 } else { 16000.0 },
            6 => m.mono_hz = if alt { 60.0 } else { 120.0 },
            7 => m.dyn_hz = if alt { 2000.0 } else { 4000.0 },
            _ => m.sample_rate = if alt { 44_100.0 } else { 48_000.0 },
        }
    }

    /// Every input changes in turn, and back again, so each change is seen by the cache.
    #[test]
    fn cached_tool_coeffs_match_a_fresh_meter() {
        let mut m = Meter::new(48_000.0);
        for i in 0..9 {
            for alt in [true, false] {
                set_input(&mut m, i, alt);
                let mut fresh = Meter::new(48_000.0);
                fresh.trim = m.trim;
                fresh.hpf_hz = m.hpf_hz;
                fresh.lpf_hz = m.lpf_hz;
                fresh.mono_hz = m.mono_hz;
                fresh.dyn_hz = m.dyn_hz;
                fresh.sample_rate = m.sample_rate;
                assert_eq!(bits(&m.tool_coeffs()), bits(&fresh.tool_coeffs()), "input {i} alt {alt}");
            }
        }
    }
}
