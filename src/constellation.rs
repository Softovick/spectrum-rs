use crate::core::SampleFormat;
use crate::fft::FftPlan;
use std::f64::consts::PI;
use std::ops::{Add, AddAssign, Mul, Sub};
use std::sync::LazyLock;

const CONSTELLATION_MAX_SYMS: usize = 16384;
const CONSTELLATION_TRACK_WIDTH: usize = 3;
const RRC_ALPHA: f64 = 0.35;
const RRC_SPAN: usize = 8;
const RRC_RES: usize = 256;
const CW_THRESHOLD: f64 = 0.25;
const QUALITY_EVM_FLOOR: f64 = 0.5;
const MISMATCH_MARGIN: f64 = 0.70;
const MISMATCH_EQUAL: f64 = 1.02;
const MISMATCH_INVALID: f64 = 1.10;
const MAX_SNR_DB: f64 = 99.0;

pub const MODULATION_MODES: [&str; 6] = ["bpsk", "qpsk", "8psk", "16apsk", "32apsk", "cw"];
pub const CODE_RATE_LIST: [&str; 12] = [
    "", "1/4", "1/3", "2/5", "1/2", "3/5", "2/3", "3/4", "4/5", "5/6", "8/9", "9/10",
];

#[derive(Clone, Copy, Debug, Default)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }
    fn norm2(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }
    fn rotate(self, phase: f64) -> Self {
        let (s, c) = phase.sin_cos();
        Self {
            re: self.re * c - self.im * s,
            im: self.re * s + self.im * c,
        }
    }
}

impl Add for Complex {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self {
            re: self.re + o.re,
            im: self.im + o.im,
        }
    }
}
impl AddAssign for Complex {
    fn add_assign(&mut self, o: Self) {
        self.re += o.re;
        self.im += o.im;
    }
}
impl Sub for Complex {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self {
            re: self.re - o.re,
            im: self.im - o.im,
        }
    }
}
impl Mul for Complex {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        Self {
            re: self.re * o.re - self.im * o.im,
            im: self.re * o.im + self.im * o.re,
        }
    }
}

#[derive(Clone)]
pub struct Constellation {
    pub points: Vec<Complex>,
    pub modulation: String,
    pub order: usize,
    pub hint: String,
    pub quality: f64,
    pub evm: f64,
    pub snr_db: f64,
    pub rel_err: f64,
    #[allow(dead_code)]
    pub counts: Vec<usize>,
    pub symbol_rate_hz: f64,
    pub offset_hz: f64,
    pub sps: f64,
    pub direct: bool,
    pub rate_auto: bool,
}

pub fn normalize_mod_mode(s: &str) -> Result<String, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "bpsk" | "2psk" => Ok("bpsk".to_string()),
        "qpsk" | "4psk" => Ok("qpsk".to_string()),
        "8psk" => Ok("8psk".to_string()),
        "16apsk" => Ok("16apsk".to_string()),
        "32apsk" => Ok("32apsk".to_string()),
        "cw" => Ok("cw".to_string()),
        _ => Err(format!(
            "unknown modulation {s:?} (use bpsk, qpsk, 8psk, 16apsk, 32apsk or cw)"
        )),
    }
}

pub fn parse_modcod(s: &str) -> Result<(String, String), String> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("auto") {
        return Ok((String::new(), String::new()));
    }
    let idx = s
        .find(['-', ' '])
        .ok_or_else(|| format!("invalid modcod {s:?} (use MOD-RATE, e.g. qpsk-1/4)"))?;
    let mod_mode = normalize_mod_mode(&s[..idx])?;
    let rate = s[idx + 1..].trim();
    if rate.is_empty() || rate.chars().any(char::is_whitespace) {
        return Err(format!("invalid modcod code rate in {s:?}"));
    }
    Ok((mod_mode, rate.to_string()))
}

pub fn mod_order(mode: &str) -> usize {
    match mode {
        "cw" => 1,
        "bpsk" => 2,
        "qpsk" => 4,
        "8psk" => 8,
        "16apsk" => 16,
        "32apsk" => 32,
        _ => 0,
    }
}

pub fn modulation_name(order: usize) -> &'static str {
    match order {
        1 => "CW",
        2 => "BPSK",
        4 => "QPSK",
        8 => "8PSK",
        16 => "16APSK",
        32 => "32APSK",
        _ => "?",
    }
}

pub fn constellation_modcod_text(
    mod_mode: &str,
    code_rate: &str,
    c: Option<&Constellation>,
) -> String {
    if c.is_some_and(|c| c.order == 1) {
        return "CW".to_string();
    }
    let m = modulation_name(mod_order(mod_mode));
    if m == "CW" {
        return m.to_string();
    }
    if code_rate.is_empty() {
        format!("{m} ?")
    } else {
        format!("{m} {code_rate}")
    }
}

fn rrc_raw(t: f64, alpha: f64) -> f64 {
    let t = t.abs();
    if t < 1e-9 {
        return 1.0 - alpha + 4.0 * alpha / PI;
    }
    let a = 1.0 / (4.0 * alpha);
    if (t - a).abs() < 1e-9 {
        return alpha / 2.0_f64.sqrt()
            * ((1.0 + 2.0 / PI) * (PI / (4.0 * alpha)).sin()
                + (1.0 - 2.0 / PI) * (PI / (4.0 * alpha)).cos());
    }
    ((PI * t * (1.0 - alpha)).sin() + 4.0 * alpha * t * (PI * t * (1.0 + alpha)).cos())
        / (PI * t * (1.0 - (4.0 * alpha * t).powi(2)))
}

static RRC_LUT: LazyLock<Vec<f64>> = LazyLock::new(|| {
    let n = RRC_SPAN * RRC_RES + 1;
    (0..n)
        .map(|i| rrc_raw(i as f64 / RRC_RES as f64, RRC_ALPHA))
        .collect()
});

fn rrc_lut() -> &'static [f64] {
    &RRC_LUT
}

