//! BC7 block encoder using the single-subset modes, ported from LiveryKit's `Bc7Encoder.cs`:
//! * mode 6: RGBA on one line, 16 steps, 7-bit + p-bit endpoints (best for most content)
//! * mode 5: RGB (4 steps, 7-bit) and alpha (4 steps, 8-bit) fitted separately
//! * mode 4: RGB and alpha separately, 8 steps for one of them (like DXT5's alpha)
//!
//! Each block keeps whichever mode decodes closest to the source.

const W2: [i32; 4] = [0, 21, 43, 64];
const W3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const W4: [i32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

/// For each interpolation position 0..=64, the nearest palette step.
const fn nearest<const N: usize>(w: [i32; N]) -> [u8; 65] {
    let mut t = [0u8; 65];
    let mut v = 0;
    while v <= 64 {
        let (mut best, mut k) = (0, 1);
        while k < N {
            if (w[k] - v).abs() < (w[best] - v).abs() {
                best = k;
            }
            k += 1;
        }
        t[v as usize] = best as u8;
        v += 1;
    }
    t
}

const N2: [u8; 65] = nearest(W2);
const N3: [u8; 65] = nearest(W3);
const N4: [u8; 65] = nearest(W4);

/// Encode one 4x4 block of RGBA8 (row-major, 64 bytes) to 16 BC7 bytes.
pub(crate) fn encode_block(rgba: &[u8; 64]) -> [u8; 16] {
    let mut e = Enc { px: [0; 64], e0: [0.0; 4], e1: [0.0; 4], d0: [0; 4], d1: [0; 4] };
    for (d, &s) in e.px.iter_mut().zip(rgba) {
        *d = s as i32;
    }
    let opaque = (0..16).all(|i| rgba[i * 4 + 3] == 255);
    let (mut out, mut best) = e.mode6(opaque);
    if opaque || best == 0 {
        return out;
    }
    // Transparency that doesn't follow the colour: try the modes that fit alpha on its own.
    for variant in 0..3 {
        if best == 0 {
            break;
        }
        let trial = if variant == 0 { e.split(5, 0) } else { e.split(4, variant - 1) };
        let err = e.block_error(&trial);
        if err < best {
            best = err;
            out = trial;
        }
    }
    out
}

struct Enc {
    px: [i32; 64],
    /// Fitted (unquantised) endpoints.
    e0: [f64; 4],
    e1: [f64; 4],
    /// Decoded (quantised, expanded) endpoints used for index assignment.
    d0: [i32; 4],
    d1: [i32; 4],
}

impl Enc {
    fn block_error(&self, block: &[u8; 16]) -> i64 {
        let mut dec = [0u8; 64];
        bcdec_rs::bc7(block, &mut dec, 16);
        dec.iter().zip(&self.px).map(|(&d, &p)| ((d as i32 - p) as i64).pow(2)).sum()
    }

    fn mode6(&mut self, opaque: bool) -> ([u8; 16], i64) {
        self.fit_line(4);
        let mut best_err = i64::MAX;
        let (mut bp0, mut bp1) = (1, 1);
        let (mut bq0, mut bq1) = ([0i32; 4], [0i32; 4]);
        let mut best_idx = [0usize; 16];
        for iter in 0..4 {
            let mut improved = false;
            for p0 in (opaque as i32)..2 {
                for p1 in (opaque as i32)..2 {
                    let (mut q0, mut q1) = ([0i32; 4], [0i32; 4]);
                    for c in 0..4 {
                        q0[c] = quant_p(self.e0[c], p0);
                        self.d0[c] = (q0[c] << 1) | p0;
                        q1[c] = quant_p(self.e1[c], p1);
                        self.d1[c] = (q1[c] << 1) | p1;
                    }
                    let (err, idx) = self.assign(4, &W4, &N4);
                    if err < best_err {
                        (best_err, bp0, bp1, bq0, bq1, best_idx) = (err, p0, p1, q0, q1, idx);
                        improved = true;
                    }
                }
            }
            if best_err == 0 || (!improved && iter > 0) || !self.refit(&best_idx, &W4, 4) {
                break;
            }
        }
        // The anchor (pixel 0) index must have its top bit clear.
        if best_idx[0] >= 8 {
            std::mem::swap(&mut bq0, &mut bq1);
            std::mem::swap(&mut bp0, &mut bp1);
            best_idx.iter_mut().for_each(|i| *i = 15 - *i);
        }
        let mut w = BitWriter::default();
        w.write(1 << 6, 7);
        for c in 0..4 {
            w.write(bq0[c], 7);
            w.write(bq1[c], 7);
        }
        w.write(bp0, 1);
        w.write(bp1, 1);
        w.write(best_idx[0] as i32, 3);
        best_idx[1..].iter().for_each(|&i| w.write(i as i32, 4));
        (w.finish(), best_err)
    }

    /// Mode 5: colour 7-bit / 4 steps, alpha 8-bit / 4 steps.
    /// Mode 4: colour 5-bit, alpha 6-bit; `idx_mode` 0 = colour 4 steps + alpha 8 steps,
    /// 1 = colour 8 steps + alpha 4 steps.
    fn split(&mut self, mode: i32, idx_mode: i32) -> [u8; 16] {
        let color_bits = if mode == 4 { 5 } else { 7 };
        let alpha_bits = if mode == 4 { 6 } else { 8 };
        let color_wide = mode == 4 && idx_mode == 1;
        let alpha_wide = mode == 4 && idx_mode == 0;
        let (cw, cn): (&[i32], &[u8; 65]) = if color_wide { (&W3, &N3) } else { (&W2, &N2) };
        let aw: &[i32] = if alpha_wide { &W3 } else { &W2 };

        self.fit_line(3);
        let mut best_err = i64::MAX;
        let (mut bq0, mut bq1) = ([0i32; 4], [0i32; 4]);
        let mut best_idx = [0usize; 16];
        for _ in 0..4 {
            let (mut q0, mut q1) = ([0i32; 4], [0i32; 4]);
            for c in 0..3 {
                q0[c] = quant(self.e0[c], color_bits);
                self.d0[c] = expand(q0[c], color_bits);
                q1[c] = quant(self.e1[c], color_bits);
                self.d1[c] = expand(q1[c], color_bits);
            }
            let (err, idx) = self.assign(3, cw, cn);
            if err >= best_err {
                break;
            }
            (best_err, bq0, bq1, best_idx) = (err, q0, q1, idx);
            if best_err == 0 || !self.refit(&best_idx, cw, 3) {
                break;
            }
        }

        let alphas = (0..16).map(|i| self.px[i * 4 + 3]);
        let (mut fa0, mut fa1) = (alphas.clone().min().unwrap() as f64, alphas.max().unwrap() as f64);
        let mut best_a = i64::MAX;
        let (mut qa0, mut qa1) = (0, 0);
        let mut best_idx_a = [0usize; 16];
        for _ in 0..3 {
            let (t0, t1) = (quant(fa0, alpha_bits), quant(fa1, alpha_bits));
            let (err, idx) = self.assign_alpha(expand(t0, alpha_bits), expand(t1, alpha_bits), aw);
            if err >= best_a {
                break;
            }
            (best_a, qa0, qa1, best_idx_a) = (err, t0, t1, idx);
            match self.refit_alpha(&best_idx_a, aw) {
                Some((a0, a1)) if best_a != 0 => (fa0, fa1) = (a0, a1),
                _ => break,
            }
        }

        // Pixel 0 of each index set is stored with one bit less, so its top bit must be clear.
        if best_idx[0] >= if color_wide { 4 } else { 2 } {
            for c in 0..3 {
                std::mem::swap(&mut bq0[c], &mut bq1[c]);
            }
            best_idx.iter_mut().for_each(|i| *i = cw.len() - 1 - *i);
        }
        if best_idx_a[0] >= if alpha_wide { 4 } else { 2 } {
            std::mem::swap(&mut qa0, &mut qa1);
            best_idx_a.iter_mut().for_each(|i| *i = aw.len() - 1 - *i);
        }

        let mut w = BitWriter::default();
        w.write(1 << mode, mode + 1);
        w.write(0, 2); // no channel rotation
        if mode == 4 {
            w.write(idx_mode, 1);
        }
        for c in 0..3 {
            w.write(bq0[c], color_bits);
            w.write(bq1[c], color_bits);
        }
        w.write(qa0, alpha_bits);
        w.write(qa1, alpha_bits);
        // The 2-bit index set always comes first; in mode 4 with idx_mode 1 that's the alpha set.
        let (primary, secondary) = if color_wide { (&best_idx_a, &best_idx) } else { (&best_idx, &best_idx_a) };
        let s_bits = if mode == 4 { 3 } else { 2 };
        w.write(primary[0] as i32, 1);
        primary[1..].iter().for_each(|&i| w.write(i as i32, 2));
        w.write(secondary[0] as i32, s_bits - 1);
        secondary[1..].iter().for_each(|&i| w.write(i as i32, s_bits));
        w.finish()
    }

    fn assign_alpha(&self, a0: i32, a1: i32, weights: &[i32]) -> (i64, [usize; 16]) {
        let mut idx = [0usize; 16];
        let mut total = 0i64;
        for i in 0..16 {
            let a = self.px[i * 4 + 3];
            let (mut best, mut bd) = (0, i32::MAX);
            for (k, &wk) in weights.iter().enumerate() {
                let v = ((64 - wk) * a0 + wk * a1 + 32) >> 6;
                let d = (v - a) * (v - a);
                if d < bd {
                    (bd, best) = (d, k);
                }
            }
            idx[i] = best;
            total += bd as i64;
        }
        (total, idx)
    }

    fn refit_alpha(&self, ix: &[usize; 16], weights: &[i32]) -> Option<(f64, f64)> {
        let (mut a, mut b, mut c, mut x, mut y) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for i in 0..16 {
            let w1 = weights[ix[i]] as f64 / 64.0;
            let w0 = 1.0 - w1;
            let p = self.px[i * 4 + 3] as f64;
            (a, b, c) = (a + w0 * w0, b + w0 * w1, c + w1 * w1);
            (x, y) = (x + w0 * p, y + w1 * p);
        }
        let det = a * c - b * b;
        (det.abs() >= 1e-9).then(|| (clamp255((c * x - b * y) / det), clamp255((a * y - b * x) / det)))
    }

    /// Puts e0/e1 at the ends of the block's principal axis over the first `n` channels.
    fn fit_line(&mut self, n: usize) {
        let mut mean = [0.0f64; 4];
        for i in 0..16 {
            for c in 0..n {
                mean[c] += self.px[i * 4 + c] as f64;
            }
        }
        mean.iter_mut().take(n).for_each(|m| *m /= 16.0);

        let mut cov = [[0.0f64; 4]; 4];
        for i in 0..16 {
            for a in 0..n {
                let da = self.px[i * 4 + a] as f64 - mean[a];
                for b in a..n {
                    cov[a][b] += da * (self.px[i * 4 + b] as f64 - mean[b]);
                }
            }
        }
        for a in 0..n {
            for b in 0..a {
                cov[a][b] = cov[b][a];
            }
        }

        let widest = (1..n).fold(0, |w, i| if cov[i][i] > cov[w][w] { i } else { w });
        let mut axis = [0.0f64; 4];
        axis[..n].copy_from_slice(&cov[widest][..n]);
        for _ in 0..8 {
            let mut tmp = [0.0f64; 4];
            for r in 0..n {
                tmp[r] = (0..n).map(|k| cov[r][k] * axis[k]).sum();
            }
            let len = tmp.iter().map(|v| v * v).sum::<f64>().sqrt();
            if len < 1e-12 {
                break;
            }
            for r in 0..n {
                axis[r] = tmp[r] / len;
            }
        }
        let l2: f64 = axis.iter().map(|v| v * v).sum();
        if l2 < 1e-12 {
            axis[..n].fill(1.0 / (n as f64).sqrt());
        } else {
            axis.iter_mut().for_each(|v| *v /= l2.sqrt());
        }

        let (mut tmin, mut tmax) = (f64::MAX, f64::MIN);
        for i in 0..16 {
            let t: f64 = (0..n).map(|c| (self.px[i * 4 + c] as f64 - mean[c]) * axis[c]).sum();
            tmin = tmin.min(t);
            tmax = tmax.max(t);
        }
        for c in 0..n {
            self.e0[c] = clamp255(mean[c] + axis[c] * tmin);
            self.e1[c] = clamp255(mean[c] + axis[c] * tmax);
        }
    }

    /// Nearest palette step (between decoded endpoints d0/d1) for each pixel; returns total squared error.
    fn assign(&self, channels: usize, weights: &[i32], nearest: &[u8; 65]) -> (i64, [usize; 16]) {
        let steps = weights.len();
        let mut dir = [0i64; 4];
        let mut dd = 0i64;
        for c in 0..channels {
            dir[c] = (self.d1[c] - self.d0[c]) as i64;
            dd += dir[c] * dir[c];
        }
        let mut idx = [0usize; 16];
        let mut total = 0i64;
        for i in 0..16 {
            let mut guess = 0usize;
            if dd > 0 {
                let dot: i64 = (0..channels).map(|c| (self.px[i * 4 + c] - self.d0[c]) as i64 * dir[c]).sum();
                let t64 = (dot * 64 + dd / 2) / dd;
                guess = nearest[t64.clamp(0, 64) as usize] as usize;
            }
            let (mut best, mut bd) = (guess, i64::MAX);
            for k in guess.saturating_sub(1)..=(guess + 1).min(steps - 1) {
                let wk = weights[k];
                let d: i64 = (0..channels)
                    .map(|c| {
                        let v = ((64 - wk) * self.d0[c] + wk * self.d1[c] + 32) >> 6;
                        ((v - self.px[i * 4 + c]) as i64).pow(2)
                    })
                    .sum();
                if d < bd {
                    (bd, best) = (d, k);
                }
            }
            idx[i] = best;
            total += bd;
        }
        (total, idx)
    }

    /// Least-squares endpoints for fixed indices. False when the indices can't separate them.
    fn refit(&mut self, ix: &[usize; 16], weights: &[i32], channels: usize) -> bool {
        let (mut a, mut b, mut c) = (0.0, 0.0, 0.0);
        let (mut lx, mut ly) = ([0.0f64; 4], [0.0f64; 4]);
        for i in 0..16 {
            let w1 = weights[ix[i]] as f64 / 64.0;
            let w0 = 1.0 - w1;
            (a, b, c) = (a + w0 * w0, b + w0 * w1, c + w1 * w1);
            for ch in 0..channels {
                let p = self.px[i * 4 + ch] as f64;
                lx[ch] += w0 * p;
                ly[ch] += w1 * p;
            }
        }
        let det = a * c - b * b;
        if det.abs() < 1e-9 {
            return false;
        }
        for ch in 0..channels {
            self.e0[ch] = clamp255((c * lx[ch] - b * ly[ch]) / det);
            self.e1[ch] = clamp255((a * ly[ch] - b * lx[ch]) / det);
        }
        true
    }
}

fn quant_p(v: f64, p: i32) -> i32 {
    (((v - p as f64) / 2.0).round_ties_even() as i32).clamp(0, 127)
}

fn quant(v: f64, bits: i32) -> i32 {
    let max = (1 << bits) - 1;
    ((v * max as f64 / 255.0).round_ties_even() as i32).clamp(0, max)
}

fn expand(q: i32, bits: i32) -> i32 {
    if bits >= 8 { q } else { (q << (8 - bits)) | (q >> (2 * bits - 8)) }
}

fn clamp255(v: f64) -> f64 {
    v.clamp(0.0, 255.0)
}

#[derive(Default)]
struct BitWriter {
    bits: u128,
    pos: u32,
}

impl BitWriter {
    fn write(&mut self, value: i32, bits: i32) {
        self.bits |= ((value as u128) & ((1u128 << bits) - 1)) << self.pos;
        self.pos += bits as u32;
    }

    fn finish(self) -> [u8; 16] {
        assert_eq!(self.pos, 128, "BC7 block must be 128 bits");
        self.bits.to_le_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(b: &[u8; 16]) -> [u8; 64] {
        let mut o = [0u8; 64];
        bcdec_rs::bc7(b, &mut o, 16);
        o
    }

    fn max_diff(a: &[u8], b: &[u8]) -> i32 {
        a.iter().zip(b).map(|(&x, &y)| (x as i32 - y as i32).abs()).max().unwrap()
    }

    #[test]
    fn solid_and_gradient_blocks_round_trip_closely() {
        let solid: Vec<u8> = (0..16).flat_map(|_| [200u8, 30, 90, 255]).collect();
        assert!(max_diff(&decode(&encode_block(solid.as_slice().try_into().unwrap())), &solid) <= 1);

        let grad: Vec<u8> = (0..16).flat_map(|i| [(i * 16) as u8, (255 - i * 16) as u8, 40, 255]).collect();
        assert!(max_diff(&decode(&encode_block(grad.as_slice().try_into().unwrap())), &grad) <= 8);
    }

    #[test]
    fn transparency_is_kept() {
        // Hard alpha edge with unrelated colour: only the alpha-aware modes can do this well.
        let px: Vec<u8> = (0..16).flat_map(|i| if i % 4 < 2 { [255u8, 0, 0, 255] } else { [0, 0, 255, 0] }).collect();
        let out = decode(&encode_block(px.as_slice().try_into().unwrap()));
        let alpha_err = (0..16).map(|i| (out[i * 4 + 3] as i32 - px[i * 4 + 3] as i32).abs()).max().unwrap();
        assert!(alpha_err <= 2, "alpha error {alpha_err}");
    }
}
