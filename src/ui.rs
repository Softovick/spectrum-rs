use crate::constellation::{
    CODE_RATE_LIST, Constellation, MODULATION_MODES, analyze_constellation,
    constellation_modcod_text, mod_order, modulation_name,
};
use crate::core::{
    Analysis, Analyzer, FFT_SIZE, SampleFormat, ShapeEntry, USB_URI, compare_shapes, list_shapes,
    normalize_uri, save_shape, shape_diff_curve,
};
use crate::iio::{
    DEVICE_ANTSDR, DEVICE_HACKRF, HACKRF_URI, RadioConfig, SharedBlock, Stream,
    apply_device_config, detect_hackrf, nearest_hackrf_bw, set_frequency, set_gain, start_stream,
};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::{DefaultTerminal, Frame};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq)]
enum ViewMode {
    Live,
    Compare,
    Constellation,
}

#[derive(Clone)]
struct ConnItem {
    label: String,
    device: String,
    uri: String,
    detected: bool,
    manual: bool,
}

pub struct App {
    pub uri: String,
    pub tools_dir: Option<String>,
    device: String,
    pub dir: PathBuf,
    center_hz: f64,
    step_hz: f64,
    rate_hz: f64,
    rate_explicit: bool,
    bw_hz: f64,
    track_bw_hz: f64,
    gain_db: Option<f64>,
    lna_db: f64,
    vga_db: f64,
    amp: bool,
    mod_mode: String,
    code_rate: String,
    symbol_rate_hz: f64,
    sym_input: String,
    refresh_ms: u64,
    shared: Option<std::sync::Arc<SharedBlock>>,
    analyzer: Analyzer,
    raw_buf: Vec<u8>,
    last_seq: u64,
    analysis: Option<Analysis>,
    constellation: Option<Constellation>,
    stream_err: Option<String>,
    status: String,
    status_err: bool,
    mode: ViewMode,
    show_legend: bool,
    editing_conn: bool,
    selecting_cons: bool,
    editing_gain: bool,
    editing_sym: bool,
    gain_sel: usize,
    orig_gain_db: Option<f64>,
    orig_lna_db: f64,
    orig_vga_db: f64,
    orig_amp: bool,
    cons_menu_rate: bool,
    cons_menu_sel: usize,
    conn_manual: bool,
    conn_items: Vec<ConnItem>,
    conn_sel: usize,
    uri_input: String,
    shapes: Vec<ShapeEntry>,
    sel: usize,
    base: usize,
    should_quit: bool,
    pub _stream: Option<Stream>,
}

impl App {
    pub fn new(
        cfg: RadioConfig,
        dir: PathBuf,
        track_bw_hz: f64,
        stream: Option<Stream>,
        rate_explicit: bool,
        mod_mode: String,
        code_rate: String,
        symbol_rate_hz: f64,
        refresh_ms: u64,
    ) -> Self {
        let shared = stream.as_ref().map(|s| s.shared());
        Self {
            uri: cfg.uri,
            tools_dir: cfg.tools_dir,
            device: cfg.device,
            dir,
            center_hz: cfg.center_hz,
            step_hz: 1e6,
            rate_hz: cfg.rate_hz,
            rate_explicit,
            bw_hz: cfg.bw_hz,
            track_bw_hz,
            gain_db: cfg.gain_db,
            lna_db: cfg.lna_db,
            vga_db: cfg.vga_db,
            amp: cfg.amp,
            mod_mode,
            code_rate,
            symbol_rate_hz,
            sym_input: String::new(),
            refresh_ms,
            shared,
            analyzer: Analyzer::new(FFT_SIZE),
            raw_buf: Vec::new(),
            last_seq: 0,
            analysis: None,
            constellation: None,
            stream_err: None,
            status: "starting... / запуск...".to_string(),
            status_err: false,
            mode: ViewMode::Live,
            show_legend: false,
            editing_conn: false,
            selecting_cons: false,
            editing_gain: false,
            editing_sym: false,
            gain_sel: 0,
            orig_gain_db: None,
            orig_lna_db: 0.0,
            orig_vga_db: 0.0,
            orig_amp: false,
            cons_menu_rate: false,
            cons_menu_sel: 0,
            conn_manual: false,
            conn_items: Vec::new(),
            conn_sel: 0,
            uri_input: String::new(),
            shapes: Vec::new(),
            sel: 0,
            base: 0,
            should_quit: false,
            _stream: stream,
        }
    }

    fn set_status(&mut self, s: impl Into<String>, is_err: bool) {
        self.status = s.into();
        self.status_err = is_err;
    }

    pub fn show_connect_error(&mut self, err: String) {
        let msg = format!("connect failed / ошибка подключения: {err}");
        self.set_status(msg.clone(), true);
        self.stream_err = Some(msg);
        self.open_connect_dialog();
        if self.conn_items.first().is_some_and(|it| it.detected) {
            self.conn_sel = 0;
        }
    }

    fn open_connect_dialog(&mut self) {
        self.editing_conn = true;
        self.conn_manual = false;
        self.load_connections(false);
    }

    fn load_connections(&mut self, keep: bool) {
        let prev = if keep {
            self.conn_items.get(self.conn_sel).cloned()
        } else {
            None
        };
        let hf = detect_hackrf(self.tools_dir.as_deref());
        let mut items = vec![
            ConnItem {
                label: "HackRF One USB (hackrf)".to_string(),
                device: DEVICE_HACKRF.to_string(),
                uri: HACKRF_URI.to_string(),
                detected: hf,
                manual: false,
            },
            ConnItem {
                label: "ANTSDR E310 Ethernet (ip:192.168.1.10)".to_string(),
                device: DEVICE_ANTSDR.to_string(),
                uri: "ip:192.168.1.10".to_string(),
                detected: false,
                manual: false,
            },
            ConnItem {
                label: "ANTSDR E310 USB RNDIS (ip:192.168.2.1)".to_string(),
                device: DEVICE_ANTSDR.to_string(),
                uri: USB_URI.to_string(),
                detected: false,
                manual: false,
            },
        ];
        let known =
            self.device == DEVICE_HACKRF || self.uri == "ip:192.168.1.10" || self.uri == USB_URI;
        if self.device == DEVICE_ANTSDR && !self.uri.is_empty() && !known {
            items.push(ConnItem {
                label: format!("ANTSDR custom / текущий: {}", self.uri),
                device: DEVICE_ANTSDR.to_string(),
                uri: self.uri.clone(),
                detected: false,
                manual: false,
            });
        }
        items.push(ConnItem {
            label: "Manual IP / URI... (ввести вручную)".to_string(),
            device: String::new(),
            uri: String::new(),
            detected: false,
            manual: true,
        });
        self.conn_items = items;
        self.conn_sel = 0;
        if let Some(prev) = prev {
            if let Some(i) = self.conn_items.iter().position(|it| {
                it.manual == prev.manual && it.device == prev.device && it.uri == prev.uri
            }) {
                self.conn_sel = i;
                return;
            }
        }
        if let Some(i) = self
            .conn_items
            .iter()
            .position(|it| !it.manual && it.device == self.device && it.uri == self.uri)
        {
            self.conn_sel = i;
            return;
        }
        if let Some(i) = self.conn_items.iter().position(|it| it.detected) {
            self.conn_sel = i;
        }
    }

    fn config(&self) -> RadioConfig {
        RadioConfig {
            device: self.device.clone(),
            uri: self.uri.clone(),
            center_hz: self.center_hz,
            rate_hz: self.rate_hz,
            bw_hz: self.bw_hz,
            gain_db: self.gain_db,
            lna_db: self.lna_db,
            vga_db: self.vga_db,
            amp: self.amp,
            tools_dir: self.tools_dir.clone(),
        }
    }

    fn sample_format(&self) -> SampleFormat {
        if self.device == DEVICE_HACKRF {
            SampleFormat::Cs8
        } else {
            SampleFormat::Sc16
        }
    }