fn rrc_lookup(t: f64) -> f64 {
    let t = t.abs();
    if t >= RRC_SPAN as f64 {
        return 0.0;
    }
    let pos = t * RRC_RES as f64;
    let i = pos as usize;
    let f = pos - i as f64;
    let lut = rrc_lut();
    if i + 1 >= lut.len() {
        return lut[lut.len() - 1];
    }
    lut[i] * (1.0 - f) + lut[i + 1] * f
}

fn decode_complex(raw: &[u8], format: SampleFormat) -> Vec<Complex> {
    let stride = if format == SampleFormat::Cs8 { 2 } else { 4 };
    let n = raw.len() / stride;
    let mut x = Vec::with_capacity(n);
    if format == SampleFormat::Cs8 {
        for i in 0..n {
            let re = (raw[i * 2] as i8) as f64 * 16.0;
            let im = (raw[i * 2 + 1] as i8) as f64 * 16.0;
            x.push(Complex::new(re, im));
        }
    } else {
        for i in 0..n {
            let off = i * 4;
            let re = i16::from_le_bytes([raw[off], raw[off + 1]]) as f64;
            let im = i16::from_le_bytes([raw[off + 2], raw[off + 3]]) as f64;
            x.push(Complex::new(re, im));
        }
    }
    x
}

fn remove_mean(x: &mut [Complex]) {
    if x.is_empty() {
        return;
    }
    let mut sr = 0.0;
    let mut si = 0.0;
    for v in x.iter() {
        sr += v.re;
        si += v.im;
    }
    let n = x.len() as f64;
    let mr = sr / n;
    let mi = si / n;
    for v in x.iter_mut() {
        v.re -= mr;
        v.im -= mi;
    }
}

fn median_copy(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut c = values.to_vec();
    c.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = c.len();
    if n % 2 == 1 {
        c[n / 2]
    } else {
        0.5 * (c[n / 2 - 1] + c[n / 2])
    }
}

fn next_pow2(n: usize) -> usize {
    let mut p = 1;
    while p < n {
        p <<= 1;
    }
    p
}

fn estimate_symbol_rate(x: &[Complex], fs: f64) -> Option<f64> {
    if x.len() < 4096 {
        return None;
    }
    let mut nfft = 1usize;
    while nfft <= x.len() && nfft < 131072 {
        nfft <<= 1;
    }
    if nfft > x.len() {
        nfft >>= 1;
    }
    if nfft < 4096 {
        return None;
    }
    let mean_p = x[..nfft].iter().map(|v| v.norm2()).sum::<f64>() / nfft as f64;
    let mut re = vec![0.0; nfft];
    let mut im = vec![0.0; nfft];
    for i in 0..nfft {
        let p = x[i].norm2() - mean_p;
        let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / (nfft - 1) as f64).cos();
        re[i] = p * w;
    }
    FftPlan::new(nfft).fft(&mut re, &mut im);
    let half = nfft / 2;
    let lo = (nfft / 2048).max(2);
    if lo >= half.saturating_sub(2) {
        return None;
    }
    let mut power = vec![0.0; half];
    let mut peak_bin = lo;
    let mut peak_val = -1.0;
    for b in lo..half {
        let v = re[b] * re[b] + im[b] * im[b];
        power[b] = v;
        if v > peak_val {
            peak_val = v;
            peak_bin = b;
        }
    }
    if peak_bin <= lo || peak_bin >= half - 1 {
        return None;
    }
    let med = median_copy(&power[lo..half]);
    if med <= 0.0 || peak_val < 20.0 * med {
        return None;
    }
    let (y0, y1, y2) = (power[peak_bin - 1], power[peak_bin], power[peak_bin + 1]);
    let den = y0 - 2.0 * y1 + y2;
    let mut delta = if den != 0.0 {
        0.5 * (y0 - y2) / den
    } else {
        0.0
    };
    if !(-0.5..=0.5).contains(&delta) {
        delta = 0.0;
    }
    let df = fs / nfft as f64;
    let rs = (peak_bin as f64 + delta) * df;
    if rs <= fs / 2048.0 || rs >= 0.49 * fs {
        return None;
    }
    Some(rs)
}

fn estimate_timing_offset(x: &[Complex], fs: f64, rs: f64) -> f64 {
    if x.len() < 4096 || fs <= 0.0 || rs <= 0.0 {
        return 0.0;
    }
    let mut nfft = 1usize;
    while nfft <= x.len() && nfft < 131072 {
        nfft <<= 1;
    }
    if nfft > x.len() {
        nfft >>= 1;
    }
    if nfft < 4096 {
        return 0.0;
    }
    let seg = &x[..nfft];
    let mean_p = seg.iter().map(|v| v.norm2()).sum::<f64>() / nfft as f64;
    let nc = (nfft - 1) as f64 / 2.0;
    let step = 2.0 * PI * rs / fs;
    let (mut sr, mut si) = (0.0, 0.0);
    for (n, v) in seg.iter().enumerate() {
        let p = v.norm2() - mean_p;
        let w = 0.5 - 0.5 * (2.0 * PI * n as f64 / (nfft - 1) as f64).cos();
        let ang = step * (n as f64 - nc);
        let coeff = p * w;
        sr += coeff * ang.cos();
        si -= coeff * ang.sin();
    }
    let sps = fs / rs;
    let tau = nc - si.atan2(sr) / (2.0 * PI) * sps;
    tau.rem_euclid(sps)
}

// Samples the RRC matched filter directly at symbol centers offset by tau samples.
fn matched_filter_symbols(x: &[Complex], sps: f64, tau: f64, max_syms: usize) -> Vec<Complex> {
    if sps <= 0.0 || x.is_empty() {
        return Vec::new();
    }
    let span = RRC_SPAN as f64;
    let tau = tau.rem_euclid(sps);
    let tbase = tau + span * sps;
    let avail = ((x.len() as f64 - 1.0 - span * sps - tbase) / sps).floor() as isize + 1;
    if avail < 16 {
        return Vec::new();
    }
    let mut kgen = avail as usize;
    if kgen > max_syms {
        kgen = max_syms;
    }
    let mut out = vec![Complex::default(); kgen];
    let inv_sps = 1.0 / sps;
    for (k, dst) in out.iter_mut().enumerate() {
        let t = tbase + k as f64 * sps;
        let n0 = ((t - span * sps).ceil() as isize).max(0) as usize;
        let n1 = ((t + span * sps).floor() as isize).min(x.len() as isize - 1) as usize;
        let mut sum = Complex::default();
        for n in n0..=n1 {
            let w = rrc_lookup((t - n as f64).abs() * inv_sps) * inv_sps;
            sum += x[n] * Complex::new(w, 0.0);
        }
        *dst = sum;
    }
    out
}

