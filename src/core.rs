use crate::fft::FftPlan;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SHAPE_FORMAT: &str = "antsdr-shape-v1";
pub const USB_URI: &str = "ip:192.168.2.1";
pub const FFT_SIZE: usize = 4096;
pub const BLOCK_SAMPLES: usize = 131072;
const SMOOTH_BINS: usize = 5;
const FULL_SCALE: f64 = 2048.0;
const MAX_SAVED_POINTS: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    Sc16,
    Cs8,
}

#[derive(Clone, Debug, Default)]
pub struct Metrics {
    pub level_db: f64,
    pub power_db: f64,
    pub noise_db: f64,
    pub snr_db: f64,
    pub center_offset_hz: f64,
    pub width_3_hz: Option<f64>,
    pub width_6_hz: Option<f64>,
    pub width_10_hz: Option<f64>,
    pub width_20_hz: Option<f64>,
    pub obw99_hz: Option<f64>,
}

pub struct Analysis {
    pub freq_hz: Vec<f64>,
    pub spectrum_db: Vec<f64>,
    pub metrics: Metrics,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Shape {
    pub format: String,
    pub created_unix: i64,
    pub center_hz: f64,
    pub sample_rate_hz: f64,
    pub track_bw_hz: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain_db: Option<f64>,
    pub fft_size: usize,
    pub level_db: f64,
    pub power_db: f64,
    pub noise_db: f64,
    pub snr_db: f64,
    pub center_offset_hz: f64,
    #[serde(default)]
    pub width_3db_hz: Option<f64>,
    #[serde(default)]
    pub width_6db_hz: Option<f64>,
    #[serde(default)]
    pub width_10db_hz: Option<f64>,
    #[serde(default)]
    pub width_20db_hz: Option<f64>,
    #[serde(default)]
    pub obw99_hz: Option<f64>,
    pub freq_offset_hz: Vec<f64>,
    pub spectrum_db: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Clone)]
pub struct ShapeEntry {
    pub path: PathBuf,
    pub shape: Shape,
}

pub struct Analyzer {
    plan: FftPlan,
    win: Vec<f64>,
    win_sum: f64,
    re: Vec<f64>,
    im: Vec<f64>,
    acc: Vec<f64>,
    shift: Vec<f64>,
    freq: Vec<f64>,
}