    pub fn on_tick(&mut self) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let (seq, changed, err) = shared.snapshot(self.last_seq, &mut self.raw_buf);
        if let Some(e) = err {
            self.stream_err = Some(e.clone());
            self.set_status(e, true);
        }
        if self.mode == ViewMode::Compare {
            self.last_seq = seq;
            return;
        }
        if !changed {
            return;
        }
        self.last_seq = seq;
        if self.mode == ViewMode::Constellation {
            match analyze_constellation(
                &self.raw_buf,
                self.rate_hz,
                self.sample_format(),
                &self.mod_mode,
                self.symbol_rate_hz,
            ) {
                Ok(c) => {
                    self.constellation = Some(c);
                    if self.status.starts_with("starting") {
                        self.status = "constellation / созвездие".to_string();
                        self.status_err = false;
                    }
                    if let Some(e) = &self.stream_err {
                        self.status = e.clone();
                        self.status_err = true;
                    }
                }
                Err(e) => {
                    self.constellation = None;
                    self.status = e;
                    self.status_err = true;
                }
            }
            return;
        }
        match self.analyzer.analyze_raw(
            &self.raw_buf,
            self.rate_hz,
            self.track_bw_hz,
            self.sample_format(),
        ) {
            Ok(an) => {
                self.analysis = Some(an);
                if self.status.starts_with("starting") {
                    self.status = "live / поток".to_string();
                    self.status_err = false;
                }
                if let Some(e) = &self.stream_err {
                    self.status = e.clone();
                    self.status_err = true;
                }
            }
            Err(e) => {
                self.status = e;
                self.status_err = true;
            }
        }
    }

    fn cycle_step(&mut self, dir: i32) {
        let steps = [1e3, 1e6, 10e6];
        let mut idx = 0usize;
        for (i, s) in steps.iter().enumerate() {
            if (s - self.step_hz).abs() < 1.0 {
                idx = i;
            }
        }
        idx = ((idx as i32 + dir).rem_euclid(steps.len() as i32)) as usize;
        self.step_hz = steps[idx];
        self.set_status(
            format!("tuning step / шаг: {}", tune_step_label(self.step_hz)),
            false,
        );
    }

    fn tune(&mut self, delta: f64) {
        let new_hz = self.center_hz + delta;
        if new_hz <= 0.0 {
            self.set_status("frequency must be positive / частота должна быть > 0", true);
            return;
        }
        if self._stream.is_none() {
            self.set_status("not connected / нет подключения — press c", true);
            return;
        }
        if self.device == DEVICE_HACKRF {
            let mut cfg = self.config();
            cfg.center_hz = new_hz;
            self._stream = None;
            match start_stream(&cfg) {
                Ok(s) => {
                    let shared = s.shared();
                    self.shared = Some(shared);
                    self._stream = Some(s);
                    self.center_hz = new_hz;
                    self.analysis = None;
                    self.constellation = None;
                    self.last_seq = 0;
                    self.stream_err = None;
                    self.set_status(format!("center / центр: {:.6} MHz", new_hz / 1e6), false);
                }
                Err(e) => {
                    self.analysis = None;
                    self.constellation = None;
                    self.last_seq = 0;
                    self.set_status(format!("tune failed / ошибка настройки: {e}"), true);
                }
            }
            return;
        }
        if let Err(e) = set_frequency(&self.config(), new_hz) {
            self.set_status(format!("tune failed / ошибка настройки: {e}"), true);
            return;
        }
        self.center_hz = new_hz;
        self.analysis = None;
        self.constellation = None;
        self.last_seq = 0;
        self.set_status(format!("center / центр: {:.6} MHz", new_hz / 1e6), false);
    }

    fn change_track(&mut self, delta: f64) {
        let max_bw = self.rate_hz.max(500e3);
        let bw = (self.track_bw_hz + delta).clamp(500e3, max_bw);
        self.track_bw_hz = bw;
        self.analysis = None;
        self.constellation = None;
        self.last_seq = 0;
        self.set_status(format!("tracking BW / полоса: {:.3} MHz", bw / 1e6), false);
    }

    fn save_current(&mut self) {
        let Some(an) = &self.analysis else {
            self.set_status("no spectrum data to save yet / нет данных спектра", true);
            return;
        };
        let now = crate::core::unix_now();
        let shape = crate::core::Shape::from_analysis(
            an,
            self.center_hz,
            self.rate_hz,
            self.track_bw_hz,
            self.gain_db,
            Some(self.uri.clone()),
            now,
        );
        let base_name = format!("shape_{}Hz_{}", (self.center_hz + 0.5) as i64, now);
        let mut path = PathBuf::new();
        for n in 1..1000 {
            let name = if n == 1 {
                format!("{base_name}.json")
            } else {
                format!("{base_name}_{n}.json")
            };
            let p = self.dir.join(name);
            if !p.exists() {
                path = p;
                break;
            }
        }
        if path.as_os_str().is_empty() {
            self.set_status("save failed: could not choose file name", true);
            return;
        }
        match save_shape(&path, &shape) {
            Ok(()) => self.set_status(format!("saved / сохранено: {}", path.display()), false),
            Err(e) => self.set_status(format!("save failed / ошибка сохранения: {e}"), true),
        }
    }

    fn connect_input(&mut self, raw: &str) -> bool {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
            self.set_status("invalid URI / некорректный URI", true);
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower == DEVICE_HACKRF || lower.starts_with("hackrf:") {
            return self.connect_device(DEVICE_HACKRF, HACKRF_URI);
        }
        let uri = normalize_uri(trimmed);
        if uri.is_empty() {
            self.set_status("invalid URI / некорректный URI", true);
            return false;
        }
        self.connect_device(DEVICE_ANTSDR, &uri)
    }

    fn connect_device(&mut self, device: &str, uri: &str) -> bool {
        let mut cfg = self.config();
        cfg.device = device.to_string();
        cfg.uri = uri.to_string();
        if device == DEVICE_HACKRF && !self.rate_explicit && cfg.rate_hz == 20e6 {
            cfg.rate_hz = 10e6;
            if cfg.bw_hz > cfg.rate_hz {
                cfg.bw_hz = nearest_hackrf_bw(cfg.rate_hz);
            }
        }
        if let Some(_s) = self._stream.as_ref() {
            let same_uri =
                device == DEVICE_ANTSDR && self.device == DEVICE_ANTSDR && self.uri == uri;
            let exclusive_hackrf = device == DEVICE_HACKRF && self.device == DEVICE_HACKRF;
            if same_uri || exclusive_hackrf {
                self._stream = None;
            }
        }
        let label = if device == DEVICE_HACKRF {
            "HackRF USB".to_string()
        } else {
            uri.to_string()
        };
        self.set_status(format!("connecting / подключение: {label}"), false);
        if let Err(e) = apply_device_config(&cfg) {
            self.set_status(format!("connect failed / ошибка подключения: {e}"), true);
            return false;
        }
        match start_stream(&cfg) {
            Ok(s) => {
                let shared = s.shared();
                self._stream = None;
                self.shared = Some(shared);
                self._stream = Some(s);
                self.device = device.to_string();
                self.uri = uri.to_string();
                self.rate_hz = cfg.rate_hz;
                self.bw_hz = cfg.bw_hz;
                if self.track_bw_hz > self.rate_hz {
                    self.track_bw_hz = self.rate_hz;
                }
                self.analysis = None;
                self.constellation = None;
                self.last_seq = 0;
                self.stream_err = None;
                self.editing_conn = false;
                self.conn_manual = false;
                self.set_status(format!("connected / подключено: {label}"), false);
                true
            }
            Err(e) => {
                self.set_status(format!("connect failed / ошибка подключения: {e}"), true);
                false
            }
        }
    }

    fn open_gain_dialog(&mut self) {
        self.editing_gain = true;
        self.gain_sel = 0;
        self.orig_gain_db = self.gain_db;
        self.orig_lna_db = self.lna_db;
        self.orig_vga_db = self.vga_db;
        self.orig_amp = self.amp;
        self.set_status("gain settings / настройки усиления", false);
    }

    fn restore_gain(&mut self) {
        self.gain_db = self.orig_gain_db;
        self.lna_db = self.orig_lna_db;
        self.vga_db = self.orig_vga_db;
        self.amp = self.orig_amp;
    }

    fn gain_rows(&self) -> usize {
        if self.device == DEVICE_HACKRF { 3 } else { 1 }
    }

    fn reset_gain_defaults(&mut self) {
        if self.device == DEVICE_HACKRF {
            self.lna_db = 0.0;
            self.vga_db = 0.0;
            self.amp = false;
        } else {
            self.gain_db = None;
        }
    }

    fn adjust_gain(&mut self, dir: i32) {
        if self.device == DEVICE_HACKRF {
            match self.gain_sel {
                0 => self.lna_db = (self.lna_db + dir as f64 * 8.0).clamp(0.0, 40.0),
                1 => self.vga_db = (self.vga_db + dir as f64 * 2.0).clamp(0.0, 62.0),
                _ => self.amp = !self.amp,
            }
            return;
        }
        let cur = self.gain_db.unwrap_or(20.0) + dir as f64;
        self.gain_db = Some(cur.clamp(0.0, 73.0));
    }

    fn apply_gain(&mut self) {
        if self.device == DEVICE_HACKRF {
            if self._stream.is_some() {
                let cfg = self.config();
                self._stream = None;
                match start_stream(&cfg) {
                    Ok(s) => {
                        let shared = s.shared();
                        self.shared = Some(shared);
                        self._stream = Some(s);
                        self.analysis = None;
                        self.constellation = None;
                        self.last_seq = 0;
                        self.stream_err = None;
                    }
                    Err(e) => {
                        self.analysis = None;
                        self.constellation = None;
                        self.last_seq = 0;
                        self.editing_gain = false;
                        self.set_status(format!("gain failed / ошибка усиления: {e}"), true);
                        return;
                    }
                }
            }
        } else {
            if let Err(e) = set_gain(&self.config()) {
                self.set_status(format!("gain failed / ошибка усиления: {e}"), true);
                return;
            }
            self.analysis = None;
            self.constellation = None;
            self.last_seq = 0;
            self.stream_err = None;
        }
        self.editing_gain = false;
        self.set_status("gain applied / усиление применено", false);
    }

    fn open_sym_dialog(&mut self) {
        self.editing_sym = true;
        self.sym_input.clear();
        if self.symbol_rate_hz > 0.0 {
            self.sym_input = format!("{}", self.symbol_rate_hz / 1e6);
        }
        self.set_status("symbol rate / символьная скорость", false);
    }

    fn handle_sym_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.editing_sym = false;
                self.set_status(
                    "symbol rate cancelled / символьная скорость отменена",
                    false,
                );
            }
            KeyCode::Backspace => {
                self.sym_input.pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.sym_input.clear();
            }
            KeyCode::Enter => {
                let raw = self.sym_input.trim().to_ascii_lowercase();
                if raw.is_empty() || raw == "0" || raw == "auto" {
                    self.symbol_rate_hz = 0.0;
                    self.editing_sym = false;
                    self.constellation = None;
                    self.last_seq = 0;
                    self.set_status("symbol rate: auto / авто", false);
                    return;
                }
                let txt = raw
                    .strip_suffix("ms/s")
                    .or_else(|| raw.strip_suffix("msps"))
                    .or_else(|| raw.strip_suffix("mhz"))
                    .unwrap_or(&raw);
                match txt.parse::<f64>() {
                    Ok(v) if v.is_finite() && v > 0.0 => {
                        if v * 1e6 > self.rate_hz {
                            self.set_status(
                                "symbol rate must be in (0, sample rate] / скорость не выше частоты выборки",
                                true,
                            );
                        } else {
                            self.symbol_rate_hz = v * 1e6;
                            self.editing_sym = false;
                            self.constellation = None;
                            self.last_seq = 0;
                            self.set_status(
                                format!("symbol rate: {:.6} MS/s / символьная скорость", v),
                                false,
                            );
                        }
                    }
                    _ => self.set_status(
                        "invalid symbol rate (MHz, e.g. 3 or 3.0) / некорректная скорость",
                        true,
                    ),
                }
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL) && c.is_ascii_graphic() =>
            {
                self.sym_input.push(c);
            }
            _ => {}
        }
    }

    fn handle_gain_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.restore_gain();
                self.editing_gain = false;
                self.set_status("gain cancelled / изменение усиления отменено", false);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.gain_sel > 0 {
                    self.gain_sel -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.gain_sel + 1 < self.gain_rows() {
                    self.gain_sel += 1;
                }
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('-') | KeyCode::Char('_') => {
                self.adjust_gain(-1);
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('+') | KeyCode::Char('=') => {
                self.adjust_gain(1);
            }
            KeyCode::Char(' ') => {
                if self.device == DEVICE_HACKRF && self.gain_sel == 2 {
                    self.amp = !self.amp;
                } else {
                    self.adjust_gain(1);
                }
            }
            KeyCode::Char('a') => {
                if self.device == DEVICE_ANTSDR {
                    self.gain_db = None;
                }
            }
            KeyCode::Char('d') => self.reset_gain_defaults(),
            KeyCode::Enter => self.apply_gain(),
            _ => {}
        }
    }

    fn reload_shapes(&mut self) {
        self.shapes = list_shapes(&self.dir);
        if self.shapes.is_empty() {
            self.sel = 0;
            self.base = 0;
            self.set_status(
                format!(
                    "no saved shapes / нет сохранённых форм в {}",
                    self.dir.display()
                ),
                true,
            );
            return;
        }
        if self.sel >= self.shapes.len() {
            self.sel = self.shapes.len() - 1;
        }
        if self.base >= self.shapes.len() {
            self.base = 0;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }
        if self.editing_conn {
            if self.conn_manual {
                match key.code {
                    KeyCode::Esc => {
                        self.conn_manual = false;
                        self.set_status("select connection / выберите подключение", false);
                    }
                    KeyCode::Enter => {
                        let raw = self.uri_input.trim().to_string();
                        if raw.is_empty() || raw.chars().any(char::is_whitespace) {
                            self.set_status("invalid URI / некорректный URI", true);
                        } else {
                            self.connect_input(&raw);
                        }
                    }
                    KeyCode::Backspace => {
                        self.uri_input.pop();
                    }
                    KeyCode::Char(c)
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            && (c == 'u' || c == 'U') =>
                    {
                        self.uri_input.clear();
                    }
                    KeyCode::Char(c) if c.is_ascii_graphic() => {
                        self.uri_input.push(c);
                    }
                    _ => {}
                }
                return;
            }
            match key.code {
                KeyCode::Esc => {
                    self.editing_conn = false;
                    self.set_status("connection cancelled / подключение отменено", false);
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if self.conn_sel > 0 {
                        self.conn_sel -= 1;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.conn_sel + 1 < self.conn_items.len() {
                        self.conn_sel += 1;
                    }
                }
                KeyCode::Enter => {
                    if self.conn_items.is_empty() {
                        self.load_connections(false);
                    }
                    if let Some(it) = self.conn_items.get(self.conn_sel).cloned() {
                        if it.manual {
                            self.conn_manual = true;
                            self.uri_input = self.uri.clone();
                            self.set_status("manual IP / URI (Enter — connect, Esc — back)", false);
                        } else {
                            self.connect_device(&it.device, &it.uri);
                        }
                    }
                }
                KeyCode::Char('e') => {
                    self.conn_manual = true;
                    self.uri_input = self.uri.clone();
                    self.set_status("manual IP / URI (Enter — connect, Esc — back)", false);
                }
                KeyCode::Char('r') => {
                    self.load_connections(true);
                    self.set_status("connections rescanned / поиск выполнен", false);
                }
                _ => {}
            }
            return;
        }
        if self.editing_gain {
            self.handle_gain_key(key);
            return;
        }
        if self.editing_sym {
            self.handle_sym_key(key);
            return;
        }
        if self.selecting_cons {
            let count = if self.cons_menu_rate {
                CODE_RATE_LIST.len()
            } else {
                MODULATION_MODES.len()
            };
            match key.code {
                KeyCode::Esc => {
                    self.selecting_cons = false;
                    self.set_status("selection cancelled / выбор отменён", false);
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if self.cons_menu_sel > 0 {
                        self.cons_menu_sel -= 1;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.cons_menu_sel + 1 < count {
                        self.cons_menu_sel += 1;
                    }
                }
                KeyCode::Enter => {
                    if self.cons_menu_rate {
                        if let Some(rate) = CODE_RATE_LIST.get(self.cons_menu_sel) {
                            self.code_rate = (*rate).to_string();
                        }
                    } else if let Some(mode) = MODULATION_MODES.get(self.cons_menu_sel) {
                        self.mod_mode = (*mode).to_string();
                    }
                    self.selecting_cons = false;
                    self.constellation = None;
                    self.last_seq = 0;
                    self.set_status(
                        "constellation settings applied / настройки созвездия применены",
                        false,
                    );
                }
                _ => {}
            }
            return;
        }
        if key.code == KeyCode::Char('q') {
            self.should_quit = true;
            return;
        }
        if key.code == KeyCode::Char('?') {
            self.show_legend = !self.show_legend;
            return;
        }
        if self.show_legend {
            if key.code == KeyCode::Esc {
                self.show_legend = false;
            }
            return;
        }
        if key.code == KeyCode::Char('[') || key.code == KeyCode::Char(']') {
            let delta: i64 = if key.code == KeyCode::Char(']') {
                100
            } else {
                -100
            };
            self.refresh_ms = (self.refresh_ms as i64 + delta).clamp(100, 10000) as u64;
            self.set_status(format!("poll/опрос: {} ms", self.refresh_ms), false);
            return;
        }
        if key.code == KeyCode::Char('g') {
            self.open_gain_dialog();
            return;
        }
        if self.mode == ViewMode::Constellation && key.code == KeyCode::Char('n') {
            self.open_sym_dialog();
            return;
        }
        if key.code == KeyCode::Char('p') {
            if self.mode == ViewMode::Constellation {
                self.mode = ViewMode::Live;
                self.set_status("live view / спектр", false);
            } else {
                self.mode = ViewMode::Constellation;
                self.last_seq = 0;
                self.set_status("constellation view / созвездие", false);
            }
            return;
        }
        if key.code == KeyCode::Tab {
            if self.mode == ViewMode::Live {
                self.mode = ViewMode::Compare;
                self.reload_shapes();
                self.set_status("compare view / сравнение", false);
            } else {
                self.mode = ViewMode::Live;
                self.set_status("live view / спектр", false);
            }
            return;
        }
        if self.mode == ViewMode::Live {
            self.handle_live_key(key);
        } else if self.mode == ViewMode::Constellation {
            self.handle_constellation_key(key);
        } else {
            self.handle_compare_key(key);
        }
    }

    fn handle_constellation_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('1') => {
                self.step_hz = 1e3;
                self.set_status("tuning step / шаг: 1 kHz", false);
            }
            KeyCode::Char('2') => {
                self.step_hz = 1e6;
                self.set_status("tuning step / шаг: 1 MHz", false);
            }
            KeyCode::Char('3') => {
                self.step_hz = 10e6;
                self.set_status("tuning step / шаг: 10 MHz", false);
            }
            KeyCode::Left | KeyCode::Char('h') => self.tune(-self.step_hz),
            KeyCode::Right | KeyCode::Char('l') => self.tune(self.step_hz),
            KeyCode::Up => self.cycle_step(1),
            KeyCode::Down => self.cycle_step(-1),
            KeyCode::Char('-') | KeyCode::Char('_') => self.change_track(-1e6),
            KeyCode::Char('+') | KeyCode::Char('=') => self.change_track(1e6),
            KeyCode::Char('m') => {
                self.selecting_cons = true;
                self.cons_menu_rate = false;
                self.cons_menu_sel = MODULATION_MODES
                    .iter()
                    .position(|&m| m == self.mod_mode)
                    .unwrap_or(0);
                self.set_status("select modulation / выберите модуляцию", false);
            }
            KeyCode::Char('k') => {
                self.selecting_cons = true;
                self.cons_menu_rate = true;
                self.cons_menu_sel = CODE_RATE_LIST
                    .iter()
                    .position(|&r| r == self.code_rate)
                    .unwrap_or(0);
                self.set_status("select FEC code rate / выберите код-рейт", false);
            }
            KeyCode::Char('c') => {
                self.open_connect_dialog();
                self.set_status("select connection / выберите подключение", false);
            }
            KeyCode::Char('n') => self.open_sym_dialog(),
            KeyCode::Char('u') => {
                self.connect_input(USB_URI);
            }
            _ => {}
        }
    }

    #[cfg(test)]
    pub fn handle_key_for_test(&mut self, key: KeyEvent) {
        self.handle_key(key);
    }

    fn handle_live_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('1') => {
                self.step_hz = 1e3;
                self.set_status("tuning step / шаг: 1 kHz", false);
            }
            KeyCode::Char('2') => {
                self.step_hz = 1e6;
                self.set_status("tuning step / шаг: 1 MHz", false);
            }
            KeyCode::Char('3') => {
                self.step_hz = 10e6;
                self.set_status("tuning step / шаг: 10 MHz", false);
            }
            KeyCode::Left | KeyCode::Char('h') => self.tune(-self.step_hz),
            KeyCode::Right | KeyCode::Char('l') => self.tune(self.step_hz),
            KeyCode::Up => self.cycle_step(1),
            KeyCode::Down => self.cycle_step(-1),
            KeyCode::Char('-') | KeyCode::Char('_') => self.change_track(-1e6),
            KeyCode::Char('+') | KeyCode::Char('=') => self.change_track(1e6),
            KeyCode::Char('s') => self.save_current(),
            KeyCode::Char('c') => {
                self.open_connect_dialog();
                self.set_status("select connection / выберите подключение", false);
            }
            KeyCode::Char('u') => {
                self.connect_input(USB_URI);
            }
            _ => {}
        }
    }

    fn handle_compare_key(&mut self, key: KeyEvent) {
        if self.shapes.is_empty() {
            if key.code == KeyCode::Char('r') {
                self.reload_shapes();
            }
            return;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if self.sel > 0 {
                    self.sel -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.sel < self.shapes.len() - 1 {
                    self.sel += 1;
                }
            }
            KeyCode::Enter | KeyCode::Char('b') => {
                self.base = self.sel;
                let name = self.shapes[self.base]
                    .path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.set_status(format!("baseline / база: {name}"), false);
            }
            KeyCode::Char('r') => {
                self.reload_shapes();
                self.set_status(
                    format!("loaded / загружено {} shapes / форм", self.shapes.len()),
                    false,
                );
            }
            _ => {}
        }
    }
}