fn cpow_int(mut z: Complex, m: usize) -> Complex {
    let base = z;
    for _ in 1..m {
        z = z * base;
    }
    z
}

#[derive(Clone)]
struct CarrierResult {
    points: Vec<Complex>,
    order: usize,
    evm: f64,
    rel_err: f64,
    counts: Vec<usize>,
    offset_hz: f64,
    valid: bool,
    ring_sep_ok: bool,
}

fn tone_frequency(y: &[Complex], m_order: usize) -> (f64, f64) {
    let klen = y.len();
    if klen < 16 {
        return (0.0, 0.0);
    }
    let z: Vec<Complex> = y
        .iter()
        .map(|v| {
            let a = v.abs().max(1e-30);
            cpow_int(Complex::new(v.re / a, v.im / a), m_order)
        })
        .collect();
    let nfft = next_pow2(2 * klen);
    let mut re = vec![0.0; nfft];
    let mut im = vec![0.0; nfft];
    for (i, v) in z.iter().enumerate() {
        re[i] = v.re;
        im[i] = v.im;
    }
    FftPlan::new(nfft).fft(&mut re, &mut im);
    let mut peak_bin = 0usize;
    let mut peak_power = -1.0;
    for b in 0..nfft {
        let p = re[b] * re[b] + im[b] * im[b];
        if p > peak_power {
            peak_power = p;
            peak_bin = b;
        }
    }
    let b0 = (peak_bin + nfft - 1) % nfft;
    let b2 = (peak_bin + 1) % nfft;
    let p0 = re[b0] * re[b0] + im[b0] * im[b0];
    let p2 = re[b2] * re[b2] + im[b2] * im[b2];
    let den = p0 - 2.0 * peak_power + p2;
    let mut delta = if den != 0.0 {
        0.5 * (p0 - p2) / den
    } else {
        0.0
    };
    if !(-0.5..=0.5).contains(&delta) {
        delta = 0.0;
    }
    let mut f0 = (peak_bin as f64 + delta) / nfft as f64;
    if f0 >= 0.5 {
        f0 -= 1.0;
    }
    let mut sum = Complex::default();
    for (k, v) in z.iter().enumerate() {
        sum += v.rotate(-2.0 * PI * f0 * k as f64);
    }
    (f0, sum.abs() / klen as f64)
}

fn quantile_sorted(vals: &[f64], q: f64) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    if q <= 0.0 {
        return vals[0];
    }
    if q >= 1.0 {
        return vals[vals.len() - 1];
    }
    let pos = q * (vals.len() - 1) as f64;
    let i = pos.floor() as usize;
    if i >= vals.len() - 1 {
        return vals[vals.len() - 1];
    }
    let f = pos - i as f64;
    vals[i] * (1.0 - f) + vals[i + 1] * f
}

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

fn ring_centers_separated(centers: &[f64]) -> bool {
    if centers.len() == 2 {
        return centers[0] > 1e-9 && centers[1] > centers[0] * 1.4;
    }
    if centers.len() == 3 {
        return centers[0] > 1e-9
            && centers[1] > centers[0] * 1.4
            && centers[2] > centers[1] * 1.30;
    }
    true
}