impl Analyzer {
    pub fn new(nfft: usize) -> Self {
        let mut win = vec![0.0; nfft];
        let mut win_sum = 0.0;
        for i in 0..nfft {
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (nfft - 1) as f64).cos();
            win[i] = w;
            win_sum += w * w;
        }
        Self {
            plan: FftPlan::new(nfft),
            win,
            win_sum,
            re: vec![0.0; nfft],
            im: vec![0.0; nfft],
            acc: vec![0.0; nfft],
            shift: vec![0.0; nfft],
            freq: vec![0.0; nfft],
        }
    }

    pub fn analyze_raw(
        &mut self,
        raw: &[u8],
        fs: f64,
        track_bw: f64,
        format: SampleFormat,
    ) -> Result<Analysis, String> {
        let nfft = self.plan.n;
        let bytes_per_sample = if format == SampleFormat::Cs8 { 2 } else { 4 };
        let total_samples = raw.len() / bytes_per_sample;
        let segs = total_samples / nfft;
        if segs == 0 {
            return Err("not enough samples for one FFT".to_string());
        }
        let df = fs / nfft as f64;
        self.acc.fill(0.0);
        for seg in 0..segs {
            let base = seg * nfft * bytes_per_sample;
            let mut sum_i = 0.0;
            let mut sum_q = 0.0;
            for i in 0..nfft {
                let (iv, qv) = match format {
                    SampleFormat::Cs8 => {
                        let off = base + i * 2;
                        (
                            (raw[off] as i8) as f64 * 16.0,
                            (raw[off + 1] as i8) as f64 * 16.0,
                        )
                    }
                    SampleFormat::Sc16 => {
                        let off = base + i * 4;
                        (
                            i16::from_le_bytes([raw[off], raw[off + 1]]) as f64,
                            i16::from_le_bytes([raw[off + 2], raw[off + 3]]) as f64,
                        )
                    }
                };
                self.re[i] = iv;
                self.im[i] = qv;
                sum_i += iv;
                sum_q += qv;
            }
            let mean_i = sum_i / nfft as f64;
            let mean_q = sum_q / nfft as f64;
            for i in 0..nfft {
                self.re[i] = (self.re[i] - mean_i) * self.win[i];
                self.im[i] = (self.im[i] - mean_q) * self.win[i];
            }
            self.plan.fft(&mut self.re, &mut self.im);
            for k in 0..nfft {
                self.acc[k] += self.re[k] * self.re[k] + self.im[k] * self.im[k];
            }
        }
        let norm = segs as f64 * nfft as f64 * self.win_sum * FULL_SCALE * FULL_SCALE * df;
        let half = nfft / 2;
        for j in 0..nfft {
            let k = (j + half) % nfft;
            self.shift[j] = self.acc[k] / norm;
            self.freq[j] = (j as f64 - half as f64) * df;
        }

        let lo = self.freq.partition_point(|&x| x < -track_bw / 2.0);
        let hi = self.freq.partition_point(|&x| x <= track_bw / 2.0);
        if hi.saturating_sub(lo) < 16 {
            return Err("tracking bandwidth too narrow for FFT resolution".to_string());
        }
        let track_freq: Vec<f64> = self.freq[lo..hi].to_vec();
        let mut track_lin: Vec<f64> = self.shift[lo..hi].to_vec();
        smooth_edge_clamped(&mut track_lin, SMOOTH_BINS);
        let track_db: Vec<f64> = track_lin
            .iter()
            .map(|&v| 10.0 * (v + 1e-300).log10())
            .collect();

        let edge = (track_db.len() / 10).max(1);
        let mut edge_vals: Vec<f64> = Vec::with_capacity(edge * 2);
        edge_vals.extend_from_slice(&track_db[..edge]);
        edge_vals.extend_from_slice(&track_db[track_db.len() - edge..]);
        let noise_db = median(edge_vals);
        let noise_lin = 10f64.powf(noise_db / 10.0);

        let mut peak_idx = 0usize;
        let mut peak_db = track_db[0];
        for (i, &v) in track_db.iter().enumerate() {
            if v > peak_db {
                peak_db = v;
                peak_idx = i;
            }
        }
        let mut m = Metrics {
            level_db: peak_db,
            noise_db,
            snr_db: peak_db - noise_db,
            power_db: -300.0,
            ..Default::default()
        };
        let mut bounds3: Option<(usize, usize)> = None;
        for level in [3i32, 6, 10, 20] {
            let thr = peak_db - level as f64;
            if thr <= noise_db + 1.0 {
                continue;
            }
            let mut l = peak_idx;
            while l > 0 && track_db[l - 1] >= thr {
                l -= 1;
            }
            let mut r = peak_idx;
            while r < track_db.len() - 1 && track_db[r + 1] >= thr {
                r += 1;
            }
            let w = track_freq[r] - track_freq[l];
            match level {
                3 => {
                    m.width_3_hz = Some(w);
                    bounds3 = Some((l, r));
                }
                6 => m.width_6_hz = Some(w),
                10 => m.width_10_hz = Some(w),
                20 => m.width_20_hz = Some(w),
                _ => {}
            }
        }
        if let Some((l, r)) = bounds3 {
            m.center_offset_hz = 0.5 * (track_freq[l] + track_freq[r]);
        } else {
            let mut sum_f = 0.0;
            let mut sum_p = 0.0;
            for (i, &v) in track_lin.iter().enumerate() {
                let net = v - noise_lin;
                if net > 0.0 {
                    sum_f += track_freq[i] * net;
                    sum_p += net;
                }
            }
            m.center_offset_hz = if sum_p > 0.0 {
                sum_f / sum_p
            } else {
                track_freq[peak_idx]
            };
        }

        let mut net = vec![0.0; track_lin.len()];
        let mut total_power = 0.0;
        for (i, &v) in track_lin.iter().enumerate() {
            let n = (v - noise_lin).max(0.0);
            net[i] = n;
            total_power += n;
        }
        if total_power > 0.0 {
            m.power_db = 10.0 * (total_power * df + 1e-300).log10();
            let mut i_lo = 0;
            let mut i_hi = net.len() - 1;
            let mut cum = 0.0;
            for (i, &n) in net.iter().enumerate() {
                cum += n;
                if cum >= 0.005 * total_power {
                    i_lo = i;
                    break;
                }
            }
            cum = 0.0;
            for (i, &n) in net.iter().enumerate() {
                cum += n;
                if cum >= 0.995 * total_power {
                    i_hi = i;
                    break;
                }
            }
            m.obw99_hz = Some(track_freq[i_hi] - track_freq[i_lo]);
        }

        // keep frequencies exactly in float; track_freq is moved into result
        Ok(Analysis {
            freq_hz: track_freq,
            spectrum_db: track_db,
            metrics: m,
        })
    }
}