pub fn run_tui(mut terminal: DefaultTerminal, mut app: App) -> Result<(), String> {
    let mut last_tick = Instant::now();
    loop {
        let tick_rate = Duration::from_millis(app.refresh_ms.clamp(100, 10000));
        terminal
            .draw(|frame| draw(frame, &app))
            .map_err(|e| e.to_string())?;
        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout).map_err(|e| e.to_string())? {
            match event::read().map_err(|e| e.to_string())? {
                Event::Key(key) if key.kind == KeyEventKind::Press => app.handle_key(key),
                _ => {}
            }
        }
        if last_tick.elapsed() >= tick_rate {
            app.on_tick();
            last_tick = Instant::now();
        }
        if app.should_quit {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app(rate_hz: f64) -> App {
        App::new(
            RadioConfig {
                device: "antsdr".into(),
                uri: "ip:127.0.0.1".into(),
                center_hz: 950e6,
                rate_hz,
                bw_hz: rate_hz,
                gain_db: None,
                lna_db: 0.0,
                vga_db: 0.0,
                amp: false,
                tools_dir: None,
            },
            std::env::temp_dir(),
            8e6,
            None,
            true,
            "qpsk".into(),
            String::new(),
            0.0,
            250,
        )
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            app.handle_key_for_test(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn track_bw_in_constellation() {
        let mut app = test_app(20e6);
        app.track_bw_hz = 10e6;
        app.mode = ViewMode::Constellation;
        app.handle_key_for_test(key(KeyCode::Char('+')));
        assert_eq!(app.track_bw_hz, 11e6);
        assert!(!app.status_err);
        app.handle_key_for_test(key(KeyCode::Char('-')));
        assert_eq!(app.track_bw_hz, 10e6);
        assert!(!app.status_err);
    }

    #[test]
    fn symbol_rate_dialog() {
        let mut app = test_app(20e6);
        app.mode = ViewMode::Constellation;
        app.handle_key_for_test(key(KeyCode::Char('n')));
        assert!(app.editing_sym);
        type_str(&mut app, "3");
        app.handle_key_for_test(key(KeyCode::Enter));
        assert!(!app.editing_sym);
        assert_eq!(app.symbol_rate_hz, 3e6);
        assert!(app.status.contains("3.000000"));

        app.handle_key_for_test(key(KeyCode::Char('n')));
        assert_eq!(app.sym_input, "3");
        app.handle_key_for_test(key(KeyCode::Esc));
        assert!(!app.editing_sym);
        assert_eq!(app.symbol_rate_hz, 3e6);

        app.handle_key_for_test(key(KeyCode::Char('n')));
        app.handle_key_for_test(key(KeyCode::Char('u')));
        app.handle_key_for_test(key(KeyCode::Backspace));
        app.handle_key_for_test(key(KeyCode::Backspace));
        type_str(&mut app, "0");
        app.handle_key_for_test(key(KeyCode::Enter));
        assert_eq!(app.symbol_rate_hz, 0.0);

        app.handle_key_for_test(key(KeyCode::Char('n')));
        app.handle_key_for_test(key(KeyCode::Backspace));
        app.handle_key_for_test(key(KeyCode::Backspace));
        type_str(&mut app, "3.5ms/s");
        app.handle_key_for_test(key(KeyCode::Enter));
        assert_eq!(app.symbol_rate_hz, 3.5e6);

        let mut over = test_app(10e6);
        over.mode = ViewMode::Constellation;
        over.handle_key_for_test(key(KeyCode::Char('n')));
        type_str(&mut over, "99");
        over.handle_key_for_test(key(KeyCode::Enter));
        assert!(over.editing_sym);
        assert!(over.status_err);
        assert_eq!(over.symbol_rate_hz, 0.0);

        let mut bad = test_app(20e6);
        bad.mode = ViewMode::Constellation;
        bad.handle_key_for_test(key(KeyCode::Char('n')));
        type_str(&mut bad, "abc");
        bad.handle_key_for_test(key(KeyCode::Enter));
        assert!(bad.editing_sym);
        assert!(bad.status_err);
    }
}

fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let lines = if app.editing_conn {
        render_connect(app, area.width as usize, area.height as usize)
    } else if app.editing_gain {
        render_gain(app, area.width as usize, area.height as usize)
    } else if app.editing_sym {
        render_sym(app, area.width as usize, area.height as usize)
    } else if app.selecting_cons {
        render_cons_menu(app, area.width as usize, area.height as usize)
    } else if app.show_legend {
        render_legend(area.width as usize, area.height as usize)
    } else if app.mode == ViewMode::Live {
        render_live(app, area.width as usize, area.height as usize)
    } else if app.mode == ViewMode::Constellation {
        render_constellation_view(app, area.width as usize, area.height as usize)
    } else {
        render_compare(app, area.width as usize, area.height as usize)
    };
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines), area);
}

