use crate::core::BLOCK_SAMPLES;
use std::env;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const DEVICE_ANTSDR: &str = "antsdr";
pub const DEVICE_HACKRF: &str = "hackrf";
pub const HACKRF_URI: &str = "hackrf";

const IIO_BLOCK_BYTES: usize = BLOCK_SAMPLES * 4;
const HACKRF_BLOCK_BYTES: usize = BLOCK_SAMPLES * 2;
const HACKRF_FILTER_BWS: [f64; 16] = [
    1.75e6, 2.5e6, 3.5e6, 5.0e6, 5.5e6, 6.0e6, 7.0e6, 8.0e6, 9.0e6, 10.0e6, 12.0e6, 14.0e6, 15.0e6,
    20.0e6, 24.0e6, 28.0e6,
];

#[derive(Clone)]
pub struct RadioConfig {
    pub device: String,
    pub uri: String,
    pub center_hz: f64,
    pub rate_hz: f64,
    pub bw_hz: f64,
    pub gain_db: Option<f64>,
    pub lna_db: f64,
    pub vga_db: f64,
    pub amp: bool,
    pub tools_dir: Option<String>,
}

pub fn parse_device(s: &str) -> Result<String, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "" | DEVICE_ANTSDR => Ok(DEVICE_ANTSDR.to_string()),
        DEVICE_HACKRF => Ok(DEVICE_HACKRF.to_string()),
        other => Err(format!("unknown device {other:?} (use antsdr or hackrf)")),
    }
}

pub fn nearest_hackrf_bw(hz: f64) -> f64 {
    let hz = if hz <= 0.0 { 20e6 } else { hz };
    let mut best = HACKRF_FILTER_BWS[0];
    for &v in &HACKRF_FILTER_BWS[1..] {
        if (hz - v).abs() < (hz - best).abs() {
            best = v;
        }
    }
    best
}

pub fn detect_hackrf(tools_dir: Option<&str>) -> bool {
    let Ok(tool) = resolve_tool("hackrf_info", tools_dir) else {
        return false;
    };
    let Ok(mut child) = Command::new(tool)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if start.elapsed() > Duration::from_millis(1500) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return false,
        }
    }
}

pub fn resolve_tool(name: &str, tools_dir: Option<&str>) -> Result<PathBuf, String> {
    let mut candidates = vec![name.to_string()];
    if cfg!(windows) {
        candidates.insert(0, format!("{name}.exe"));
    }
    if let Some(dir) = tools_dir {
        for c in &candidates {
            let p = PathBuf::from(dir).join(c);
            if p.is_file() {
                return Ok(p);
            }
        }
        return Err(format!("{name} not found in --tools-dir {dir:?}"));
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            for c in &candidates {
                let p = dir.join(c);
                if p.is_file() {
                    return Ok(p);
                }
            }
        }
    }
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            for c in &candidates {
                let p = dir.join(c);
                if p.is_file() {
                    return Ok(p);
                }
            }
        }
    }
    Err(format!(
        "{name} not found in PATH (install required tools or pass --tools-dir)"
    ))
}