fn smooth_edge_clamped(v: &mut [f64], width: usize) {
    if width <= 1 || v.is_empty() {
        return;
    }
    let width = if width % 2 == 0 { width + 1 } else { width };
    let half = width / 2;
    let src = v.to_vec();
    for i in 0..v.len() {
        let mut sum = 0.0;
        for d in -(half as isize)..=(half as isize) {
            let j = (i as isize + d).clamp(0, (v.len() - 1) as isize) as usize;
            sum += src[j];
        }
        v[i] = sum / width as f64;
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        0.5 * (v[n / 2 - 1] + v[n / 2])
    }
}

pub fn downsample(freq: &[f64], db: &[f64], max_points: usize) -> (Vec<f64>, Vec<f64>) {
    if freq.len() <= max_points {
        return (freq.to_vec(), db.to_vec());
    }
    let mut out_f = vec![0.0; max_points];
    let mut out_db = vec![0.0; max_points];
    for i in 0..max_points {
        let start = i * freq.len() / max_points;
        let mut end = (i + 1) * freq.len() / max_points;
        if end <= start {
            end = start + 1;
        }
        let end = end.min(freq.len());
        let mut sf = 0.0;
        let mut sp = 0.0;
        for j in start..end {
            sf += freq[j];
            sp += 10f64.powf(db[j] / 10.0);
        }
        let n = (end - start) as f64;
        out_f[i] = sf / n;
        out_db[i] = 10.0 * (sp / n + 1e-300).log10();
    }
    (out_f, out_db)
}

impl Shape {
    pub fn from_analysis(
        a: &Analysis,
        center_hz: f64,
        rate_hz: f64,
        track_bw_hz: f64,
        gain_db: Option<f64>,
        uri: Option<String>,
        created_unix: i64,
    ) -> Self {
        let (f, db) = downsample(&a.freq_hz, &a.spectrum_db, MAX_SAVED_POINTS);
        Self {
            format: SHAPE_FORMAT.to_string(),
            created_unix,
            center_hz,
            sample_rate_hz: rate_hz,
            track_bw_hz,
            gain_db,
            fft_size: FFT_SIZE,
            level_db: a.metrics.level_db,
            power_db: a.metrics.power_db,
            noise_db: a.metrics.noise_db,
            snr_db: a.metrics.snr_db,
            center_offset_hz: a.metrics.center_offset_hz,
            width_3db_hz: a.metrics.width_3_hz,
            width_6db_hz: a.metrics.width_6_hz,
            width_10db_hz: a.metrics.width_10_hz,
            width_20db_hz: a.metrics.width_20_hz,
            obw99_hz: a.metrics.obw99_hz,
            freq_offset_hz: f,
            spectrum_db: db,
            uri,
            label: None,
        }
    }
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn normalize_uri(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        return String::new();
    }
    if !s.contains(':') {
        format!("ip:{s}")
    } else {
        s.to_string()
    }
}