fn border_style() -> Style {
    Style::default().fg(Color::Indexed(240))
}
fn dim_style() -> Style {
    Style::default().fg(Color::Indexed(244))
}
fn accent_style() -> Style {
    Style::default()
        .fg(Color::Indexed(81))
        .add_modifier(Modifier::BOLD)
}
fn good_style() -> Style {
    Style::default()
        .fg(Color::Indexed(78))
        .add_modifier(Modifier::BOLD)
}
fn warn_style() -> Style {
    Style::default()
        .fg(Color::Indexed(214))
        .add_modifier(Modifier::BOLD)
}
fn bad_style() -> Style {
    Style::default()
        .fg(Color::Indexed(203))
        .add_modifier(Modifier::BOLD)
}
fn sel_style() -> Style {
    Style::default()
        .fg(Color::Indexed(255))
        .bg(Color::Indexed(24))
        .add_modifier(Modifier::BOLD)
}
fn base_style() -> Style {
    Style::default()
        .fg(Color::Indexed(120))
        .add_modifier(Modifier::BOLD)
}

fn line_styled(s: impl Into<String>, style: Style) -> Line<'static> {
    Line::from(vec![Span::styled(s.into(), style)])
}

fn frame_box(title: &str, body: Vec<Line<'static>>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(24);
    let inner = width.saturating_sub(4).max(1);
    let max_title = inner.saturating_sub(1).max(1);
    let title_text: String = title.chars().take(max_title).collect();
    let fill = inner.saturating_sub(title_text.chars().count() + 1);
    let mut out = Vec::with_capacity(body.len() + 2);
    out.push(Line::from(vec![
        Span::styled("╭─ ", border_style()),
        Span::styled(
            title_text,
            Style::default()
                .fg(Color::Indexed(255))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" {}╮", "─".repeat(fill)), border_style()),
    ]));
    for l in body {
        let w = l.width();
        let pad = inner.saturating_sub(w);
        let mut spans: Vec<Span<'static>> = vec![Span::styled("│ ", border_style())];
        spans.extend(l.spans);
        if pad > 0 {
            spans.push(Span::raw(" ".repeat(pad)));
        }
        spans.push(Span::styled(" │", border_style()));
        out.push(Line::from(spans));
    }
    out.push(Line::from(vec![Span::styled(
        format!("╰{}╯", "─".repeat(inner + 2)),
        border_style(),
    )]));
    out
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

fn tune_step_label(hz: f64) -> String {
    if (hz - 1e3).abs() < 1.0 {
        "1 kHz".to_string()
    } else if (hz - 1e6).abs() < 1.0 {
        "1 MHz".to_string()
    } else if (hz - 10e6).abs() < 1.0 {
        "10 MHz".to_string()
    } else {
        format!("{:.0} Hz", hz)
    }
}

fn axis_line(margin: usize, plot_cols: usize, span: f64) -> Line<'static> {
    let mut buf = vec![' '; plot_cols];
    let left = format!("{:+.2} MHz", -span / 2e6);
    let right = format!("{:+.2} MHz", span / 2e6);
    let left_chars: Vec<char> = left.chars().collect();
    for (i, ch) in left_chars.iter().enumerate() {
        if i < plot_cols {
            buf[i] = *ch;
        }
    }
    if left_chars.len() + 1 < plot_cols {
        let pos = (plot_cols - 1) / 2;
        if pos > left_chars.len() {
            buf[pos] = '0';
        }
    }
    let right_chars: Vec<char> = right.chars().collect();
    if right_chars.len() <= plot_cols {
        let start = plot_cols - right_chars.len();
        if start >= left_chars.len() {
            for (i, ch) in right_chars.iter().enumerate() {
                buf[start + i] = *ch;
            }
        }
    }
    let mut s = " ".repeat(margin);
    s.extend(buf);
    Line::from(vec![Span::styled(s, dim_style())])
}

const BLOCKS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

fn render_spectrum(
    a: Option<&Analysis>,
    track_bw: f64,
    inner_w: usize,
    inner_h: usize,
) -> Vec<Line<'static>> {
    let margin = 7usize;
    if inner_w <= margin + 10 || inner_h < 3 {
        return vec![Line::from("terminal too small")];
    }
    let plot_cols = inner_w - margin;
    let mut floor = -40.0;
    if let Some(an) = a {
        let noise_rel = an.metrics.noise_db - an.metrics.level_db;
        floor = (noise_rel - 5.0).min(-10.0).max(-70.0);
    }
    let top = 2.0;
    let mut height_cells = vec![0.0; plot_cols];
    if let Some(an) = a {
        if an.freq_hz.len() > 1 {
            let f_min = -track_bw / 2.0;
            for c in 0..plot_cols {
                let f0 = f_min + track_bw * c as f64 / plot_cols as f64;
                let f1 = f_min + track_bw * (c + 1) as f64 / plot_cols as f64;
                let mut lo = an.freq_hz.partition_point(|&x| x < f0);
                let hi = an.freq_hz.partition_point(|&x| x <= f1);
                if hi <= lo {
                    let mid = ((lo + hi) / 2).min(an.freq_hz.len() - 1);
                    lo = mid;
                }
                let hi = hi.max(lo + 1).min(an.spectrum_db.len());
                let mut max_db = an.spectrum_db[lo.min(hi.saturating_sub(1))];
                for i in lo..hi {
                    if an.spectrum_db[i] > max_db {
                        max_db = an.spectrum_db[i];
                    }
                }
                let rel = max_db - an.metrics.level_db;
                let hn = ((rel - floor) / (top - floor)).clamp(0.0, 1.0);
                height_cells[c] = hn * inner_h as f64;
            }
        }
    }
    let colors = [
        Color::Indexed(63),
        Color::Indexed(51),
        Color::Indexed(46),
        Color::Indexed(220),
    ];
    let mut lines = Vec::with_capacity(inner_h + 1);
    for r in 0..inner_h {
        let from_bottom = inner_h - 1 - r;
        let label = if r == 0 {
            format!("{:5.1} │", 0.0)
        } else if r == inner_h - 1 {
            format!("{:5.0} │", floor)
        } else {
            "      │".to_string()
        };
        let mut spans = vec![Span::styled(label, dim_style())];
        let band = (from_bottom * colors.len() / inner_h).min(colors.len() - 1);
        let style = Style::default().fg(colors[band]);
        let mut buf = String::new();
        for c in 0..plot_cols {
            let fill = height_cells[c] - from_bottom as f64;
            if fill <= 0.0 {
                buf.push(' ');
            } else {
                let idx = ((fill.min(1.0) * 8.0).round() as usize).clamp(1, 8);
                buf.push(BLOCKS[idx]);
            }
        }
        if !buf.is_empty() {
            spans.push(Span::styled(buf, style));
        }
        lines.push(Line::from(spans));
    }
    lines.push(axis_line(margin, plot_cols, track_bw));
    lines
}