fn run_tool(tool: &PathBuf, args: &[String]) -> Result<String, String> {
    let out = Command::new(tool)
        .args(args)
        .output()
        .map_err(|e| format!("{}: {e}", tool.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let msg = if !err.is_empty() {
            err
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit status {}", out.status)
        };
        let base = tool.file_name().and_then(|s| s.to_str()).unwrap_or("tool");
        return Err(format!("{base}: {msg}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn validate_hackrf_config(cfg: &RadioConfig) -> Result<(), String> {
    if cfg.rate_hz < 2e6 || cfg.rate_hz > 20e6 {
        return Err(format!(
            "HackRF sample rate {:.3} MHz out of range 2..20 MHz",
            cfg.rate_hz / 1e6
        ));
    }
    if cfg.center_hz < 1e6 || cfg.center_hz > 6000e6 {
        return Err(format!(
            "HackRF frequency {:.3} MHz out of supported range 1..6000 MHz",
            cfg.center_hz / 1e6
        ));
    }
    if !(0.0..=40.0).contains(&cfg.lna_db) {
        return Err(format!(
            "HackRF LNA gain {:.1} dB out of range 0..40",
            cfg.lna_db
        ));
    }
    if !(0.0..=62.0).contains(&cfg.vga_db) {
        return Err(format!(
            "HackRF VGA gain {:.1} dB out of range 0..62",
            cfg.vga_db
        ));
    }
    resolve_tool("hackrf_transfer", cfg.tools_dir.as_deref())?;
    Ok(())
}

pub fn apply_device_config(cfg: &RadioConfig) -> Result<(), String> {
    if cfg.device == DEVICE_HACKRF {
        return validate_hackrf_config(cfg);
    }
    let tool = resolve_tool("iio_attr", cfg.tools_dir.as_deref())?;
    let mut steps: Vec<Vec<String>> = vec![
        vec![
            "-u".into(),
            cfg.uri.clone(),
            "-o".into(),
            "-c".into(),
            "ad9361-phy".into(),
            "altvoltage0".into(),
            "frequency".into(),
            format!("{:.0}", cfg.center_hz),
        ],
        vec![
            "-u".into(),
            cfg.uri.clone(),
            "-i".into(),
            "-c".into(),
            "ad9361-phy".into(),
            "voltage0".into(),
            "sampling_frequency".into(),
            format!("{:.0}", cfg.rate_hz),
        ],
        vec![
            "-u".into(),
            cfg.uri.clone(),
            "-c".into(),
            "cf-ad9361-lpc".into(),
            "voltage0".into(),
            "sampling_frequency".into(),
            format!("{:.0}", cfg.rate_hz),
        ],
        vec![
            "-u".into(),
            cfg.uri.clone(),
            "-i".into(),
            "-c".into(),
            "ad9361-phy".into(),
            "voltage0".into(),
            "rf_bandwidth".into(),
            format!("{:.0}", cfg.bw_hz),
        ],
    ];
    if let Some(g) = cfg.gain_db {
        steps.push(vec![
            "-u".into(),
            cfg.uri.clone(),
            "-i".into(),
            "-c".into(),
            "ad9361-phy".into(),
            "voltage0".into(),
            "gain_control_mode".into(),
            "manual".into(),
        ]);
        steps.push(vec![
            "-u".into(),
            cfg.uri.clone(),
            "-i".into(),
            "-c".into(),
            "ad9361-phy".into(),
            "voltage0".into(),
            "hardwaregain".into(),
            format!("{g:.1}"),
        ]);
    }
    for step in steps {
        run_tool(&tool, &step)?;
    }
    Ok(())
}

pub fn set_frequency(cfg: &RadioConfig, hz: f64) -> Result<(), String> {
    if cfg.device == DEVICE_HACKRF {
        return Err("HackRF retunes by restarting the stream".to_string());
    }
    let tool = resolve_tool("iio_attr", cfg.tools_dir.as_deref())?;
    let args: Vec<String> = vec![
        "-u".into(),
        cfg.uri.clone(),
        "-o".into(),
        "-c".into(),
        "ad9361-phy".into(),
        "altvoltage0".into(),
        "frequency".into(),
        format!("{hz:.0}"),
    ];
    run_tool(&tool, &args)?;
    Ok(())
}

pub fn set_gain(cfg: &RadioConfig) -> Result<(), String> {
    if cfg.device == DEVICE_HACKRF {
        return Err("HackRF gain applies by restarting the stream".to_string());
    }
    let tool = resolve_tool("iio_attr", cfg.tools_dir.as_deref())?;
    let mode = if cfg.gain_db.is_some() {
        "manual"
    } else {
        "slow_attack"
    };
    run_tool(
        &tool,
        &[
            "-u".into(),
            cfg.uri.clone(),
            "-i".into(),
            "-c".into(),
            "ad9361-phy".into(),
            "voltage0".into(),
            "gain_control_mode".into(),
            mode.into(),
        ],
    )?;
    if let Some(g) = cfg.gain_db {
        run_tool(
            &tool,
            &[
                "-u".into(),
                cfg.uri.clone(),
                "-i".into(),
                "-c".into(),
                "ad9361-phy".into(),
                "voltage0".into(),
                "hardwaregain".into(),
                format!("{g:.1}"),
            ],
        )?;
    }
    Ok(())
}

struct SharedInner {
    data: Vec<u8>,
    seq: u64,
    err: Option<String>,
}

pub struct SharedBlock {
    inner: Mutex<SharedInner>,
}

impl SharedBlock {
    fn new(block_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(SharedInner {
                data: vec![0u8; block_bytes],
                seq: 0,
                err: None,
            }),
        }
    }

    /// Copies the latest IQ block into dst when seq changed. Returns (seq, changed, err).
    pub fn snapshot(&self, last_seq: u64, dst: &mut Vec<u8>) -> (u64, bool, Option<String>) {
        let inner = self.inner.lock().unwrap();
        if inner.seq != last_seq {
            dst.resize(inner.data.len(), 0);
            dst.copy_from_slice(&inner.data);
        }
        (inner.seq, inner.seq != last_seq, inner.err.clone())
    }

    pub fn error(&self) -> Option<String> {
        self.inner.lock().unwrap().err.clone()
    }
}

pub struct Stream {
    child: Child,
    shared: Arc<SharedBlock>,
}

impl Stream {
    pub fn shared(&self) -> Arc<SharedBlock> {
        Arc::clone(&self.shared)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            // hackrf_transfer closes USB cleanly on SIGTERM; SIGKILL can leave the
            // device busy for the next start.
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGTERM);
            }
            for _ in 0..40 {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn start_process_stream(
    tool: &PathBuf,
    args: &[String],
    block_bytes: usize,
) -> Result<Stream, String> {
    let mut child = Command::new(tool)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("start {}: {e}", tool.display()))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("{} has no stdout pipe", tool.display()))?;
    let mut stderr = child.stderr.take();
    let stderr_thread = thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = stderr.take() {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });
    let shared = Arc::new(SharedBlock::new(block_bytes));
    let shared2 = Arc::clone(&shared);
    thread::spawn(move || {
        let mut buf = vec![0u8; block_bytes];
        loop {
            match stdout.read_exact(&mut buf) {
                Ok(()) => {
                    let mut inner = shared2.inner.lock().unwrap();
                    inner.data.copy_from_slice(&buf);
                    inner.seq += 1;
                }
                Err(e) => {
                    let detail = stderr_thread.join().unwrap_or_default().trim().to_string();
                    let msg = if detail.is_empty() {
                        e.to_string()
                    } else {
                        detail
                    };
                    let mut inner = shared2.inner.lock().unwrap();
                    inner.err = Some(format!("IQ stream stopped / поток остановлен: {msg}"));
                    break;
                }
            }
        }
    });
    Ok(Stream { child, shared })
}

fn start_antsdr_stream(cfg: &RadioConfig) -> Result<Stream, String> {
    let tool = resolve_tool("iio_readdev", cfg.tools_dir.as_deref())?;
    let args: Vec<String> = [
        "-u",
        &cfg.uri,
        "-b",
        "65536",
        "-s",
        "0",
        "cf-ad9361-lpc",
        "voltage0",
        "voltage1",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    start_process_stream(&tool, &args, IIO_BLOCK_BYTES)
}

fn start_hackrf_stream(cfg: &RadioConfig) -> Result<Stream, String> {
    validate_hackrf_config(cfg)?;
    let tool = resolve_tool("hackrf_transfer", cfg.tools_dir.as_deref())?;
    let args: Vec<String> = vec![
        "-r".into(),
        "-".into(),
        "-f".into(),
        format!("{:.0}", cfg.center_hz),
        "-s".into(),
        format!("{:.0}", cfg.rate_hz),
        "-l".into(),
        format!("{:.0}", cfg.lna_db),
        "-g".into(),
        format!("{:.0}", cfg.vga_db),
        "-a".into(),
        if cfg.amp { "1".into() } else { "0".into() },
        "-b".into(),
        format!("{:.0}", nearest_hackrf_bw(cfg.bw_hz)),
    ];
    let mut last_err = None;
    for _ in 0..3 {
        let stream = start_process_stream(&tool, &args, HACKRF_BLOCK_BYTES)?;
        thread::sleep(Duration::from_millis(500));
        if let Some(msg) = stream.shared.error() {
            drop(stream);
            last_err = Some(msg);
            thread::sleep(Duration::from_millis(200));
            continue;
        }
        return Ok(stream);
    }
    Err(last_err.unwrap_or_else(|| "hackrf_transfer failed to start".to_string()))
}

pub fn start_stream(cfg: &RadioConfig) -> Result<Stream, String> {
    if cfg.device == DEVICE_HACKRF {
        start_hackrf_stream(cfg)
    } else {
        start_antsdr_stream(cfg)
    }
}
