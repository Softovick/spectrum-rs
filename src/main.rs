mod constellation;
mod core;
mod fft;
mod iio;
mod ui;

use std::env;
use std::io::{self, BufRead, IsTerminal};
use std::path::PathBuf;
use std::process;

fn version() -> &'static str {
    option_env!("SPECTRUM_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

fn usage() {
    println!("Usage: spectrum-rs [live] [flags]");
    println!("       spectrum-rs compare [--dir DIR] [files...]");
    println!("       spectrum-rs --version");
    println!();
    println!("Live flags:");
    println!("  --device NAME      radio backend: antsdr (default) or hackrf");
    println!("  --hackrf           use HackRF USB backend (same as --device hackrf)");
    println!("  --uri URI          libiio URI of ANTSDR (default: ip:192.168.1.10)");
    println!("  --usb              use ANTSDR USB RNDIS URI ip:192.168.2.1");
    println!("  --freq HZ          initial RX LO frequency (default: 950000000)");
    println!(
        "  --rate HZ          sample rate (ANTSDR default 20 MHz; HackRF default 10 MHz, range 2..20 MHz)"
    );
    println!("  --track-bw HZ      initial tracking bandwidth (default: 8000000)");
    println!("  --bw HZ            analog/baseband bandwidth (default: min(rate, 40 MHz))");
    println!("  --gain DB          manual RX gain, ANTSDR only (optional)");
    println!("  --lna DB           HackRF RX LNA gain 0..40, step 8 (default: 0)");
    println!("  --vga DB           HackRF RX VGA gain 0..62, step 2 (default: 0)");
    println!("  --amp              enable HackRF RF amplifier");
    println!(
        "  --mod MODE         constellation modulation: bpsk, qpsk, 8psk, 16apsk, 32apsk or cw"
    );
    println!("  --modcod MOD-RATE  optional modcod for constellation view (e.g. qpsk-1/4)");
    println!("  --symbol-rate HZ   symbol rate for constellation view (0 = auto)");
    println!("  --refresh-ms MS    TUI analysis refresh interval, 100..10000 (default: 250)");
    println!("  --dir DIR          directory for saved shapes and comparison (default: .)");
    println!("  --tools-dir DIR    directory containing iio_readdev/iio_attr/hackrf_transfer");
}

fn require_value(args: &[String], i: &mut usize, name: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| format!("missing value for {name}"))
}

fn parse_f64(s: &str, name: &str) -> Result<f64, String> {
    s.parse::<f64>().map_err(|_| format!("invalid {name}: {s}"))
}