fn render_diff_chart(
    xs: &[f64],
    diff: &[f64],
    inner_w: usize,
    mut inner_h: usize,
) -> Vec<Line<'static>> {
    let margin = 7usize;
    if inner_w <= margin + 10 {
        return vec![Line::from("terminal too small")];
    }
    let plot_cols = inner_w - margin;
    if inner_h < 3 {
        inner_h = 3;
    }
    if inner_h % 2 == 0 {
        inner_h -= 1;
    }
    let mid = inner_h / 2;
    let pos_rows = mid;
    let mut max_abs = 1.0_f64;
    for &d in diff {
        max_abs = max_abs.max(d.abs());
    }
    let mag = 10f64.powf(max_abs.log10().floor());
    let scaled_max = max_abs / mag;
    let nice = if scaled_max <= 1.0 {
        1.0
    } else if scaled_max <= 2.0 {
        2.0
    } else if scaled_max <= 5.0 {
        5.0
    } else {
        10.0
    };
    max_abs = nice * mag;

    let mut cells = vec![0.0; plot_cols];
    let mut signs = vec![0i32; plot_cols];
    if xs.len() > 1 && diff.len() == xs.len() {
        let x0 = xs[0];
        let x1 = xs[xs.len() - 1];
        for c in 0..plot_cols {
            let xa = x0 + (x1 - x0) * c as f64 / plot_cols as f64;
            let xb = x0 + (x1 - x0) * (c + 1) as f64 / plot_cols as f64;
            let lo = xs.partition_point(|&x| x < xa);
            let mut hi = xs.partition_point(|&x| x < xb);
            if hi <= lo {
                hi = lo + 1;
            }
            let hi = hi.min(diff.len());
            if lo >= hi {
                continue;
            }
            let mut best = 0.0f64;
            for i in lo..hi {
                if diff[i].abs() > best.abs() {
                    best = diff[i];
                }
            }
            if best != 0.0 {
                signs[c] = if best > 0.0 { 1 } else { -1 };
                cells[c] = best.abs() / max_abs * pos_rows as f64;
            }
        }
    }
    let pos_style = Style::default().fg(Color::Indexed(214));
    let neg_style = Style::default().fg(Color::Indexed(51));
    let mut lines = Vec::with_capacity(inner_h + 1);
    for r in 0..inner_h {
        let label = if r == 0 {
            format!("{:+5.1} │", max_abs)
        } else if r == mid {
            "    0 │".to_string()
        } else if r == inner_h - 1 {
            format!("{:+5.1} │", -max_abs)
        } else {
            "      │".to_string()
        };
        let mut spans = vec![Span::styled(label, dim_style())];
        if r == mid {
            spans.push(Span::styled("─".repeat(plot_cols), dim_style()));
        } else {
            let mut buf = String::new();
            let mut cur: Option<bool> = None;
            for c in 0..plot_cols {
                let mut fill = 0.0;
                if r < mid && signs[c] > 0 {
                    fill = cells[c] - (mid - r - 1) as f64;
                } else if r > mid && signs[c] < 0 {
                    fill = cells[c] - (r - mid - 1) as f64;
                }
                let ch = if fill <= 0.0 {
                    ' '
                } else {
                    let idx = ((fill.min(1.0) * 8.0).round() as usize).clamp(1, 8);
                    BLOCKS[idx]
                };
                let new_key = if ch == ' ' { None } else { Some(r < mid) };
                if cur != new_key {
                    if !buf.is_empty() {
                        let text = std::mem::take(&mut buf);
                        match cur {
                            Some(true) => spans.push(Span::styled(text, pos_style)),
                            Some(false) => spans.push(Span::styled(text, neg_style)),
                            None => spans.push(Span::raw(text)),
                        }
                    }
                    cur = new_key;
                }
                buf.push(ch);
            }
            if !buf.is_empty() {
                let text = std::mem::take(&mut buf);
                match cur {
                    Some(true) => spans.push(Span::styled(text, pos_style)),
                    Some(false) => spans.push(Span::styled(text, neg_style)),
                    None => spans.push(Span::raw(text)),
                }
            }
        }
        lines.push(Line::from(spans));
    }
    let span = if xs.len() > 1 {
        2.0 * xs[0].abs().max(xs[xs.len() - 1].abs())
    } else {
        0.0
    };
    lines.push(axis_line(margin, plot_cols, span));
    lines
}

fn render_connect(app: &App, width: usize, height: usize) -> Vec<Line<'static>> {
    let w = width.max(24);
    let status_style = if app.status_err {
        bad_style()
    } else {
        dim_style()
    };
    let status = line_styled(format!("status: {}", app.status), status_style);
    if app.conn_manual {
        let body = vec![
            Line::from(vec![
                Span::styled("IP / URI / hackrf: ", accent_style()),
                Span::raw(app.uri_input.clone()),
                Span::styled("▌", accent_style()),
            ]),
            status,
            Line::default(),
            Line::from("Enter — connect/подключиться   Esc — back/назад"),
            Line::from("Ctrl+U — clear/очистить   Backspace — удалить символ"),
            Line::default(),
            Line::from("hackrf — HackRF USB; Ethernet: ip:192.168.1.10; USB RNDIS: ip:192.168.2.1"),
            Line::from("Можно ввести голый IP: 192.168.1.10 → ip:192.168.1.10"),
        ];
        let mut lines = frame_box("CONNECT / ПОДКЛЮЧЕНИЕ — MANUAL / ВРУЧНУЮ", body, w);
        lines.push(line_styled(
            "Enter apply/применить  Esc back/назад  Ctrl+U clear/очистить",
            dim_style(),
        ));
        lines.truncate(height);
        return lines;
    }
    let mut body: Vec<Line<'static>> = Vec::new();
    for (i, it) in app.conn_items.iter().enumerate() {
        let mut text = it.label.clone();
        if it.device == DEVICE_HACKRF {
            if it.detected {
                text.push_str("  [detected / найден]");
            } else {
                text.push_str("  [not detected / не найден]");
            }
        }
        if i == app.conn_sel {
            body.push(line_styled(format!("> {text}"), accent_style()));
        } else {
            body.push(Line::from(format!("  {text}")));
        }
    }
    body.push(Line::default());
    body.push(status);
    body.push(Line::default());
    body.push(Line::from(
        "↑/↓ (j/k) — select/выбор   Enter — connect/подключиться",
    ));
    body.push(Line::from(
        "e — edit IP/URI/ввести адрес   r — rescan/повторить поиск",
    ));
    body.push(Line::from("Esc — cancel/отмена"));
    let mut lines = frame_box("CONNECT / ПОДКЛЮЧЕНИЕ — SELECT / ВЫБОР", body, w);
    lines.push(line_styled(
        "↑/↓ select/выбор  Enter connect/подключить  e edit IP/URI  r rescan/поиск  Esc cancel/отмена",
        dim_style(),
    ));
    lines.truncate(height);
    lines
}

fn render_sym(app: &App, width: usize, height: usize) -> Vec<Line<'static>> {
    let w = width.max(24);
    let cur = if app.symbol_rate_hz > 0.0 {
        format!("{:.6} MS/s (manual/вручную)", app.symbol_rate_hz / 1e6)
    } else {
        "auto / авто".to_string()
    };
    let body = vec![
        line_styled(format!("Current/Сейчас: {cur}"), dim_style()),
        line_styled(
            format!("Sample rate/Частота выборки: {:.3} MHz", app.rate_hz / 1e6),
            dim_style(),
        ),
        Line::default(),
        line_styled(format!("> {}", app.sym_input), accent_style()),
        Line::default(),
        Line::from(
            "Enter in MHz, e.g. 3 or 3.0 (3 MS/s); 0 or auto = auto-detect / автоопределение.",
        ),
        Line::from("Ввод в МГц, напр. 3 или 3.0 (3 МС/с); 0 или auto — автоопределение."),
        Line::from("Channel bandwidth/ширина канала — PULSES/ИМПУЛЬСЫ: -/+ TrackBW/полоса (live)."),
        Line::default(),
        Line::from("Enter apply/прим.  Esc cancel/отм.  Backspace del"),
    ];
    let mut lines = frame_box(
        "CONSTELLATION / СОЗВЕЗДИЕ — SYMBOL RATE / СИМВОЛЬНАЯ СКОРОСТЬ",
        body,
        w,
    );
    lines.truncate(height);
    lines
}