fn kmeans_amps(amps: &[f64], k: usize) -> (Vec<f64>, Vec<usize>) {
    let n = amps.len();
    let mut labels = vec![0usize; n];
    if n == 0 || k == 0 {
        return (Vec::new(), labels);
    }
    let mut sorted = amps.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let qs: &[f64] = if k == 2 {
        &[0.10, 0.75]
    } else {
        &[0.05, 0.30, 0.75]
    };
    let mut centers = vec![0.0; k];
    for i in 0..k {
        centers[i] = quantile_sorted(&sorted, qs[i]);
    }
    for _ in 0..25 {
        let mut sums = vec![0.0; k];
        let mut counts = vec![0usize; k];
        for (i, &a) in amps.iter().enumerate() {
            let mut best = 0usize;
            let mut best_dist = (a - centers[0]).abs();
            for j in 1..k {
                let d = (a - centers[j]).abs();
                if d < best_dist {
                    best_dist = d;
                    best = j;
                }
            }
            labels[i] = best;
            sums[best] += a;
            counts[best] += 1;
        }
        let mut max_move = 0.0f64;
        for j in 0..k {
            if counts[j] > 0 {
                let next = sums[j] / counts[j] as f64;
                max_move = max_move.max((next - centers[j]).abs());
                centers[j] = next;
            }
        }
        if max_move < 1e-9 {
            break;
        }
    }
    let mut order: Vec<usize> = (0..k).collect();
    order.sort_by(|&a, &b| {
        centers[a]
            .partial_cmp(&centers[b])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut sorted_centers = vec![0.0; k];
    let mut remap = vec![0usize; k];
    for (new_idx, &old_idx) in order.iter().enumerate() {
        sorted_centers[new_idx] = centers[old_idx];
        remap[old_idx] = new_idx;
    }
    for l in labels.iter_mut() {
        *l = remap[*l];
    }
    (sorted_centers, labels)
}

fn wrap_phase(mut x: f64) -> f64 {
    while x > PI {
        x -= 2.0 * PI;
    }
    while x < -PI {
        x += 2.0 * PI;
    }
    x
}

fn recover_apsk(y: &[Complex], ring_counts: &[usize], rs_hz: f64) -> CarrierResult {
    let klen = y.len();
    let msum: usize = ring_counts.iter().sum();
    let mut res = CarrierResult {
        points: Vec::new(),
        order: msum,
        evm: 1.0,
        rel_err: 1.0,
        counts: Vec::new(),
        offset_hz: 0.0,
        valid: false,
        ring_sep_ok: false,
    };
    if klen < 16 {
        return res;
    }
    let two_pi = 2.0 * PI;
    let (fz, _) = tone_frequency(y, 4);
    let mut fc = fz / 4.0;
    let amps: Vec<f64> = y.iter().map(|v| v.abs()).collect();
    let mut sorted_amps = amps.clone();
    sorted_amps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let inner_thr = quantile_sorted(&sorted_amps, 0.08);
    let mut sum_re = 0.0;
    let mut sum_im = 0.0;
    for (i, v) in y.iter().enumerate() {
        if amps[i] > inner_thr || amps[i] <= 0.0 {
            continue;
        }
        let rot = v.rotate(-two_pi * fc * i as f64);
        let a = rot.abs();
        if a < 1e-30 {
            continue;
        }
        let z4 = cpow_int(Complex::new(rot.re / a, rot.im / a), 4);
        sum_re += z4.re;
        sum_im += z4.im;
    }
    let mut phase0 = if sum_re != 0.0 || sum_im != 0.0 {
        sum_im.atan2(sum_re) / 4.0
    } else {
        0.0
    };
    let mut centers: Vec<f64> = Vec::new();
    let mut labels: Vec<usize> = Vec::new();
    let mut pts: Vec<Complex> = Vec::new();
    let mut pta: Vec<f64> = Vec::new();
    for iter in 0..3 {
        pts = vec![Complex::default(); klen];
        pta = vec![0.0; klen];
        for (i, v) in y.iter().enumerate() {
            let ang = two_pi * fc * i as f64 + phase0;
            let p = v.rotate(-ang);
            pts[i] = p;
            pta[i] = p.abs();
        }
        let (c, l) = kmeans_amps(&pta, ring_counts.len());
        centers = c;
        labels = l;
        if iter == 2 {
            break;
        }
        let (mut wsum, mut ksum, mut rsum, mut kksum, mut krsum) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (i, p) in pts.iter().enumerate() {
            let a = pta[i];
            if a <= 1e-30 {
                continue;
            }
            let r = labels[i];
            let step = two_pi / ring_counts[r] as f64;
            let th = p.im.atan2(p.re);
            let idx = (th / step).round();
            let err = wrap_phase(th - idx * step);
            let w = a * a;
            let kf = i as f64;
            wsum += w;
            ksum += w * kf;
            rsum += w * err;
            kksum += w * kf * kf;
            krsum += w * kf * err;
        }
        if wsum <= 0.0 {
            break;
        }
        let mean_k = ksum / wsum;
        let mean_r = rsum / wsum;
        let den = kksum - ksum * ksum / wsum;
        if den <= 1e-12 {
            break;
        }
        let slope = (krsum - ksum * rsum / wsum) / den;
        let intercept = mean_r - slope * mean_k;
        fc += slope / two_pi;
        phase0 += intercept;
    }
    let psum: f64 = pts.iter().map(|p| p.norm2()).sum();
    let rms = (psum / klen as f64).sqrt().max(1e-30);
    let mean_amp = pta.iter().sum::<f64>() / klen as f64;
    let norm_centers: Vec<f64> = centers.iter().map(|c| c / rms).collect();
    let mut counts = vec![0usize; msum];
    let mut points = Vec::with_capacity(klen);
    let (mut sum_evm2, mut sum_rel2) = (0.0, 0.0);
    let mut neval = 0usize;
    let mut ring_offset = 0usize;
    for (r, &npts) in ring_counts.iter().enumerate() {
        let step = two_pi / npts as f64;
        let rr = norm_centers[r];
        for (i, p) in pts.iter().enumerate() {
            if labels[i] != r || pta[i] < mean_amp * 0.1 {
                continue;
            }
            let yn = Complex::new(p.re / rms, p.im / rms);
            let th = yn.im.atan2(yn.re);
            let idx = (th / step).round();
            let ideal_ang = idx * step;
            let ideal = Complex::new(rr * ideal_ang.cos(), rr * ideal_ang.sin());
            let dr = yn.re - ideal.re;
            let di = yn.im - ideal.im;
            sum_evm2 += dr * dr + di * di;
            let err = wrap_phase(th - ideal_ang);
            let rel_step = err / step;
            sum_rel2 += rel_step * rel_step;
            let bin = (idx as isize).rem_euclid(npts as isize) as usize + ring_offset;
            counts[bin] += 1;
            points.push(yn);
            neval += 1;
        }
        ring_offset += npts;
    }
    if neval == 0 {
        return res;
    }
    let n = neval as f64;
    res.points = points;
    res.counts = counts;
    res.evm = (sum_evm2 / n).sqrt();
    res.rel_err = (sum_rel2 / n).sqrt();
    res.offset_hz = fc * rs_hz;
    let min_count = (neval / 100).max(1);
    let used = res.counts.iter().filter(|&&c| c >= min_count).count();
    res.valid = used == msum;
    res.ring_sep_ok = ring_centers_separated(&centers);
    res
}

fn detect_cw(x: &[Complex], fs: f64) -> Option<Constellation> {
    let n = x.len();
    if n < 256 || fs <= 0.0 {
        return None;
    }
    let nfft = next_pow2(n);
    let mut re = vec![0.0; nfft];
    let mut im = vec![0.0; nfft];
    for (i, v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos();
        re[i] = v.re * w;
        im[i] = v.im * w;
    }
    FftPlan::new(nfft).fft(&mut re, &mut im);
    let power = |b: usize| re[b] * re[b] + im[b] * im[b];
    let mut total = 0.0;
    let mut peak_bin = 0usize;
    let mut peak_power = -1.0;
    for b in 0..nfft {
        let p = power(b);
        total += p;
        if p > peak_power {
            peak_power = p;
            peak_bin = b;
        }
    }
    if total <= 0.0 || peak_power <= 0.0 {
        return None;
    }
    let mut band = 0.0;
    for d in -5isize..=5 {
        band += power((peak_bin as isize + d).rem_euclid(nfft as isize) as usize);
    }
    let frac = band / total;
    if frac < CW_THRESHOLD {
        return None;
    }
    let b0 = (peak_bin + nfft - 1) % nfft;
    let b2 = (peak_bin + 1) % nfft;
    let den = power(b0) - 2.0 * peak_power + power(b2);
    let mut delta = if den != 0.0 {
        0.5 * (power(b0) - power(b2)) / den
    } else {
        0.0
    };
    if !(-0.5..=0.5).contains(&delta) {
        delta = 0.0;
    }
    let mut f0 = (peak_bin as f64 + delta) / nfft as f64;
    if f0 >= 0.5 {
        f0 -= 1.0;
    }
    let mut sr = 0.0;
    let mut si = 0.0;
    for (i, v) in x.iter().enumerate() {
        let rot = v.rotate(-2.0 * PI * f0 * i as f64);
        sr += rot.re;
        si += rot.im;
    }
    let phase0 = si.atan2(sr);
    let psum: f64 = x.iter().map(|v| v.norm2()).sum();
    let rms = (psum / n as f64).sqrt();
    if rms < 1e-30 {
        return None;
    }
    let stride = (n / 1024).max(1);
    let mut points = Vec::with_capacity(n / stride + 1);
    for i in (0..n).step_by(stride) {
        let rot = x[i].rotate(-(2.0 * PI * f0 * i as f64 + phase0));
        points.push(Complex::new(rot.re / rms, rot.im / rms));
    }
    let npoints = points.len();
    Some(Constellation {
        points,
        modulation: "CW".to_string(),
        order: 1,
        hint: String::new(),
        quality: clamp01(frac),
        evm: 0.0,
        snr_db: 0.0,
        rel_err: 0.0,
        counts: vec![npoints],
        symbol_rate_hz: 0.0,
        offset_hz: f0 * fs,
        sps: 0.0,
        direct: false,
        rate_auto: false,
    })
}

fn evaluate_mod_order(symbols: &[Complex], order: usize, rs_hz: f64) -> CarrierResult {
    match order {
        16 => recover_apsk(symbols, &[4, 12], rs_hz),
        32 => recover_apsk(symbols, &[4, 12, 16], rs_hz),
        _ => {
            let (rotated, offset_hz) = recover_points(symbols, order, rs_hz);
            evaluate_points(&rotated, order, offset_hz)
        }
    }
}

fn candidate_usable(c: &CarrierResult, order: usize) -> bool {
    c.valid && (order < 16 || c.ring_sep_ok)
}

fn mismatch_likely(selected: &CarrierResult, alt: &CarrierResult) -> bool {
    if alt.order == selected.order {
        return false;
    }
    if alt.evm < selected.evm * MISMATCH_MARGIN {
        return true;
    }
    if alt.order < selected.order && alt.evm <= selected.evm * MISMATCH_EQUAL {
        return true;
    }
    if !selected.valid && alt.order < selected.order {
        return true;
    }
    !selected.valid && alt.evm <= selected.evm * MISMATCH_INVALID
}

fn recover_points(y: &[Complex], m_order: usize, rs_hz: f64) -> (Vec<Complex>, f64) {
    let klen = y.len();
    if klen < 16 {
        return (Vec::new(), 0.0);
    }
    let psum: f64 = y.iter().map(|v| v.norm2()).sum();
    let mut rms = (psum / klen as f64).sqrt();
    if rms < 1e-30 {
        rms = 1e-30;
    }
    let z: Vec<Complex> = y
        .iter()
        .map(|v| cpow_int(Complex::new(v.re / rms, v.im / rms), m_order))
        .collect();
    let nfft = next_pow2(2 * klen);
    let mut re = vec![0.0; nfft];
    let mut im = vec![0.0; nfft];
    for (i, v) in z.iter().enumerate() {
        re[i] = v.re;
        im[i] = v.im;
    }
    FftPlan::new(nfft).fft(&mut re, &mut im);
    let mut peak_bin = 0usize;
    let mut peak_power = -1.0;
    for b in 0..nfft {
        let p = re[b] * re[b] + im[b] * im[b];
        if p > peak_power {
            peak_power = p;
            peak_bin = b;
        }
    }
    let mut f0 = peak_bin as f64 / nfft as f64;
    if f0 >= 0.5 {
        f0 -= 1.0;
    }
    let two_pi = 2.0 * PI;
    let mut adj = Complex::default();
    let mut prev = Complex::default();
    for (k, zk) in z.iter().enumerate() {
        let z1 = zk.rotate(-two_pi * f0 * k as f64);
        if k > 0 {
            adj += z1 * prev.conj();
        }
        prev = z1;
    }
    if adj.re != 0.0 || adj.im != 0.0 {
        f0 += adj.im.atan2(adj.re) / two_pi;
    }
    let mut prefix = vec![Complex::default(); klen + 1];
    for (k, zk) in z.iter().enumerate() {
        let z2 = zk.rotate(-two_pi * f0 * k as f64);
        prefix[k + 1] = prefix[k] + z2;
    }
    let half = CONSTELLATION_TRACK_WIDTH / 2;
    let mut pts_norm = Vec::with_capacity(klen);
    for (k, v) in y.iter().enumerate() {
        let lo = k.saturating_sub(half);
        let hi = (k + half + 1).min(klen);
        let cs = prefix[hi] - prefix[lo];
        let phase = if cs.re == 0.0 && cs.im == 0.0 {
            0.0
        } else {
            cs.im.atan2(cs.re) / m_order as f64
        };
        let ang = two_pi * (f0 / m_order as f64) * k as f64 + phase;
        pts_norm.push(v.rotate(-ang));
    }
    (pts_norm, (f0 / m_order as f64) * rs_hz)
}

fn evaluate_points(pts_norm: &[Complex], m_order: usize, offset_hz: f64) -> CarrierResult {
    let mut res = CarrierResult {
        points: Vec::new(),
        order: m_order,
        evm: 1.0,
        rel_err: 1.0,
        counts: vec![0; m_order],
        offset_hz,
        valid: false,
        ring_sep_ok: false,
    };
    if pts_norm.len() < 16 {
        return res;
    }
    let mean_amp = pts_norm.iter().map(|v| v.abs()).sum::<f64>() / pts_norm.len() as f64;
    let thr = mean_amp * 0.15;
    let mut pts: Vec<Complex> = pts_norm.iter().copied().filter(|v| v.abs() > thr).collect();
    if pts.len() < 16 {
        pts = pts_norm.to_vec();
    }
    let rms_norm = (pts.iter().map(|v| v.norm2()).sum::<f64>() / pts.len() as f64).sqrt();
    let rms_norm = if rms_norm < 1e-30 { 1e-30 } else { rms_norm };
    let two_pi = 2.0 * PI;
    let step = two_pi / m_order as f64;
    let mut counts = vec![0usize; m_order];
    let mut sum_err2 = 0.0;
    let mut sum_evm2 = 0.0;
    let mut normalized = Vec::with_capacity(pts.len());
    for v in pts {
        let yn = Complex::new(v.re / rms_norm, v.im / rms_norm);
        normalized.push(yn);
        let th = yn.im.atan2(yn.re);
        let idx = (th / step).round() as isize;
        let bin = idx.rem_euclid(m_order as isize) as usize;
        counts[bin] += 1;
        let mut err = th - idx as f64 * step;
        while err > PI {
            err -= two_pi;
        }
        while err < -PI {
            err += two_pi;
        }
        sum_err2 += err * err;
        let ideal_ang = idx as f64 * step;
        let dr = yn.re - ideal_ang.cos();
        let di = yn.im - ideal_ang.sin();
        sum_evm2 += dr * dr + di * di;
    }
    let n = normalized.len() as f64;
    res.points = normalized;
    res.rel_err = (sum_err2 / n).sqrt() / step;
    res.evm = (sum_evm2 / n).sqrt();
    res.counts = counts;
    let min_count = (res.points.len() / 100).max(1);
    res.valid = res.counts.iter().all(|&c| c >= min_count);
    res
}

pub fn analyze_constellation(
    raw: &[u8],
    fs: f64,
    format: SampleFormat,
    mod_mode: &str,
    symbol_rate_hint: f64,
) -> Result<Constellation, String> {
    if fs <= 0.0 {
        return Err("sample rate must be > 0".to_string());
    }
    let mode = normalize_mod_mode(mod_mode)?;
    let mut x = decode_complex(raw, format);
    if x.len() < 256 {
        return Err("not enough IQ samples for constellation".to_string());
    }
    remove_mean(&mut x);
    let rate_auto = symbol_rate_hint <= 0.0;
    if mode == "cw" {
        if let Some(mut cw) = detect_cw(&x, fs) {
            cw.rate_auto = rate_auto;
            return Ok(cw);
        }
        return Err("CW carrier not detected".to_string());
    }
    let mut rs_use = symbol_rate_hint;
    let mut direct = false;
    if rate_auto {
        match estimate_symbol_rate(&x, fs) {
            Some(rs) if rs < 0.9 * fs => rs_use = rs,
            _ => {
                direct = true;
                rs_use = fs;
            }
        }
    } else {
        if rs_use <= 0.0 || rs_use > fs {
            return Err("symbol rate must be in (0, sample rate]".to_string());
        }
        if rs_use >= 0.9 * fs {
            direct = true;
            rs_use = fs;
        }
    }
    let symbols: Vec<Complex>;
    let measured_rs: f64;
    let sps: f64;
    if direct {
        let n = x.len();
        if n > CONSTELLATION_MAX_SYMS {
            let start = (n - CONSTELLATION_MAX_SYMS) / 2;
            symbols = x[start..start + CONSTELLATION_MAX_SYMS].to_vec();
        } else {
            symbols = x;
        }
        measured_rs = fs;
        sps = 1.0;
    } else {
        let sps_raw = fs / rs_use;
        let tau = estimate_timing_offset(&x, fs, rs_use);
        symbols = matched_filter_symbols(&x, sps_raw, tau, CONSTELLATION_MAX_SYMS);
        if symbols.len() < 16 {
            return Err("not enough symbols for constellation".to_string());
        }
        measured_rs = rs_use;
        sps = sps_raw;
    }
    if symbols.len() < 16 {
        return Err("not enough symbols for constellation".to_string());
    }
    let selected_order = mod_order(&mode);
    let best = evaluate_mod_order(&symbols, selected_order, measured_rs);
    let mut alt: Option<CarrierResult> = None;
    for order in [2usize, 4, 8, 16, 32] {
        if order == selected_order {
            continue;
        }
        let c = evaluate_mod_order(&symbols, order, measured_rs);
        if !candidate_usable(&c, order) {
            continue;
        }
        if alt.as_ref().is_none_or(|a| c.evm < a.evm) {
            alt = Some(c);
        }
    }
    let hint = match alt.as_ref() {
        Some(a) if mismatch_likely(&best, a) => modulation_name(a.order).to_string(),
        _ => String::new(),
    };
    let mut quality = clamp01(1.0 - best.evm / QUALITY_EVM_FLOOR);
    if !hint.is_empty() {
        quality *= 0.5;
    }
    if !best.valid {
        quality *= 0.5;
    }
    let snr_db = if best.evm > 1e-6 {
        (-20.0 * best.evm.log10()).clamp(0.0, MAX_SNR_DB)
    } else {
        MAX_SNR_DB
    };
    Ok(Constellation {
        points: best.points,
        modulation: modulation_name(best.order).to_string(),
        order: best.order,
        hint,
        quality,
        evm: best.evm,
        snr_db,
        rel_err: best.rel_err,
        counts: best.counts,
        symbol_rate_hz: measured_rs,
        offset_hz: best.offset_hz,
        sps,
        direct,
        rate_auto,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
        fn normal(&mut self) -> f64 {
            let u1 = self.unit().max(1e-12);
            let u2 = self.unit();
            (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
        }
        fn intn(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn synth_psk(
        order: usize,
        fs: f64,
        rs: f64,
        samples: usize,
        foff: f64,
        noise_frac: f64,
        seed: u64,
    ) -> Vec<u8> {
        let sps = fs / rs;
        let span = 8usize;
        let nsym = samples / sps as usize + 2 * span + 8;
        let mut rng = Rng(seed);
        let step = 2.0 * PI / order as f64;
        let syms: Vec<Complex> = (0..nsym)
            .map(|_| {
                let ph = rng.intn(order) as f64 * step;
                Complex::new(ph.cos(), ph.sin())
            })
            .collect();
        let mut sig = vec![Complex::default(); samples];
        let start = span as f64 * sps;
        for (n, dst) in sig.iter_mut().enumerate() {
            let mut sum = Complex::default();
            for (k, s) in syms.iter().enumerate() {
                let off = n as f64 - (k as f64 * sps - start);
                if off.abs() > span as f64 * sps {
                    continue;
                }
                sum += *s * Complex::new(rrc_lookup(off.abs() / sps), 0.0);
            }
            *dst = sum;
        }
        let rms = (sig.iter().map(|v| v.norm2()).sum::<f64>() / samples as f64).sqrt();
        let rms = if rms < 1e-12 { 1.0 } else { rms };
        let scale = 4000.0 / rms;
        let noise = noise_frac * rms;
        let mut raw = Vec::with_capacity(samples * 4);
        for (n, v) in sig.iter_mut().enumerate() {
            let ph = 2.0 * PI * foff * n as f64 / fs;
            let mut z = v.rotate(ph);
            if noise > 0.0 {
                z += Complex::new(rng.normal() * noise, rng.normal() * noise);
            }
            let re = (z.re * scale).round() as i16;
            let im = (z.im * scale).round() as i16;
            raw.extend_from_slice(&re.to_le_bytes());
            raw.extend_from_slice(&im.to_le_bytes());
        }
        raw
    }

    #[test]
    fn explicit_psk_selection() {
        let fs = 10e6;
        let rs = 1.25e6;
        let foff = 12e3;
        for (mode, order) in [("bpsk", 2usize), ("qpsk", 4), ("8psk", 8)] {
            let raw = synth_psk(order, fs, rs, 32768, foff, 0.015, 100 + order as u64);
            let c = analyze_constellation(&raw, fs, SampleFormat::Sc16, mode, 0.0).unwrap();
            assert_eq!(c.order, order, "order {} for {mode}", c.order);
            assert_eq!(c.modulation, modulation_name(order));
            assert!(c.hint.is_empty(), "unexpected hint {:?}", c.hint);
            assert!(c.evm < 0.16, "order {order} EVM {}", c.evm);
            assert!(c.snr_db >= 15.0, "order {order} SNR {}", c.snr_db);
            assert!(
                ((c.symbol_rate_hz - rs) / rs).abs() <= 0.002,
                "order {order} rate {}",
                c.symbol_rate_hz
            );
            assert!(
                (c.offset_hz - foff).abs() <= 1500.0,
                "order {order} offset {}",
                c.offset_hz
            );
            assert_eq!(c.counts.len(), order);
            assert!(c.counts.iter().all(|&n| n >= 20), "counts {:?}", c.counts);
        }
    }

    #[test]
    fn noisy_qpsk_has_no_mismatch_hint() {
        let raw = synth_psk(4, 10e6, 1.25e6, 32768, 12000.0, 0.8, 42);
        let c = analyze_constellation(&raw, 10e6, SampleFormat::Sc16, "qpsk", 0.0).unwrap();
        assert_eq!(c.modulation, "QPSK", "order {} EVM {}", c.order, c.evm);
        assert!(c.hint.is_empty(), "false mismatch hint {:?}", c.hint);
    }

    #[test]
    fn manual_mode_and_modcod() {
        let raw = synth_psk(8, 10e6, 1.25e6, 32768, -8e3, 0.01, 777);
        let c = analyze_constellation(&raw, 10e6, SampleFormat::Sc16, "8psk", 0.0).unwrap();
        assert_eq!(c.order, 8);
        assert!(c.hint.is_empty(), "unexpected hint {:?}", c.hint);
        assert!(c.evm < 0.16);
        assert!(c.rate_auto);
        assert_eq!(
            parse_modcod("qpsk-1/4").unwrap(),
            ("qpsk".to_string(), "1/4".to_string())
        );
        assert_eq!(
            parse_modcod("8psk 3/4").unwrap(),
            ("8psk".to_string(), "3/4".to_string())
        );
        assert_eq!(
            parse_modcod("auto").unwrap(),
            (String::new(), String::new())
        );
        assert!(parse_modcod("bad").is_err());
        assert!(normalize_mod_mode("16psk").is_err());
        assert!(normalize_mod_mode("auto").is_err());
    }

    #[test]
    fn direct_raw_symbols_fallback() {
        let fs = 10e6;
        let n = 4096usize;
        let mut rng = Rng(9);
        let mut raw = Vec::with_capacity(n * 4);
        for _ in 0..n {
            let ph = 2.0 * PI * rng.intn(4) as f64 / 4.0;
            let re = (3500.0 * ph.cos()).round() as i16;
            let im = (3500.0 * ph.sin()).round() as i16;
            raw.extend_from_slice(&re.to_le_bytes());
            raw.extend_from_slice(&im.to_le_bytes());
        }
        let c = analyze_constellation(&raw, fs, SampleFormat::Sc16, "qpsk", 0.0).unwrap();
        assert!(c.direct);
        assert_eq!(c.order, 4);
        assert!(c.hint.is_empty());
        assert!(c.evm < 0.05);
    }
    fn synth_apsk(
        name: &str,
        fs: f64,
        rs: f64,
        samples: usize,
        foff: f64,
        noise_frac: f64,
        seed: u64,
    ) -> Vec<u8> {
        let (counts, radii, phis): (Vec<usize>, Vec<f64>, Vec<f64>) = match name {
            "16apsk" => (vec![4, 12], vec![1.0, 3.15], vec![PI / 4.0, PI / 12.0]),
            _ => (
                vec![4, 12, 16],
                vec![1.0, 2.84, 5.27],
                vec![PI / 4.0, PI / 12.0, 0.0],
            ),
        };
        let total: usize = counts.iter().sum();
        let power: f64 = counts
            .iter()
            .zip(&radii)
            .map(|(&c, &r)| c as f64 * r * r)
            .sum::<f64>()
            / total as f64;
        let norm = power.sqrt();
        let mut points = Vec::new();
        for (cnt, (&r, &phi)) in counts.iter().zip(radii.iter().zip(&phis)) {
            for k in 0..*cnt {
                let ph = phi + 2.0 * PI * k as f64 / *cnt as f64;
                points.push(Complex::new(r * ph.cos() / norm, r * ph.sin() / norm));
            }
        }
        let mut rng = Rng(seed);
        let sps = fs / rs;
        let span = 8usize;
        let nsym = samples / sps as usize + 2 * span + 8;
        let syms: Vec<Complex> = (0..nsym).map(|_| points[rng.intn(points.len())]).collect();
        let mut sig = vec![Complex::default(); samples];
        let start = span as f64 * sps;
        for (n, dst) in sig.iter_mut().enumerate() {
            let mut sum = Complex::default();
            for (k, s) in syms.iter().enumerate() {
                let off = n as f64 - (k as f64 * sps - start);
                if off.abs() > span as f64 * sps {
                    continue;
                }
                sum += *s * Complex::new(rrc_lookup(off.abs() / sps), 0.0);
            }
            *dst = sum;
        }
        let rms = (sig.iter().map(|v| v.norm2()).sum::<f64>() / samples as f64)
            .sqrt()
            .max(1e-12);
        let scale = 4000.0 / rms;
        let noise = noise_frac * rms;
        let mut raw = Vec::with_capacity(samples * 4);
        for (n, v) in sig.iter().enumerate() {
            let ph = 2.0 * PI * foff * n as f64 / fs;
            let mut z = v.rotate(ph);
            if noise > 0.0 {
                z += Complex::new(rng.normal() * noise, rng.normal() * noise);
            }
            let re = (z.re * scale).round() as i16;
            let im = (z.im * scale).round() as i16;
            raw.extend_from_slice(&re.to_le_bytes());
            raw.extend_from_slice(&im.to_le_bytes());
        }
        raw
    }

    fn synth_cw(fs: f64, freq: f64, noise_frac: f64, samples: usize) -> Vec<u8> {
        let mut raw = Vec::with_capacity(samples * 4);
        for n in 0..samples {
            let ph = 2.0 * PI * freq * n as f64 / fs;
            let mut re = 3000.0 * ph.cos();
            let mut im = 3000.0 * ph.sin();
            if noise_frac > 0.0 {
                let nf = n as f64;
                re += 3000.0 * noise_frac * ((nf * 0.7).sin() + (nf * 1.9).sin());
                im += 3000.0 * noise_frac * ((nf * 0.4).cos() + (nf * 2.1).cos());
            }
            raw.extend_from_slice(&(re.round() as i16).to_le_bytes());
            raw.extend_from_slice(&(im.round() as i16).to_le_bytes());
        }
        raw
    }

    #[test]
    fn explicit_apsk_and_cw_selection() {
        let fs = 10e6;
        let rs = 1.25e6;
        for (name, order) in [("16apsk", 16usize), ("32apsk", 32usize)] {
            let raw = synth_apsk(name, fs, rs, 32768, 12000.0, 0.02, 200 + order as u64);
            let c = analyze_constellation(&raw, fs, SampleFormat::Sc16, name, 0.0).unwrap();
            assert_eq!(c.order, order, "{name}: order {}", c.order);
            assert_eq!(c.modulation, modulation_name(order));
            assert!(c.hint.is_empty(), "{name}: unexpected hint {:?}", c.hint);
            assert!(c.evm < 0.17, "{name}: EVM {}", c.evm);
            assert!(c.quality > 0.45, "{name}: quality {}", c.quality);
            assert!(
                c.counts.iter().all(|&n| n > 0),
                "{name}: counts {:?}",
                c.counts
            );
        }
        let raw = synth_cw(fs, 2300.0, 0.08, 65536);
        let c = analyze_constellation(&raw, fs, SampleFormat::Sc16, "cw", 0.0).unwrap();
        assert_eq!(c.order, 1);
        assert_eq!(c.modulation, "CW");
        assert!(c.hint.is_empty());
        assert!(c.quality > 0.45, "CW quality {}", c.quality);
        assert!(
            (c.offset_hz - 2300.0).abs() < 1000.0,
            "CW offset {}",
            c.offset_hz
        );
        assert!(normalize_mod_mode("16apsk").is_ok());
        assert!(normalize_mod_mode("32apsk").is_ok());
        assert!(normalize_mod_mode("cw").is_ok());
        assert!(normalize_mod_mode("auto").is_err());
    }

    #[test]
    fn mismatch_hint_and_snr() {
        let fs = 10e6;
        let rs = 1.25e6;
        let raw8 = synth_psk(8, fs, rs, 32768, 12e3, 0.015, 808);
        let good = analyze_constellation(&raw8, fs, SampleFormat::Sc16, "8psk", 0.0).unwrap();
        let wrong = analyze_constellation(&raw8, fs, SampleFormat::Sc16, "qpsk", 0.0).unwrap();
        assert_eq!(wrong.hint, "8PSK");
        assert!(wrong.quality < 0.6, "quality {}", wrong.quality);
        assert!(good.hint.is_empty(), "good hint {:?}", good.hint);
        assert!(good.quality > wrong.quality);
        assert!(good.snr_db >= 15.0 && wrong.snr_db > 0.0);
        let raw4 = synth_psk(4, fs, rs, 32768, 12e3, 0.01, 404);
        for mode in ["8psk", "16apsk", "32apsk"] {
            let c = analyze_constellation(&raw4, fs, SampleFormat::Sc16, mode, 0.0).unwrap();
            assert_eq!(c.hint, "QPSK", "mode {mode}");
            assert!(c.quality < 0.5, "mode {mode} quality {}", c.quality);
        }
        let raw16 = synth_apsk("16apsk", fs, 3e6, 131072, 800.0, 0.02, 1616);
        for (mode, want) in [("8psk", "16APSK"), ("qpsk", "16APSK")] {
            let c = analyze_constellation(&raw16, fs, SampleFormat::Sc16, mode, 0.0).unwrap();
            assert_eq!(c.hint, want, "mode {mode}");
        }
    }
}