pub fn save_shape(path: &Path, s: &Shape) -> Result<(), String> {
    if s.freq_offset_hz.len() != s.spectrum_db.len() || s.freq_offset_hz.len() < 2 {
        return Err("invalid shape spectrum".to_string());
    }
    let data = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(
        ".antsdr-shape-{}-{}.tmp",
        std::process::id(),
        nanos
    ));
    fs::write(&tmp, &data).map_err(|e| e.to_string())?;
    let res = fs::rename(&tmp, path).map_err(|e| e.to_string());
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

pub fn load_shape(path: &Path) -> Result<Shape, String> {
    let data = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let s: Shape = serde_json::from_str(&data).map_err(|e| e.to_string())?;
    if s.format != SHAPE_FORMAT {
        return Err(format!("unsupported format {:?}", s.format));
    }
    if s.freq_offset_hz.len() != s.spectrum_db.len() || s.freq_offset_hz.len() < 2 {
        return Err("invalid spectrum arrays".to_string());
    }
    for i in 1..s.freq_offset_hz.len() {
        if s.freq_offset_hz[i] <= s.freq_offset_hz[i - 1] {
            return Err("spectrum frequencies are not ascending".to_string());
        }
    }
    Ok(s)
}

pub fn list_shapes(dir: &Path) -> Vec<ShapeEntry> {
    let mut entries = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for ent in rd.flatten() {
            let path = ent.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(shape) = load_shape(&path) {
                entries.push(ShapeEntry { path, shape });
            }
        }
    }
    entries.sort_by(|a, b| {
        a.shape
            .created_unix
            .cmp(&b.shape.created_unix)
            .then_with(|| a.path.cmp(&b.path))
    });
    entries
}

pub fn rolloff_idx(s: &Shape) -> Option<f64> {
    match (s.width_3db_hz, s.width_10db_hz) {
        (Some(w3), Some(w10)) if w3 > 0.0 => Some(w10 / w3),
        _ => None,
    }
}

fn norm_curve(s: &Shape) -> (Vec<f64>, Vec<f64>) {
    let max_db = s
        .spectrum_db
        .iter()
        .cloned()
        .fold(f64::NEG_INFINITY, f64::max);
    let x = s
        .freq_offset_hz
        .iter()
        .map(|&f| f - s.center_offset_hz)
        .collect();
    let y = s.spectrum_db.iter().map(|&v| v - max_db).collect();
    (x, y)
}

fn interp(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    let i = xs.partition_point(|&v| v < x);
    if i == 0 {
        return ys[0];
    }
    if i >= xs.len() {
        return ys[ys.len() - 1];
    }
    let (x0, x1) = (xs[i - 1], xs[i]);
    let t = (x - x0) / (x1 - x0);
    ys[i - 1] + t * (ys[i] - ys[i - 1])
}

pub fn shape_diff_curve(a: &Shape, b: &Shape, n: usize) -> Option<(Vec<f64>, Vec<f64>)> {
    let (xa, ya) = norm_curve(a);
    let (xb, yb) = norm_curve(b);
    let lo = xa[0].max(xb[0]);
    let hi = xa[xa.len() - 1].min(xb[xb.len() - 1]);
    if hi <= lo || n < 2 {
        return None;
    }
    let mut xs = vec![0.0; n];
    let mut diff = vec![0.0; n];
    for i in 0..n {
        let x = lo + (hi - lo) * i as f64 / (n - 1) as f64;
        xs[i] = x;
        diff[i] = interp(&xb, &yb, x) - interp(&xa, &ya, x);
    }
    Some((xs, diff))
}

pub struct CompareResult {
    pub delta_level: f64,
    pub delta_power: f64,
    pub delta_snr: f64,
    pub other_r: Option<f64>,
    pub delta_r: Option<f64>,
    pub shape_rms: Option<f64>,
    pub shape_max: Option<f64>,
}