fn render_gain(app: &App, width: usize, height: usize) -> Vec<Line<'static>> {
    let w = width.max(24);
    let hackrf = app.device == DEVICE_HACKRF;
    let title = if hackrf {
        "GAIN / УСИЛЕНИЕ — HACKRF ONE"
    } else {
        "GAIN / УСИЛЕНИЕ — ANTSDR E310"
    };
    let device = if hackrf {
        "HackRF USB".to_string()
    } else {
        format!("ANTSDR E310 ({})", app.uri)
    };
    let mut body = vec![
        line_styled(format!("Device/Устр.: {device}"), dim_style()),
        Line::default(),
    ];
    let mut footer = "↑/↓ select/выбор  ←/→ change/изм.  a auto/авто  d defaults/умолч.  Enter apply/прим.  Esc cancel/отм.";
    if hackrf {
        let amp = if app.amp {
            "on / вкл"
        } else {
            "off / выкл"
        };
        let rows = [
            format!("LNA/МШУ: {:.0} dB (0..40, step/шаг 8)", app.lna_db),
            format!("VGA/ПЧ: {:.0} dB (0..62, step/шаг 2)", app.vga_db),
            format!("AMP/УМ: {amp}"),
        ];
        for (i, row) in rows.iter().enumerate() {
            if i == app.gain_sel {
                body.push(line_styled(format!("> {row}"), accent_style()));
            } else {
                body.push(Line::from(format!("  {row}")));
            }
        }
        body.push(Line::default());
        body.push(Line::from(
            "Applying restarts the HackRF stream / при применении поток HackRF перезапускается.",
        ));
        body.push(Line::from(
            "Defaults are 0 dB to avoid clipping on strong direct input / по умолчанию 0 дБ для сильного входа без клиппинга.",
        ));
        body.push(Line::from(
            "d resets defaults (LNA 0 / VGA 0 / AMP off) / сброс к значениям по умолчанию.",
        ));
        footer = "↑/↓ select/выбор  ←/→ change/изм.  d defaults/умолч.  Enter apply/прим.  Esc cancel/отм.";
    } else {
        let val = match app.gain_db {
            Some(v) => format!("{v:.1} dB (manual/вручную)"),
            None => "auto / авто (default/по умолчанию)".to_string(),
        };
        let row = format!("RX Gain/Усиление: {val}");
        if app.gain_sel == 0 {
            body.push(line_styled(format!("> {row}"), accent_style()));
        } else {
            body.push(Line::from(format!("  {row}")));
        }
        body.push(Line::default());
        body.push(Line::from(
            "AD9361 single RX gain / единое усиление приёма AD9361: 0..73 dB, step/шаг 1 dB.",
        ));
        body.push(Line::from(
            "a restores automatic gain / возвращает автоматическое усиление.",
        ));
        body.push(Line::from(
            "d resets defaults (auto) / сброс к значению по умолчанию.",
        ));
    }
    let mut lines = frame_box(title, body, w);
    lines.push(line_styled(footer, dim_style()));
    lines.truncate(height);
    lines
}

fn render_legend(width: usize, height: usize) -> Vec<Line<'static>> {
    let w = width.max(24);
    let body = vec![
        line_styled("СОСТОЯНИЕ / STATE", accent_style()),
        Line::from(
            "  ● streaming / поток   ◌ waiting for IQ / ждём IQ   ● STREAM ERROR / ошибка потока",
        ),
        Line::from(
            "  Center/Центр, Step/Шаг ←/→; TrackBW/Полоса — полоса анализа; Rate/Gain — АЦП/усил.",
        ),
        Line::default(),
        line_styled("ПОДКЛЮЧЕНИЕ / CONNECTION", accent_style()),
        Line::from(
            "  Без аргументов автоматически ищется HackRF USB; иначе ANTSDR ip:192.168.1.10.",
        ),
        Line::from(
            "  c — меню подключения: ↑/↓ выбор, Enter подключить, e ввести IP/URI, r повторный поиск",
        ),
        Line::from(
            "  Пункты: HackRF USB, ANTSDR Ethernet ip:192.168.1.10, USB RNDIS ip:192.168.2.1, Manual",
        ),
        Line::from(
            "  u — сразу USB RNDIS ANTSDR; Запуск HackRF: --device hackrf / --hackrf [--amp]",
        ),
        Line::from("  g — меню усиления: HackRF LNA/VGA/AMP; ANTSDR RX Gain / gain menu"),
        Line::default(),
        line_styled("МЕТРИКИ / METRICS", accent_style()),
        Line::from(
            "  Level/Уровень — peak PSD/пиковая плотность, dBFS/Hz; Noise/Шум — шумовой пол, dBFS/Hz",
        ),
        Line::from(
            "  Power/Мощность — мощность в TrackBW без шума, dBFS; SNR/ОСШ — пик над шумом, дБ",
        ),
        Line::from(
            "  w-3dB..w-20dB — ширина на -3/-6/-10/-20 дБ от вершины, MHz; n/a — ниже шума/no data",
        ),
        Line::from("  OBW99 — полоса с 99% мощности / occupied BW 99%, MHz"),
        Line::from(
            "  R10 — w-10dB / w-3dB; растёт с rolloff / grows with rolloff; n/a — нет данных",
        ),
        Line::default(),
        line_styled("СРАВНЕНИЕ / COMPARE  (Tab)", accent_style()),
        Line::from(
            "  * имя/baseline; подсветка/selected; ↑/↓ выбор/select; Enter/b — база/baseline",
        ),
        Line::from("  dLevel/dPower/dSNR — разница с базой / delta vs baseline, дБ/dB"),
        Line::from("  dR — разница R10; ShapeΔ — RMS разницы формы / shape RMS difference, дБ/dB"),
        Line::from(
            "  график/chart — выбранный − базовый / selected − baseline; оранжевый вверх/синий вниз",
        ),
        Line::default(),
        line_styled("СОЗВЕЗДИЕ / CONSTELLATION  (p)", accent_style()),
        Line::from(
            "  p — звезда/constellation; m — меню модуляции / modulation menu (BPSK/QPSK/8PSK/16APSK/32APSK/CW)",
        ),
        Line::from(
            "  k — меню код-рейта / FEC code-rate menu (? → 1/4 → 1/3 → 2/5 → 1/2 → 2/3 → 3/4 → 4/5 → 5/6 → 8/9 → 9/10)",
        ),
        Line::from(
            "  n — символьная скорость (ширина канала) в МГц / symbol rate in MHz; 0/auto = авто; --symbol-rate",
        ),
        Line::from(
            "  -/+ — полоса анализа TrackBW (работает в live и в созвездии) / tracking bandwidth, live and constellation",
        ),
        Line::from(
            "  manual modulation / ручной выбор; Hint/Подсказка — colored blinking hint if another modulation fits better",
        ),
        Line::from(
            "  Quality/Качество — 0..100% (higher=better; lowered on mismatch); EVM lower=better; SNR/ОСШ from EVM, dB",
        ),
        Line::from(
            "  CW — немодулированная несущая (однотонная линия, без символьной скорости / single carrier)",
        ),
        Line::from(
            "  Код-рейт FEC не меняет форму звезды и не определяется по ней; задайте вручную (k / --modcod, напр. qpsk-1/4)",
        ),
        Line::from(
            "  [ / ] — период опроса/анализа (100..10000 мс, по умолчанию 250); --refresh-ms / refresh interval",
        ),
        Line::default(),
        line_styled("КЛАВИШИ / KEYS", accent_style()),
        Line::from(
            "  ←/→ h/l — частота/tune; ↑/↓ — шаг/step (live) / выбор/select (compare); -/+ — полоса/BW",
        ),
        Line::from(
            "  s — сохранить/save; p — созвездие/constellation; Tab — live↔compare; g — усиление/gain",
        ),
        Line::from(
            "  r — обновить/reload; ? — легенда/legend; Esc — закрыть/close; q — выход/quit",
        ),
    ];
    let mut lines = frame_box("ЛЕГЕНДА / LEGEND — МЕТРИКИ И ОБОЗНАЧЕНИЯ", body, w);
    lines.push(line_styled(
        "? / Esc close legend / закрыть легенду   q quit / выход",
        dim_style(),
    ));
    lines.truncate(height);
    lines
}

fn render_live(app: &App, width: usize, height: usize) -> Vec<Line<'static>> {
    let w = width.max(24);
    let inner = w.saturating_sub(4).max(20);
    let gain_text = match app.gain_db {
        Some(g) => format!("{g:.1} dB"),
        None => "unchanged / без изменений".to_string(),
    };
    let device_line = if app.device == DEVICE_HACKRF {
        format!(
            "Device/Устр. HackRF USB  LNA/МШУ {:.0} dB  VGA/ПЧ {:.0} dB  AMP/УМ {}",
            app.lna_db,
            app.vga_db,
            if app.amp { "on" } else { "off" }
        )
    } else {
        format!("URI {}  Gain/Усил. {}", app.uri, gain_text)
    };
    let header = vec![
        Line::from(format!(
            "Center/Центр {:<14}  Step/Шаг {:<7}  TrackBW/Полоса {:<9}  Rate {:<10}",
            format!("{:.6} MHz", app.center_hz / 1e6),
            tune_step_label(app.step_hz),
            format!("{:.3} MHz", app.track_bw_hz / 1e6),
            format!("{:.2} MS/s", app.rate_hz / 1e6)
        )),
        Line::from(vec![
            if app.stream_err.is_some() {
                Span::styled("● STREAM ERROR / ошибка потока", bad_style())
            } else if app.analysis.is_none() {
                Span::styled("◌ waiting for IQ / ждём IQ", accent_style())
            } else {
                Span::styled("● streaming / поток", good_style())
            },
            Span::raw("  "),
            Span::styled(device_line, dim_style()),
        ]),
    ];

    let metric_lines = match &app.analysis {
        None => vec![line_styled(
            "No spectrum yet / нет спектра — waiting for IQ / ждём IQ...",
            dim_style(),
        )],
        Some(an) => {
            let mt = &an.metrics;
            let r10 = match (mt.width_3_hz, mt.width_10_hz) {
                (Some(w3), Some(w10)) if w3 > 0.0 => format!("{:.3}", w10 / w3),
                _ => "n/a".to_string(),
            };
            vec![
                Line::from(format!(
                    "Level/Уровень {:8.2} dBFS/Hz  Power/Мощн. {:8.2} dBFS  SNR/ОСШ {:6.2} dB",
                    mt.level_db, mt.power_db, mt.snr_db
                )),
                Line::from(format!(
                    "Noise/Шум {:8.2} dBFS/Hz  Center/Центр {:+.3} MHz  w-3dB {:>8} MHz",
                    mt.noise_db,
                    mt.center_offset_hz / 1e6,
                    fmt_opt(mt.width_3_hz, 1e6, 3)
                )),
                Line::from(format!(
                    "w-6dB {:>8}  w-10dB {:>8}  w-20dB {:>8}  OBW99 {:>8} MHz  R10={}",
                    fmt_opt(mt.width_6_hz, 1e6, 3),
                    fmt_opt(mt.width_10_hz, 1e6, 3),
                    fmt_opt(mt.width_20_hz, 1e6, 3),
                    fmt_opt(mt.obw99_hz, 1e6, 3),
                    r10
                )),
            ]
        }
    };
    let used = 7 + 5 + 3;
    let chart_h = (height.saturating_sub(used)).clamp(5, 24).max(3);
    let chart_body = render_spectrum(app.analysis.as_ref(), app.track_bw_hz, inner, chart_h);

    let title = if app.device == DEVICE_HACKRF {
        "HACKRF ONE"
    } else {
        "ANTSDR E310"
    };
    let mut lines = Vec::new();
    lines.extend(frame_box(
        &format!("{title}  ·  LIVE SPECTRUM / СПЕКТР"),
        header,
        w,
    ));
    lines.extend(frame_box(
        &format!(
            "SPECTRUM/СПЕКТР  ±{:.3} MHz  (dB rel. peak/отн. пика)",
            app.track_bw_hz / 2e6
        ),
        chart_body,
        w,
    ));
    lines.extend(frame_box(
        "METRICS / МЕТРИКИ  (? = legend/легенда)",
        metric_lines,
        w,
    ));
    let status_style = if app.status_err {
        bad_style()
    } else if app.status.starts_with("saved") {
        good_style()
    } else {
        dim_style()
    };
    lines.push(line_styled(app.status.clone(), status_style));
    lines.push(line_styled(
        format!(
            "←/→ tune/частота  [1] 1 kHz  [2] 1 MHz  [3] 10 MHz  ↑/↓ step/шаг  -/+ TrackBW/полоса  [ ] poll/опрос {} ms",
            app.refresh_ms
        ),
        dim_style(),
    ));
    lines.push(line_styled(
        "s save/сохр.  c conn/подкл  u USB  g gain/усил  p const/созвездие  Tab cmp/сравн.  ? legend/легенда  q quit/выход",
        dim_style(),
    ));
    lines.truncate(height);
    lines
}

