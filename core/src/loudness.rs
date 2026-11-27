//! Loudness per ITU-R BS.1770: K-weighting, 100 ms series, integrated loudness with gating, and LRA.

use std::f64::consts::PI;

#[derive(Clone, Copy)]
pub struct Biquad {
    pub b: [f64; 3],
    pub a: [f64; 2],
}

impl Biquad {
    /// Power response |H|² at frequency `f`.
    pub fn power(&self, f: f64, sr: f64) -> f64 {
        let w = 2.0 * PI * f / sr;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let nr = self.b[0] + self.b[1] * c1 + self.b[2] * c2;
        let ni = -(self.b[1] * s1 + self.b[2] * s2);
        let dr = 1.0 + self.a[0] * c1 + self.a[1] * c2;
        let di = -(self.a[0] * s1 + self.a[1] * s2);
        (nr * nr + ni * ni) / (dr * dr + di * di)
    }
}

/// The two K-weighting stages for a given sample rate (same derivation as libebur128).
pub fn k_weighting(sr: f64) -> [Biquad; 2] {
    let f0 = 1681.974450955533;
    let g = 3.999843853973347;
    let q = 0.7071752369554196;
    let k = (PI * f0 / sr).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad {
        b: [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0],
        a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
    };
    let f0 = 38.13547087602444;
    let q = 0.5003270373238773;
    let k = (PI * f0 / sr).tan();
    let a0 = 1.0 + k / q + k * k;
    let hp = Biquad { b: [1.0, -2.0, 1.0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0] };
    [shelf, hp]
}

pub fn k_power(f: f64, sr: f64) -> f64 {
    let k = k_weighting(sr);
    k[0].power(f, sr) * k[1].power(f, sr)
}

/// K-weighted mean power per channel in 100 ms blocks, plus the largest sample value.
pub fn ms100(samples: &[f32], sr: u32, progress: &dyn Fn(f32)) -> (Vec<[f32; 2]>, f32) {
    let k = k_weighting(sr as f64);
    let hop = (sr / 10) as usize;
    let frames = samples.len() / 2;
    let n = frames / hop;
    let mut out = Vec::with_capacity(n);
    let mut z = [[[0f64; 2]; 2]; 2]; // [channel][stage][state]
    let mut peak = 0f32;
    for blk in 0..n {
        let mut acc = [0f64; 2];
        let base = blk * hop * 2;
        for i in 0..hop {
            for ch in 0..2 {
                let x0 = samples[base + i * 2 + ch];
                let ax = x0.abs();
                if ax > peak {
                    peak = ax;
                }
                let mut x = x0 as f64;
                for (st, bq) in k.iter().enumerate() {
                    // transposed direct form II
                    let y = bq.b[0] * x + z[ch][st][0];
                    z[ch][st][0] = bq.b[1] * x - bq.a[0] * y + z[ch][st][1];
                    z[ch][st][1] = bq.b[2] * x - bq.a[1] * y;
                    x = y;
                }
                acc[ch] += x * x;
            }
        }
        out.push([(acc[0] / hop as f64) as f32, (acc[1] / hop as f64) as f32]);
        if blk % 2048 == 0 {
            progress(blk as f32 / n.max(1) as f32);
        }
    }
    progress(1.0);
    (out, peak)
}

fn lufs(p: f64) -> f64 {
    -0.691 + 10.0 * p.max(1e-20).log10()
}

/// Integrated loudness of a 100 ms series of summed channel power.
pub fn integrated(power: &[f64]) -> f64 {
    if power.len() < 4 {
        return -70.0;
    }
    let blocks: Vec<f64> = power.windows(4).map(|w| (w[0] + w[1] + w[2] + w[3]) / 4.0).collect();
    let abs: Vec<f64> = blocks.iter().copied().filter(|&p| lufs(p) > -70.0).collect();
    if abs.is_empty() {
        return -70.0;
    }
    let rel = lufs(abs.iter().sum::<f64>() / abs.len() as f64) - 10.0;
    let gated: Vec<f64> = abs.into_iter().filter(|&p| lufs(p) > rel).collect();
    if gated.is_empty() {
        return -70.0;
    }
    lufs(gated.iter().sum::<f64>() / gated.len() as f64)
}

/// Loudness range (EBU Tech 3342) from the same series.
pub fn lra(power: &[f64]) -> f64 {
    if power.len() < 30 {
        return 0.0;
    }
    let mut st: Vec<f64> = power.windows(30).step_by(10).map(|w| w.iter().sum::<f64>() / 30.0).collect();
    st.retain(|&p| lufs(p) > -70.0);
    if st.is_empty() {
        return 0.0;
    }
    let rel = lufs(st.iter().sum::<f64>() / st.len() as f64) - 20.0;
    let mut l: Vec<f64> = st.into_iter().map(lufs).filter(|&v| v > rel).collect();
    if l.len() < 2 {
        return 0.0;
    }
    l.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = |p: f64| l[((l.len() - 1) as f64 * p).round() as usize];
    q(0.95) - q(0.10)
}

pub fn sum_power(ms: &[[f32; 2]]) -> Vec<f64> {
    ms.iter().map(|v| v[0] as f64 + v[1] as f64).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k_weighting_matches_reference_at_48k() {
        let k = k_weighting(48000.0);
        let b = [1.53512485958697, -2.69169618940638, 1.19839281085285];
        let a = [-1.69065929318241, 0.73248077421585];
        for i in 0..3 {
            assert!((k[0].b[i] - b[i]).abs() < 1e-9);
        }
        for i in 0..2 {
            assert!((k[0].a[i] - a[i]).abs() < 1e-9);
        }
        assert!((k[1].a[0] + 1.99004745483398).abs() < 1e-9);
        assert!((k[1].a[1] - 0.99007225036621).abs() < 1e-9);
    }

    #[test]
    fn sine_997hz_full_scale_in_both_channels_is_0_lkfs() {
        // BS.1770: a 997 Hz sine at 0 dBFS gives -3.01 LKFS in one channel, so 0.0 LKFS with the same signal in both.
        let sr = 48000u32;
        let n = sr as usize * 5;
        let mut s = Vec::with_capacity(n * 2);
        for i in 0..n {
            let v = (2.0 * PI * 997.0 * i as f64 / sr as f64).sin() as f32;
            s.push(v);
            s.push(v);
        }
        let (ms, peak) = ms100(&s, sr, &|_| {});
        let i = integrated(&sum_power(&ms));
        assert!(i.abs() < 0.1, "got {i}");
        assert!(peak > 0.99);
    }
}
