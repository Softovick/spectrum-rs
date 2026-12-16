use std::f64::consts::PI;

/// Precomputed radix-2 FFT plan (bit reversal and twiddle tables).
pub struct FftPlan {
    pub n: usize,
    rev: Vec<usize>,
    cos: Vec<f64>,
    sin: Vec<f64>,
}

impl FftPlan {
    pub fn new(n: usize) -> Self {
        assert!(
            n >= 2 && n.is_power_of_two(),
            "FFT size must be a power of two"
        );
        let bits = n.trailing_zeros() as usize;
        let mut rev = vec![0usize; n];
        for i in 1..n {
            rev[i] = (rev[i >> 1] >> 1) | ((i & 1) << (bits - 1));
        }
        let mut cos = vec![0.0; n / 2];
        let mut sin = vec![0.0; n / 2];
        for i in 0..n / 2 {
            let a = -2.0 * PI * i as f64 / n as f64;
            cos[i] = a.cos();
            sin[i] = a.sin();
        }
        Self { n, rev, cos, sin }
    }

    pub fn fft(&self, re: &mut [f64], im: &mut [f64]) {
        let n = self.n;
        for i in 0..n {
            let j = self.rev[i];
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut length = 2;
        while length <= n {
            let half = length >> 1;
            let step = n / length;
            for start in (0..n).step_by(length) {
                for j in 0..half {
                    let k = j * step;
                    let wr = self.cos[k];
                    let wi = self.sin[k];
                    let a = start + j;
                    let b = a + half;
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            length <<= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_single_tone_bin() {
        let n = 1024;
        let plan = FftPlan::new(n);
        let mut re = vec![0.0; n];
        let mut im = vec![0.0; n];
        let bin = 37;
        for i in 0..n {
            let a = 2.0 * PI * bin as f64 * i as f64 / n as f64;
            re[i] = a.cos();
            im[i] = a.sin();
        }
        plan.fft(&mut re, &mut im);
        let mut best = 0;
        let mut best_p = 0.0;
        for i in 0..n {
            let p = re[i] * re[i] + im[i] * im[i];
            if p > best_p {
                best_p = p;
                best = i;
            }
        }
        assert_eq!(best, bin);
        assert!((best_p - (n * n) as f64).abs() < 1.0);
    }
}