fn render_cons_menu(app: &App, width: usize, height: usize) -> Vec<Line<'static>> {
    let w = width.max(24);
    let (title, current) = if app.cons_menu_rate {
        let current = if app.code_rate.is_empty() {
            "? / auto (not detected / не определяется)".to_string()
        } else {
            app.code_rate.clone()
        };
        (
            "CONSTELLATION / СОЗВЕЗДИЕ — CODE RATE / КОД-РЕЙТ (FEC)",
            current,
        )
    } else {
        let current = match mod_order(&app.mod_mode) {
            0 => "?".to_string(),
            m => modulation_name(m).to_string(),
        };
        (
            "CONSTELLATION / СОЗВЕЗДИЕ — MODULATION / МОДУЛЯЦИЯ",
            current,
        )
    };
    let mut body = vec![
        line_styled(format!("Current/Сейчас: {current}"), dim_style()),
        Line::default(),
    ];
    if app.cons_menu_rate {
        for (i, rate) in CODE_RATE_LIST.iter().enumerate() {
            let label = if rate.is_empty() {
                "? / auto (unknown / неизвестно)"
            } else {
                rate
            };
            if i == app.cons_menu_sel {
                body.push(line_styled(format!("> {label}"), accent_style()));
            } else {
                body.push(Line::from(format!("  {label}")));
            }
        }
        body.push(Line::default());
        body.push(Line::from(
            "FEC code rate is not detected from the constellation; it is a manual modcod label.",
        ));
        body.push(Line::from(
            "Код-рейт FEC не определяется по созвездию; это ручная метка модкода.",
        ));
    } else {
        let labels = [
            "BPSK (2-PSK)",
            "QPSK (4-PSK)",
            "8PSK",
            "16APSK (4+12)",
            "32APSK (4+12+16)",
            "CW — unmodulated carrier / немодулированная несущая",
        ];
        for (i, label) in labels.iter().enumerate() {
            if i == app.cons_menu_sel {
                body.push(line_styled(format!("> {label}"), accent_style()));
            } else {
                body.push(Line::from(format!("  {label}")));
            }
        }
        body.push(Line::default());
        body.push(Line::from(
            "Manual modulation selection; if another modulation fits better, a colored blinking hint is shown.",
        ));
        body.push(Line::from(
            "Ручной выбор модуляции; если другая модуляция подходит лучше, показывается цветная мигающая подсказка.",
        ));
    }
    let mut lines = frame_box(&title, body, w);
    lines.push(line_styled(
        "↑/↓ (j/k) — select/выбор   Enter — apply/применить   Esc — cancel/отмена",
        dim_style(),
    ));
    lines.truncate(height);
    lines
}

fn render_constellation_chart(
    c: Option<&Constellation>,
    inner_w: usize,
    inner_h: usize,
) -> Vec<Line<'static>> {
    let Some(c) = c else {
        return vec![line_styled("waiting for IQ / ждём IQ...", dim_style())];
    };
    if c.points.is_empty() {
        return vec![line_styled("waiting for IQ / ждём IQ...", dim_style())];
    }
    let margin = 7usize;
    let rows = inner_h.max(4);
    let avail_cols = inner_w.saturating_sub(margin);
    let cols = avail_cols.min(rows * 2).max(8);
    let left_pad = avail_cols.saturating_sub(cols) / 2;
    let dots_w = cols * 2;
    let dots_h = rows * 4;
    let lim = 1.5_f64;
    let dot_bits: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
    let mut masks = vec![vec![0u8; cols]; rows];
    for p in &c.points {
        let x = p.re / lim;
        let y = p.im / lim;
        if !(-1.0..=1.0).contains(&x) || !(-1.0..=1.0).contains(&y) {
            continue;
        }
        let dx = (((x + 1.0) * 0.5 * (dots_w - 1) as f64).round() as isize)
            .clamp(0, dots_w as isize - 1) as usize;
        let dy = (((1.0 - y) * 0.5 * (dots_h - 1) as f64).round() as isize)
            .clamp(0, dots_h as isize - 1) as usize;
        masks[dy / 4][dx / 2] |= dot_bits[dx & 1][dy & 3];
    }
    let mut lines = Vec::with_capacity(rows + 1);
    for r in 0..rows {
        let label = if r == 0 {
            format!("{lim:+5.1} │")
        } else if r == rows / 2 {
            "   0.0 │".to_string()
        } else if r == rows - 1 {
            format!("{:5.1} │", -lim)
        } else {
            "      │".to_string()
        };
        let mut scatter = String::with_capacity(cols);
        for col in 0..cols {
            let mask = masks[r][col];
            let ch = if mask == 0 {
                ' '
            } else {
                char::from_u32(0x2800 + mask as u32).unwrap_or(' ')
            };
            scatter.push(ch);
        }
        lines.push(Line::from(vec![
            Span::styled(label, dim_style()),
            Span::raw(" ".repeat(left_pad)),
            Span::styled(scatter, accent_style()),
        ]));
    }
    lines.push(line_styled(
        format!(
            "{}└ I → (+/-{:.1}, Q ↑)",
            " ".repeat(margin + left_pad),
            lim
        ),
        dim_style(),
    ));
    lines
}

fn render_constellation_view(app: &App, width: usize, height: usize) -> Vec<Line<'static>> {
    let w = width.max(24);
    let inner = w.saturating_sub(4).max(24);
    let state = if app.stream_err.is_some() {
        Span::styled("● STREAM ERROR / ошибка потока", bad_style())
    } else if app.constellation.is_none() {
        Span::styled("◌ waiting for components / ждём компоненты", accent_style())
    } else {
        Span::styled("● streaming / поток", good_style())
    };
    let gain_text = match app.gain_db {
        Some(g) => format!("{g:.1} dB"),
        None => "unchanged / без изменений".to_string(),
    };
    let device_line = if app.device == DEVICE_HACKRF {
        format!(
            "Device/Устр. HackRF USB  LNA/МШУ {:.0} dB  VGA/ПЧ {:.0} dB  AMP/УМ {}",
            app.lna_db,
            app.vga_db,
            if app.amp { "on" } else { "off" }
        )
    } else {
        format!("URI {}  Gain/Усил. {}", app.uri, gain_text)
    };
    let header = vec![
        Line::from(format!(
            "Center/Центр {:<14}  Step/Шаг {:<7}  TrackBW/Полоса {:<9}  Rate {:<10}",
            format!("{:.6} MHz", app.center_hz / 1e6),
            tune_step_label(app.step_hz),
            format!("{:.3} MHz", app.track_bw_hz / 1e6),
            format!("{:.2} MS/s", app.rate_hz / 1e6)
        )),
        Line::from(vec![
            state,
            Span::raw("  "),
            Span::styled(device_line, dim_style()),
        ]),
    ];
    let info_lines = match &app.constellation {
        None => vec![line_styled(
            "No constellation yet / нет созвездия — waiting for IQ / ждём IQ...",
            dim_style(),
        )],
        Some(c) => {
            let modcod = constellation_modcod_text(&app.mod_mode, &app.code_rate, Some(c));
            let mut mod_spans = vec![Span::raw(format!(
                "Mod/Модуляция: {}  Modcod/Модкод: {}",
                c.modulation, modcod
            ))];
            if !c.hint.is_empty() {
                let phase = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() / 500)
                    .unwrap_or(0);
                let hint_style = if phase % 2 == 0 {
                    bad_style()
                } else {
                    warn_style()
                };
                mod_spans.push(Span::styled(
                    format!("  ! Hint/Подсказка: похоже/looks like {}", c.hint),
                    hint_style,
                ));
            }
            let mod_line = Line::from(mod_spans);
            let qual_word = if c.quality >= 0.8 {
                "GOOD/ХОРОШО"
            } else if c.quality >= 0.5 {
                "FAIR/НОРМ"
            } else {
                "POOR/ПЛОХО"
            };
            if c.order == 1 {
                vec![
                    mod_line,
                    Line::from(format!(
                        "Carrier/Несущая: {:+.3} kHz  CW (no symbol rate/без симв. скорости)  Points/Точек {}",
                        c.offset_hz / 1e3,
                        c.points.len()
                    )),
                    Line::from(format!(
                        "Quality/Качество: {:.0}% ({})  EVM n/a  SNR/ОСШ n/a  M CW",
                        c.quality * 100.0,
                        qual_word
                    )),
                ]
            } else {
                let mut rate_src = if c.rate_auto {
                    "auto/авто".to_string()
                } else {
                    "manual/вручную".to_string()
                };
                if c.direct {
                    rate_src.push_str(", raw/напрямую");
                }
                vec![
                    mod_line,
                    Line::from(format!(
                        "Symbol rate/Симв. скор.: {:.6} MS/s ({})  SPS {:.2}  Offset/Сдвиг {:+.3} kHz",
                        c.symbol_rate_hz / 1e6,
                        rate_src,
                        c.sps,
                        c.offset_hz / 1e3
                    )),
                    Line::from(format!(
                        "Quality/Качество: {:.0}% ({})  EVM {:.2}% (lower/меньше→better/лучше)  SNR/ОСШ {:.2} dB",
                        c.quality * 100.0,
                        qual_word,
                        c.evm * 100.0,
                        c.snr_db
                    )),
                    Line::from(format!(
                        "Rel/Отн. {:.3}  M {}  Points/Точек {}",
                        c.rel_err,
                        c.order,
                        c.points.len()
                    )),
                ]
            }
        }
    };
    let chart_h = height.saturating_sub(16).clamp(6, 26);
    let chart_body = render_constellation_chart(app.constellation.as_ref(), inner, chart_h);
    let title = if app.device == DEVICE_HACKRF {
        "HACKRF ONE"
    } else {
        "ANTSDR E310"
    };
    let status_style = if app.status_err {
        bad_style()
    } else {
        dim_style()
    };
    let mut lines = Vec::new();
    lines.extend(frame_box(
        &format!("{title}  ·  CONSTELLATION / СОЗВЕЗДИЕ"),
        header,
        w,
    ));
    lines.extend(frame_box(
        "MODULATION / МОДУЛЯЦИЯ  (? = legend/легенда)",
        info_lines,
        w,
    ));
    lines.extend(frame_box(
        "CONSTELLATION / СОЗВЕЗДИЕ  I→ Q↑  ±1.5 (RMS=1)",
        chart_body,
        w,
    ));
    lines.push(line_styled(app.status.clone(), status_style));
    lines.push(line_styled(
        format!(
            "←/→ tune/частота  [1] 1 kHz  [2] 1 MHz  [3] 10 MHz  ↑/↓ step/шаг  [ ] poll/опрос {} ms",
            app.refresh_ms
        ),
        dim_style(),
    ));
    lines.push(line_styled(
        "m mod/модул.  k FEC/код-рейт  n symbol rate/симв. скор.  -/+ TrackBW/полоса  c conn/подкл  u USB  g gain/усил  p live/спектр  ? legend/легенда  q quit/выход",
        dim_style(),
    ));
    lines.truncate(height);
    lines
}

