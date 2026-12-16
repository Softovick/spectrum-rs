use crate::core::SampleFormat;
use crate::fft::FftPlan;
use std::f64::consts::PI;
use std::ops::{Add, AddAssign, Mul, Sub};
use std::sync::LazyLock;

const CONSTELLATION_MAX_SYMS: usize = 2048;
const CONSTELLATION_TRACK_WIDTH: usize = 3;
const RRC_ALPHA: f64 = 0.35;
const RRC_SPAN: usize = 8;
const RRC_RES: usize = 256;

pub const MODULATION_MODES: [&str; 4] = ["auto", "qpsk", "8psk", "bpsk"];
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
    pub order: usize,
    pub auto: bool,
    pub confidence: f64,
    pub evm: f64,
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
        "" | "auto" => Ok("auto".to_string()),
        "bpsk" | "2psk" => Ok("bpsk".to_string()),
        "qpsk" | "4psk" => Ok("qpsk".to_string()),
        "8psk" => Ok("8psk".to_string()),
        _ => Err(format!(
            "unknown modulation {s:?} (use auto, bpsk, qpsk or 8psk)"
        )),
    }
}

pub fn parse_modcod(s: &str) -> Result<(String, String), String> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("auto") {
        return Ok(("auto".to_string(), String::new()));
    }
    let idx = s
        .find(['-', ' '])
        .ok_or_else(|| format!("invalid modcod {s:?} (use MOD-RATE, e.g. qpsk-1/4)"))?;
    let mod_mode = normalize_mod_mode(&s[..idx])?;
    if mod_mode == "auto" {
        return Err(format!(
            "invalid modcod {s:?} (use MOD-RATE, e.g. qpsk-1/4)"
        ));
    }
    let rate = s[idx + 1..].trim();
    if rate.is_empty() || rate.chars().any(char::is_whitespace) {
        return Err(format!("invalid modcod code rate in {s:?}"));
    }
    Ok((mod_mode, rate.to_string()))
}

pub fn mod_order(mode: &str) -> usize {
    match mode {
        "bpsk" => 2,
        "qpsk" => 4,
        "8psk" => 8,
        _ => 0,
    }
}

pub fn psk_name(order: usize) -> &'static str {
    match order {
        2 => "BPSK",
        4 => "QPSK",
        8 => "8PSK",
        _ => "?",
    }
}

pub fn constellation_modcod_text(
    mod_mode: &str,
    code_rate: &str,
    c: Option<&Constellation>,
) -> String {
    if mod_mode == "auto" {
        return match c {
            None => "AUTO".to_string(),
            Some(c) => {
                let m = psk_name(c.order);
                if code_rate.is_empty() {
                    format!("AUTO → {m}")
                } else {
                    format!("{m} {code_rate} (mod auto)")
                }
            }
        };
    }
    let m = psk_name(mod_order(mod_mode));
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
    if kgen > max_syms + 80 {
        kgen = max_syms + 80;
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

struct CarrierResult {
    points: Vec<Complex>,
    order: usize,
    evm: f64,
    rel_err: f64,
    counts: Vec<usize>,
    offset_hz: f64,
    valid: bool,
}

fn phase_coherence(y: &[Complex], m_order: usize) -> f64 {
    let klen = y.len();
    if klen < 16 {
        return 0.0;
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
    sum.abs() / klen as f64
}

fn select_carrier_order(y: &[Complex]) -> usize {
    let mut best_m = 2usize;
    let mut best_c = phase_coherence(y, best_m);
    for m in [4usize, 8] {
        let c = phase_coherence(y, m);
        if c > best_c * 1.15 + 0.005 {
            best_m = m;
            best_c = c;
        }
    }
    best_m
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
    let track_order = select_carrier_order(&symbols);
    let (rotated, offset_hz) = recover_points(&symbols, track_order, measured_rs);
    let eval_order = if mode == "auto" {
        track_order
    } else {
        mod_order(&mode)
    };
    let best = evaluate_points(&rotated, eval_order, offset_hz);
    let confidence = (1.0 - best.rel_err / 0.25).clamp(0.0, 1.0);
    Ok(Constellation {
        points: best.points,
        order: best.order,
        auto: mode == "auto",
        confidence,
        evm: best.evm,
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
    fn auto_detects_bpsk_qpsk_8psk() {
        let fs = 10e6;
        let rs = 1.25e6;
        let foff = 12e3;
        for order in [2usize, 4, 8] {
            let raw = synth_psk(order, fs, rs, 32768, foff, 0.015, 100 + order as u64);
            let c = analyze_constellation(&raw, fs, SampleFormat::Sc16, "auto", 0.0).unwrap();
            assert_eq!(c.order, order, "detected {} for {}", c.order, order);
            assert!(c.auto);
            assert!(c.evm < 0.16, "order {order} EVM {}", c.evm);
            assert!(
                c.confidence >= 0.35,
                "order {order} confidence {}",
                c.confidence
            );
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
    fn manual_mode_and_modcod() {
        let raw = synth_psk(8, 10e6, 1.25e6, 32768, -8e3, 0.01, 777);
        let c = analyze_constellation(&raw, 10e6, SampleFormat::Sc16, "8psk", 0.0).unwrap();
        assert!(!c.auto);
        assert_eq!(c.order, 8);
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
        assert!(parse_modcod("bad").is_err());
        assert!(normalize_mod_mode("16psk").is_err());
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
        let c = analyze_constellation(&raw, fs, SampleFormat::Sc16, "auto", 0.0).unwrap();
        assert!(c.direct);
        assert_eq!(c.order, 4);
        assert!(c.evm < 0.05);
    }
}