fn run_live(args: &[String]) -> Result<(), String> {
    let mut device = "antsdr".to_string();
    let mut conn_explicit = false;
    let mut hackrf_flag = false;
    let mut uri = "ip:192.168.1.10".to_string();
    let mut freq = 950e6;
    let mut rate = 20e6;
    let mut rate_explicit = false;
    let mut track_bw = 8e6;
    let mut bw = 0.0;
    let mut gain: Option<f64> = None;
    let mut lna = 0.0;
    let mut vga = 0.0;
    let mut amp = false;
    let mut mod_flag = "qpsk".to_string();
    let mut modcod_flag = "auto".to_string();
    let mut mod_explicit = false;
    let mut modcod_explicit = false;
    let mut symbol_rate = 0.0;
    let mut refresh_ms = 250u64;
    let mut dir = PathBuf::from(".");
    let mut tools_dir: Option<String> = None;
    let mut usb = false;
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        let (key, inline_val) = match a.split_once('=') {
            Some((k, v)) => (k, Some(v.to_string())),
            None => (a.as_str(), None),
        };
        let mut take = |name: &str| -> Result<String, String> {
            match &inline_val {
                Some(v) => Ok(v.clone()),
                None => require_value(args, &mut i, name),
            }
        };
        match key {
            "-h" | "--help" => {
                usage();
                return Ok(());
            }
            "--device" => {
                device = take("--device")?;
                conn_explicit = true;
            }
            "--hackrf" => {
                hackrf_flag = true;
                conn_explicit = true;
            }
            "--uri" => {
                uri = take("--uri")?;
                conn_explicit = true;
            }
            "--usb" => {
                usb = true;
                conn_explicit = true;
            }
            "--freq" => freq = parse_f64(&take("--freq")?, "--freq")?,
            "--rate" => {
                rate = parse_f64(&take("--rate")?, "--rate")?;
                rate_explicit = true;
            }
            "--track-bw" => track_bw = parse_f64(&take("--track-bw")?, "--track-bw")?,
            "--bw" => bw = parse_f64(&take("--bw")?, "--bw")?,
            "--gain" => gain = Some(parse_f64(&take("--gain")?, "--gain")?),
            "--lna" => lna = parse_f64(&take("--lna")?, "--lna")?,
            "--vga" => vga = parse_f64(&take("--vga")?, "--vga")?,
            "--amp" => {
                amp = match inline_val.as_deref() {
                    Some("0" | "false" | "off") => false,
                    _ => true,
                };
            }
            "--mod" => {
                mod_flag = take("--mod")?;
                mod_explicit = true;
            }
            "--modcod" => {
                modcod_flag = take("--modcod")?;
                modcod_explicit = true;
            }
            "--symbol-rate" => symbol_rate = parse_f64(&take("--symbol-rate")?, "--symbol-rate")?,
            "--refresh-ms" => {
                refresh_ms = take("--refresh-ms")?
                    .parse::<u64>()
                    .map_err(|_| "invalid --refresh-ms".to_string())?
            }
            "--dir" => dir = PathBuf::from(take("--dir")?),
            "--tools-dir" => tools_dir = Some(take("--tools-dir")?),
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }
    let mut mod_mode = constellation::normalize_mod_mode(&mod_flag)?;
    let mut code_rate = String::new();
    if modcod_explicit
        && !modcod_flag.trim().is_empty()
        && !modcod_flag.trim().eq_ignore_ascii_case("auto")
    {
        let (mc_mod, mc_rate) = constellation::parse_modcod(&modcod_flag)?;
        if mod_explicit && mod_mode != mc_mod {
            return Err(format!(
                "conflicting --mod {mod_mode} and --modcod {modcod_flag}"
            ));
        }
        mod_mode = mc_mod;
        code_rate = mc_rate;
    }
    let mut device = iio::parse_device(&device)?;
    if hackrf_flag {
        device = iio::DEVICE_HACKRF.to_string();
    }
    if usb {
        uri = core::USB_URI.to_string();
    }
    if !conn_explicit && iio::detect_hackrf(tools_dir.as_deref()) {
        device = iio::DEVICE_HACKRF.to_string();
    }
    if device == iio::DEVICE_HACKRF && !rate_explicit {
        rate = 10e6;
    }
    if rate <= 0.0 {
        return Err("--rate must be > 0".to_string());
    }
    if freq <= 0.0 {
        return Err("--freq must be > 0".to_string());
    }
    if symbol_rate < 0.0 || (symbol_rate > 0.0 && symbol_rate > rate) {
        return Err("--symbol-rate must be 0 (auto) or in (0, --rate]".to_string());
    }
    if !(100..=10000).contains(&refresh_ms) {
        return Err("--refresh-ms must be in 100..10000".to_string());
    }
    let mut bw_hz = if bw == 0.0 { rate.min(40e6) } else { bw };
    if device == iio::DEVICE_HACKRF {
        bw_hz = iio::nearest_hackrf_bw(bw_hz.min(28e6));
        if gain.is_some() {
            return Err("--gain is for ANTSDR; use --lna/--vga/--amp for HackRF".to_string());
        }
        uri = iio::HACKRF_URI.to_string();
    } else {
        bw_hz = bw_hz.min(56e6);
    }
    let tb = track_bw.clamp(500e3, rate);
    let cfg = iio::RadioConfig {
        device,
        uri,
        center_hz: freq,
        rate_hz: rate,
        bw_hz,
        gain_db: gain,
        lna_db: lna,
        vga_db: vga,
        amp,
        tools_dir,
    };
    let mut init_err: Option<String> = None;
    let stream = if let Err(e) = iio::apply_device_config(&cfg) {
        init_err = Some(e);
        None
    } else {
        match iio::start_stream(&cfg) {
            Ok(s) => Some(s),
            Err(e) => {
                init_err = Some(e);
                None
            }
        }
    };
    let mut app = ui::App::new(
        cfg,
        dir,
        tb,
        stream,
        rate_explicit,
        mod_mode,
        code_rate,
        symbol_rate,
        refresh_ms,
    );
    if let Some(e) = init_err {
        app.show_connect_error(e);
    }
    let terminal = ratatui::init();
    let res = ui::run_tui(terminal, app);
    ratatui::restore();
    res
}

fn truncate_name(s: &str, width: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= width {
        return s.to_string();
    }
    if width <= 1 {
        return chars[..width].iter().collect();
    }
    let mut out: String = chars[..width - 1].iter().collect();
    out.push('…');
    out
}

fn fmt_opt(v: Option<f64>, scale: f64, digits: usize) -> String {
    match v {
        Some(x) => format!("{:.*}", digits, x / scale),
        None => "n/a".to_string(),
    }
}