fn render_compare(app: &App, width: usize, height: usize) -> Vec<Line<'static>> {
    let w = width.max(24);
    let inner = w.saturating_sub(4).max(30);
    let mut lines = Vec::new();
    let baseline_name = if app.shapes.is_empty() {
        "-".to_string()
    } else {
        app.shapes[app.base]
            .path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    lines.extend(frame_box(
        "COMPARE SAVED SHAPES / СРАВНЕНИЕ ФОРМ",
        vec![line_styled(
            format!(
                "dir/папка: {}  ·  {} shape(s)/форм  ·  baseline/база: {}",
                app.dir.display(),
                app.shapes.len(),
                baseline_name
            ),
            dim_style(),
        )],
        w,
    ));
    if app.shapes.is_empty() {
        lines.push(line_styled(
            format!(
                "No saved shapes / нет сохранённых форм (*.json format antsdr-shape-v1) в {}",
                app.dir.display()
            ),
            bad_style(),
        ));
        lines.push(Line::default());
        lines.push(line_styled(
            "Tab live/спектр  r reload/обновить  ? legend/легенда  q quit/выход",
            dim_style(),
        ));
        return lines;
    }

    let max_rows = height.saturating_sub(19).clamp(3, 12);
    let start = if app.sel >= max_rows {
        app.sel - max_rows + 1
    } else {
        0
    };
    let end = (start + max_rows).min(app.shapes.len());
    let name_w = inner
        .saturating_sub(2 + 7 + 7 + 6 + 6 + 6 + 5 + 7 + 7 + 6 + 6 + 6 + 11)
        .clamp(10, 40);
    let header_en = format!(
        "{:<width$} {:>7} {:>7} {:>6} {:>6} {:>6} {:>5} {:>7} {:>7} {:>6} {:>6} {:>6}",
        "signal",
        "Level",
        "Power",
        "SNR",
        "w3",
        "w10",
        "R10",
        "dLevel",
        "dPower",
        "dSNR",
        "dR",
        "ShapeΔ",
        width = name_w + 2
    );
    let header_ru = format!(
        "{:<width$} {:>7} {:>7} {:>6} {:>6} {:>6} {:>5} {:>7} {:>7} {:>6} {:>6} {:>6}",
        "имя",
        "Уровень",
        "Мощн.",
        "ОСШ",
        "w3",
        "w10",
        "R10",
        "ΔУров.",
        "ΔМощ.",
        "ΔОСШ",
        "ΔR",
        "ΔФорма",
        width = name_w + 2
    );
    let mut body = vec![
        line_styled(header_en, dim_style()),
        line_styled(header_ru, dim_style()),
    ];
    let base_shape = &app.shapes[app.base].shape;
    for i in start..end {
        let e = &app.shapes[i];
        let cmp = compare_shapes(base_shape, &e.shape);
        let d_r = cmp
            .delta_r
            .map(|v| format!("{:+6.2}", v))
            .unwrap_or_else(|| "n/a".to_string());
        let r10 = cmp
            .other_r
            .map(|v| format!("{:.2}", v))
            .unwrap_or_else(|| "n/a".to_string());
        let shape_d = cmp
            .shape_rms
            .map(|v| format!("{:.2}", v))
            .unwrap_or_else(|| "n/a".to_string());
        let name_full = e
            .path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let name = truncate_name(&name_full, name_w);
        let mark = if i == app.base { "* " } else { "  " };
        let row = format!(
            "{}{:<width$} {:>7.2} {:>7.2} {:>6.2} {:>6} {:>6} {:>5} {:+7.2} {:+7.2} {:+6.2} {:>6} {:>6}",
            mark,
            name,
            e.shape.level_db,
            e.shape.power_db,
            e.shape.snr_db,
            fmt_opt(e.shape.width_3db_hz, 1e6, 2),
            fmt_opt(e.shape.width_10db_hz, 1e6, 2),
            r10,
            cmp.delta_level,
            cmp.delta_power,
            cmp.delta_snr,
            d_r,
            shape_d,
            width = name_w
        );
        let style = if i == app.sel {
            sel_style()
        } else if i == app.base {
            base_style()
        } else {
            Style::default()
        };
        body.push(line_styled(row, style));
    }
    if app.shapes.len() > max_rows {
        body.push(line_styled(
            format!(
                "… {}–{} of {}  (↑/↓ scroll/прокрутка)",
                start + 1,
                end,
                app.shapes.len()
            ),
            dim_style(),
        ));
    }
    lines.extend(frame_box("DELTAS vs BASELINE / ОТЛИЧИЯ ОТ БАЗЫ", body, w));

    if app.sel < app.shapes.len() {
        let cmp = compare_shapes(base_shape, &app.shapes[app.sel].shape);
        let sel_shape = &app.shapes[app.sel].shape;
        let d_r = cmp
            .delta_r
            .map(|v| format!("{:+7.3}", v))
            .unwrap_or_else(|| "n/a".to_string());
        let shape_text = match cmp.shape_rms {
            Some(rms) => format!(
                "RMS {:.2} dB, max {:.2} dB",
                rms,
                cmp.shape_max.unwrap_or(f64::NAN)
            ),
            None => "n/a".to_string(),
        };
        let sel_name = app.shapes[app.sel]
            .path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let detail = vec![
            line_styled(
                format!(
                    "Baseline/База: {}",
                    truncate_name(&baseline_name, inner.saturating_sub(18))
                ),
                Style::default(),
            ),
            line_styled(
                format!(
                    "Selected/Выбрано: {}",
                    truncate_name(&sel_name, inner.saturating_sub(18))
                ),
                Style::default(),
            ),
            line_styled(
                format!(
                    "Widths/Ширины: w3 {}  w6 {}  w10 {}  w20 {}  OBW99 {} MHz",
                    fmt_opt(sel_shape.width_3db_hz, 1e6, 2),
                    fmt_opt(sel_shape.width_6db_hz, 1e6, 2),
                    fmt_opt(sel_shape.width_10db_hz, 1e6, 2),
                    fmt_opt(sel_shape.width_20db_hz, 1e6, 2),
                    fmt_opt(sel_shape.obw99_hz, 1e6, 2)
                ),
                Style::default(),
            ),
            line_styled(
                format!(
                    "Δ Level/Уровень {:+.2} dBFS/Hz  Δ Power/Мощн. {:+.2} dB  Δ SNR/ОСШ {:+.2} dB",
                    cmp.delta_level, cmp.delta_power, cmp.delta_snr
                ),
                Style::default(),
            ),
            line_styled(
                format!("Δ R10 {}   Shape/Форма: {}", d_r, shape_text),
                Style::default(),
            ),
        ];
        lines.extend(frame_box("DIFFERENCE / РАЗНИЦА", detail, w));

        if let Some((xs, diff)) = shape_diff_curve(base_shape, &sel_shape, 320) {
            let chart_rows = height.saturating_sub(lines.len() + 8).clamp(5, 11);
            if chart_rows >= 3 {
                let ch = render_diff_chart(&xs, &diff, inner, chart_rows);
                lines.extend(frame_box(
                    "ROLLOFF SHAPE DIFFERENCE / РАЗНИЦА ФОРМЫ  (selected − baseline, dB)",
                    ch,
                    w,
                ));
            }
        }
    }
    lines.push(line_styled(
        "↑/↓ select/выбор  Enter/b baseline/база  r reload/обновить  Tab live/спектр  ? legend/легенда  q quit/выход",
        dim_style(),
    ));
    lines.truncate(height);
    lines
}