pub fn compare_shapes(base: &Shape, other: &Shape) -> CompareResult {
    let base_r = rolloff_idx(base);
    let other_r = rolloff_idx(other);
    let delta_r = match (base_r, other_r) {
        (Some(a), Some(b)) => Some(b - a),
        _ => None,
    };
    let (shape_rms, shape_max) = match shape_diff_curve(base, other, 256) {
        Some((_, diff)) => {
            let mut sum = 0.0;
            let mut mx: f64 = 0.0;
            for &d in &diff {
                sum += d * d;
                mx = mx.max(d.abs());
            }
            (Some((sum / diff.len() as f64).sqrt()), Some(mx))
        }
        None => (None, None),
    };
    CompareResult {
        delta_level: other.level_db - base.level_db,
        delta_power: other.power_db - base.power_db,
        delta_snr: other.snr_db - base.snr_db,
        other_r,
        delta_r,
        shape_rms,
        shape_max,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synth_shape(alpha: f64) -> Shape {
        let rs = 5e6;
        let n = 512;
        let bw = 8e6;
        let mut f = vec![0.0; n];
        let mut db = vec![0.0; n];
        for i in 0..n {
            let x = -bw / 2.0 + bw * i as f64 / (n - 1) as f64;
            f[i] = x;
            let a = x.abs();
            let h = if a <= (1.0 - alpha) * rs / 2.0 {
                1.0
            } else if a <= (1.0 + alpha) * rs / 2.0 {
                0.5 * (1.0
                    + (std::f64::consts::PI / (alpha * rs) * (a - (1.0 - alpha) * rs / 2.0)).cos())
            } else {
                1e-8
            };
            db[i] = 10.0 * h.log10();
        }
        Shape {
            format: SHAPE_FORMAT.to_string(),
            created_unix: 0,
            center_hz: 950e6,
            sample_rate_hz: 20e6,
            track_bw_hz: bw,
            gain_db: None,
            fft_size: FFT_SIZE,
            level_db: 0.0,
            power_db: 0.0,
            noise_db: -100.0,
            snr_db: 100.0,
            center_offset_hz: 0.0,
            width_3db_hz: Some(rs),
            width_6db_hz: None,
            width_10db_hz: Some(rs * (1.0 + 0.5 * alpha)),
            width_20db_hz: None,
            obw99_hz: Some(rs * (1.0 + alpha)),
            freq_offset_hz: f,
            spectrum_db: db,
            uri: None,
            label: None,
        }
    }

    #[test]
    fn normalizes_uri() {
        assert_eq!(normalize_uri("192.168.2.1"), "ip:192.168.2.1");
        assert_eq!(normalize_uri(" 192.168.1.10 "), "ip:192.168.1.10");
        assert_eq!(normalize_uri("ip:192.168.1.10"), "ip:192.168.1.10");
        assert_eq!(normalize_uri("usb:"), "usb:");
        assert_eq!(normalize_uri(""), "");
    }

    #[test]
    fn shape_difference_grows_with_rolloff_change() {
        let a = synth_shape(0.20);
        let b = synth_shape(0.35);
        let same = compare_shapes(&a, &a);
        let diff = compare_shapes(&a, &b);
        assert!(same.shape_rms.unwrap() < 1e-9);
        assert!(diff.shape_rms.unwrap() > 0.5);
        assert!(diff.delta_r.unwrap() > 0.0);
    }

    #[test]
    fn analyzes_hackrf_cs8_tone() {
        const RATE: f64 = 20e6;
        const TONE_HZ: f64 = 1e6;
        let nfft = FFT_SIZE;
        let blocks = 8;
        let mut raw = vec![0u8; blocks * nfft * 2];
        for i in 0..blocks * nfft {
            let ph = 2.0 * std::f64::consts::PI * TONE_HZ * i as f64 / RATE;
            raw[i * 2] = (64.0 * ph.cos()) as i8 as u8;
            raw[i * 2 + 1] = (64.0 * ph.sin()) as i8 as u8;
        }
        let mut analyzer = Analyzer::new(nfft);
        let an = analyzer
            .analyze_raw(&raw, RATE, 4e6, SampleFormat::Cs8)
            .expect("analyze CS8");
        assert!((an.metrics.center_offset_hz - TONE_HZ).abs() < 20e3);
        assert!(an.metrics.snr_db > 30.0);
        assert!(an.metrics.power_db > -10.0 && an.metrics.power_db < 10.0);
    }
}