fn run_compare(args: &[String]) -> Result<(), String> {
    let mut dir = PathBuf::from(".");
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "-h" || a == "--help" {
            usage();
            return Ok(());
        }
        if a == "--dir" || a == "-d" {
            i += 1;
            dir = PathBuf::from(args.get(i).ok_or("missing value for --dir")?);
        } else if let Some(v) = a.strip_prefix("--dir=") {
            dir = PathBuf::from(v);
        } else if a.starts_with('-') {
            return Err(format!("unknown argument: {a}"));
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    let entries: Vec<core::ShapeEntry> = if files.is_empty() {
        core::list_shapes(&dir)
    } else {
        let mut v = Vec::new();
        for f in files {
            let path = PathBuf::from(&f);
            let shape = core::load_shape(&path).map_err(|e| format!("{f}: {e}"))?;
            v.push(core::ShapeEntry { path, shape });
        }
        v
    };
    if entries.is_empty() {
        return Err(format!("no saved shape files found in {}", dir.display()));
    }
    let base = &entries[0];
    let base_name = base
        .path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    println!("baseline: {base_name}\n");
    let header = format!(
        "{:<28} {:>9} {:>9} {:>7} {:>8} {:>8} {:>8} {:>8} {:>8} {:>7} {:>8} {:>8} {:>7} {:>12}",
        "file",
        "Level",
        "Power",
        "SNR",
        "w3 MHz",
        "w6 MHz",
        "w10 MHz",
        "w20 MHz",
        "OBW MHz",
        "R10",
        "dLevel",
        "dPower",
        "dSNR",
        "dR / Shape"
    );
    println!("{header}");
    println!("{}", "-".repeat(header.len()));
    for e in &entries {
        let cmp = core::compare_shapes(&base.shape, &e.shape);
        let r10 = cmp
            .other_r
            .map(|v| format!("{:.3}", v))
            .unwrap_or_else(|| "n/a".into());
        let dr = cmp
            .delta_r
            .map(|v| format!("{:+.3}", v))
            .unwrap_or_else(|| "n/a".into());
        let shape_d = cmp
            .shape_rms
            .map(|v| format!("{:.2}", v))
            .unwrap_or_else(|| "n/a".into());
        let name = e
            .path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        println!(
            "{:<28} {:>9.2} {:>9.2} {:>7.2} {:>8} {:>8} {:>8} {:>8} {:>8} {:>7} {:+8.2} {:+8.2} {:+8.2} {} / {}",
            truncate_name(&name, 28),
            e.shape.level_db,
            e.shape.power_db,
            e.shape.snr_db,
            fmt_opt(e.shape.width_3db_hz, 1e6, 3),
            fmt_opt(e.shape.width_6db_hz, 1e6, 3),
            fmt_opt(e.shape.width_10db_hz, 1e6, 3),
            fmt_opt(e.shape.width_20db_hz, 1e6, 3),
            fmt_opt(e.shape.obw99_hz, 1e6, 3),
            r10,
            cmp.delta_level,
            cmp.delta_power,
            cmp.delta_snr,
            dr,
            shape_d
        );
    }
    println!(
        "\nDelta columns are relative to the baseline; Shape is RMS spectral difference in dB."
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() == 1
        && matches!(
            args[0].as_str(),
            "--version" | "-version" | "version" | "-V"
        )
    {
        println!("spectrum-rs {}", version());
        return;
    }
    if args.first().map(|s| s.as_str()) == Some("compare") {
        if let Err(e) = run_compare(&args[1..]) {
            eprintln!("error: {e}");
            process::exit(1);
        }
        return;
    }
    if should_auto_terminal(&args) && relaunch_in_terminal() {
        return;
    }
    let res = run_live(&args);
    if let Err(e) = res {
        eprintln!("error: {e}");
        maybe_pause();
        process::exit(1);
    }
}

// On Linux a raw binary has no terminal when double-clicked in a file manager.
// Detect that case and reopen ourselves inside a terminal emulator.
fn should_auto_terminal(args: &[String]) -> bool {
    if cfg!(windows)
        || env::var_os("ANTSDR_TUI_TERMINAL").is_some()
        || (io::stdin().is_terminal() && io::stdout().is_terminal())
    {
        return false;
    }
    if env::var_os("DISPLAY").is_none() && env::var_os("WAYLAND_DISPLAY").is_none() {
        return false;
    }
    !args.iter().any(|a| a == "-h" || a == "--help")
}

fn relaunch_in_terminal() -> bool {
    let Ok(self_exe) = env::current_exe() else {
        return false;
    };
    let specs: [(&str, &[&str]); 8] = [
        ("x-terminal-emulator", &["-e"]),
        ("konsole", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("kitty", &["--"]),
        ("alacritty", &["-e"]),
        ("xfce4-terminal", &["-x"]),
        ("xterm", &["-e"]),
        ("foot", &["--"]),
    ];
    for (term, pre) in specs {
        let mut cmd = process::Command::new(term);
        cmd.args(pre)
            .arg(&self_exe)
            .args(env::args().skip(1))
            .env("ANTSDR_TUI_TERMINAL", "1");
        if cmd.spawn().is_ok() {
            return true;
        }
    }
    false
}

// Keep the console open on startup errors when launched by double-click.
fn maybe_pause() {
    if env::var_os("ANTSDR_NO_PAUSE").is_some() || !io::stdin().is_terminal() {
        return;
    }
    eprintln!("Press Enter to exit...");
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
}
