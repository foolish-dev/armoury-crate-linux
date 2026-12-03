//! Armoury Crate in the terminal: power profiles, battery limit, fan curve and
//! lighting for the ROG Flow Z13, through `z13ctl`.

use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::OnceLock,
    time::{Duration, Instant},
};

use ratatui::{
    crossterm::event::{self, Event, KeyCode, KeyEventKind},
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Clear, LineGauge, List, ListItem, ListState, Padding, Paragraph,
        Sparkline, Tabs, Wrap,
    },
    DefaultTerminal, Frame,
};

/// The accent when the desktop has no palette to follow.
const CRIMSON: Color = Color::Rgb(0xe0, 0x4a, 0x5a);

/// The primary colour of a Noctalia palette file (its dark variant comes first).
fn parse_primary(json: &str) -> Option<Color> {
    let rest = &json[json.find("\"mPrimary\"")?..];
    let hash = rest.find('#')?;
    let n = u32::from_str_radix(rest.get(hash + 1..hash + 7)?, 16).ok()?;
    Some(Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

/// The accent: the desktop palette's primary, which grogu rewrites for every
/// wallpaper, so the app matches the bar. Read once, at startup.
fn accent() -> Color {
    static ACCENT: OnceLock<Color> = OnceLock::new();
    *ACCENT.get_or_init(|| {
        std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join(".config/noctalia/palettes/Grogu.json"))
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|json| parse_primary(&json))
            .unwrap_or(CRIMSON)
    })
}

/// Behind the highlighted row: the accent, dark enough that swatches and marks
/// stay readable on it.
fn selected() -> Color {
    match accent() {
        Color::Rgb(r, g, b) => {
            let dark = |c: u8| (c as u16 * 2 / 5) as u8;
            Color::Rgb(dark(r), dark(g), dark(b))
        }
        other => other,
    }
}
const DIM: Color = Color::DarkGray;

/// (label, name, z13ctl firmware profile, TDP override in watts)
const PROFILES: [(&str, &str, &str, Option<u32>); 8] = [
    ("Emergency  10W", "emergency", "quiet", Some(10)),
    ("Battery    18W", "battery", "quiet", Some(18)),
    ("Efficient  30W", "efficient", "quiet", Some(30)),
    ("Silent", "quiet", "quiet", None),
    ("Balanced   40W", "balanced", "balanced", Some(40)),
    ("Turbo      55W", "performance", "performance", Some(55)),
    ("Gaming     70W", "gaming", "performance", Some(70)),
    ("Maximum    90W", "maximum", "performance", Some(90)),
];
const LIMITS: [u32; 3] = [60, 80, 100];
const COLOURS: [(&str, &str); 8] = [
    ("Cyan", "00C8FF"),
    ("Green", "00D26A"),
    ("Yellow", "FFD000"),
    ("Orange", "FF7A00"),
    ("Red", "FF0000"),
    ("Pink", "FF2D95"),
    ("Purple", "9B4DFF"),
    ("White", "FFFFFF"),
];
const LEVELS: [&str; 4] = ["off", "low", "medium", "high"];
const EFFECTS: [&str; 4] = ["static", "rainbow", "breathe", "cycle"];

/// Auto Optimize thresholds, the same as the tray app's.
const CRITICAL_BATTERY: u32 = 15;
const LOW_BATTERY: u32 = 40;
const BUSY_CPU: u32 = 60;

/// The profile Auto Optimize applies, as an index into `PROFILES`. On battery
/// the charge decides; on mains the CPU load does. An unknown power source is
/// treated as mains and an unknown charge as a healthy one.
fn recommend(plugged: Option<bool>, percent: Option<u32>, cpu: u32) -> usize {
    let name = if plugged == Some(false) {
        match percent {
            Some(p) if p <= CRITICAL_BATTERY => "emergency",
            Some(p) if p <= LOW_BATTERY => "battery",
            _ => "efficient",
        }
    } else if cpu >= BUSY_CPU {
        "performance"
    } else {
        "balanced"
    };
    PROFILES.iter().position(|p| p.1 == name).unwrap_or(4)
}

/// Ollama server settings worth tuning on this machine: label, the variable
/// `ollama serve` reads, and the values offered. Not set means Ollama's default.
const OLLAMA_OPTIONS: [(&str, &str, &[&str]); 6] = [
    (
        "Keep alive",
        "OLLAMA_KEEP_ALIVE",
        &["5m", "30m", "2h", "-1"],
    ),
    (
        "Loaded models",
        "OLLAMA_MAX_LOADED_MODELS",
        &["1", "2", "3"],
    ),
    ("Parallel requests", "OLLAMA_NUM_PARALLEL", &["1", "2", "4"]),
    (
        "Context length",
        "OLLAMA_CONTEXT_LENGTH",
        &["4096", "8192", "16384", "32768", "65536"],
    ),
    ("Flash attention", "OLLAMA_FLASH_ATTENTION", &["0", "1"]),
    (
        "KV cache type",
        "OLLAMA_KV_CACHE_TYPE",
        &["f16", "q8_0", "q4_0"],
    ),
];
/// The Flow Z13 preset, in the order of `OLLAMA_OPTIONS`. The machine runs one
/// model out of shared memory, so: keep it resident, never load a second or
/// split the context between requests, and halve the KV cache with q8_0 (which
/// needs flash attention). Context length stays with the model.
const OLLAMA_Z13: [Option<&str>; 6] = [
    Some("2h"),
    Some("1"),
    Some("1"),
    None,
    Some("1"),
    Some("q8_0"),
];
/// What each option is for, in the order of `OLLAMA_OPTIONS`.
const OLLAMA_HELP: [&str; 6] = [
    "How long a model stays in memory after its last request. Longer saves the reload; -1 never unloads.",
    "How many models may be loaded at once. Each one takes its full size in memory.",
    "Requests a model answers at the same time. Each one needs its own share of the context.",
    "Context window for models that do not set their own. Larger uses more memory.",
    "A faster attention path. The quantised KV cache types need it on.",
    "Precision of the context cache. q8_0 halves its size for a very small speed cost; q4_0 quarters it.",
];
/// Sorts after other drop-ins, so what is chosen here wins.
const OLLAMA_DROPIN: &str = "/etc/systemd/system/ollama.service.d/zz-armoury-crate.conf";

/// The value of each option in a unit's `Environment=` property.
fn ollama_values(environment: &str) -> Vec<Option<String>> {
    OLLAMA_OPTIONS
        .iter()
        .map(|(_, var, _)| {
            environment
                .split_whitespace()
                .filter_map(|pair| pair.split_once('='))
                .find(|(k, _)| k == var)
                .map(|(_, v)| v.to_string())
        })
        .collect()
}

/// The option's next value: through the offered ones, then back to the default.
fn next_value(current: Option<&str>, offered: &[&str]) -> Option<String> {
    let next = match current.and_then(|c| offered.iter().position(|o| *o == c)) {
        Some(i) => i + 1,
        None => 0,
    };
    offered.get(next).map(|v| v.to_string())
}

/// A systemd drop-in that sets every option, or clears it where the default is wanted.
fn ollama_dropin(values: &[Option<String>]) -> String {
    let mut text =
        String::from("# Written by Armoury Crate; edit there, or delete this file.\n[Service]\n");
    for ((_, var, _), value) in OLLAMA_OPTIONS.iter().zip(values) {
        text += &match value {
            Some(v) => format!("Environment=\"{var}={v}\"\n"),
            None => format!("UnsetEnvironment={var}\n"),
        };
    }
    text
}

fn ollama_environment() -> String {
    Command::new("systemctl")
        .args(["show", "ollama", "-p", "Environment", "--value"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Run z13ctl, falling back to `sudo -n` when the plain call fails, as the
/// tray app does. Returns whether it succeeded and what it printed.
fn z13ctl(args: &[&str]) -> (bool, String) {
    let mut last = String::from("z13ctl could not be run");
    for sudo in [false, true] {
        let mut cmd = if sudo {
            let mut c = Command::new("sudo");
            c.args(["-n", "z13ctl"]);
            c
        } else {
            Command::new("z13ctl")
        };
        if let Ok(out) = cmd.args(args).output() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if out.status.success() {
                return (true, text);
            }
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            last = if err.is_empty() { text } else { err };
        }
    }
    (false, last)
}

/// `Key: value` lines of `z13ctl status`, e.g. `APU: 47°C`.
fn parse_status(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

fn field<'a>(status: &'a [(String, String)], key: &str) -> &'a str {
    status
        .iter()
        .find(|(k, _)| k == key)
        .map_or("--", |(_, v)| v.as_str())
}

/// (plugged, percent) from the first power supply that reports a charge.
fn battery() -> (Option<bool>, Option<u32>) {
    let Ok(dir) = fs::read_dir("/sys/class/power_supply") else {
        return (None, None);
    };
    for entry in dir.flatten() {
        let read = |f: &str| fs::read_to_string(entry.path().join(f)).ok();
        // A stylus or mouse also appears here as a battery; its scope is Device.
        let is = |f: &str, want: &str| read(f).is_some_and(|v| v.trim() == want);
        if !is("type", "Battery") || is("scope", "Device") {
            continue;
        }
        if let (Some(status), Some(cap)) = (read("status"), read("capacity")) {
            let plugged = !status.trim().eq_ignore_ascii_case("discharging");
            return (Some(plugged), cap.trim().parse().ok());
        }
    }
    (None, None)
}

/// (busy, total) jiffies from the first line of /proc/stat.
fn cpu_times() -> Option<(u64, u64)> {
    let stat = fs::read_to_string("/proc/stat").ok()?;
    let nums: Vec<u64> = stat
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .filter_map(|n| n.parse().ok())
        .collect();
    if nums.len() < 5 {
        return None;
    }
    let total: u64 = nums.iter().take(8).sum();
    Some((total - nums[3] - nums[4], total))
}

/// Where the tray app keeps the profile name, so both front ends agree.
/// Which profile the machine is in, from the `Profile` and `TDP` lines of
/// `z13ctl status`. A set TDP reads as `custom`, and the wattage tells the
/// profiles apart; a firmware profile left at its own TDP is only one of ours
/// when we have a profile without a TDP for it.
fn live_profile(profile: &str, tdp: &str) -> Option<usize> {
    let name = profile.split_whitespace().next()?;
    if name == "custom" {
        let watts = tdp.split('W').next()?.trim().parse().ok()?;
        PROFILES.iter().position(|p| p.3 == Some(watts))
    } else {
        PROFILES.iter().position(|p| p.3.is_none() && p.2 == name)
    }
}

struct Pane {
    title: &'static str,
    items: Vec<String>,
    state: ListState,
}

impl Pane {
    fn new(title: &'static str, items: Vec<String>) -> Self {
        let mut state = ListState::default();
        state.select(Some(0));
        Self {
            title,
            items,
            state,
        }
    }
    fn selected(&self) -> usize {
        self.state.selected().unwrap_or(0)
    }
    fn step(&mut self, down: bool) {
        let n = self.items.len();
        let i = self.selected();
        self.state
            .select(Some(if down { (i + 1) % n } else { (i + n - 1) % n }));
    }
}

const PERFORMANCE: usize = 0;
const LIMIT: usize = 1;
const KEYBOARD: usize = 2;
const LIGHTBAR: usize = 3;
const BRIGHTNESS: usize = 4;
const EFFECT: usize = 5;
const OLLAMA: usize = 6;
const LIGHTBAR_EFFECT: usize = 7;

/// The sections, and the panes each one shows in the order ←→ visits them.
const TABS: [(&str, &[usize]); 3] = [
    ("Power", &[PERFORMANCE, LIMIT]),
    (
        "Lighting",
        &[KEYBOARD, EFFECT, BRIGHTNESS, LIGHTBAR, LIGHTBAR_EFFECT],
    ),
    ("Ollama", &[OLLAMA]),
];
/// Samples kept for the header's graphs.
const HISTORY: usize = 120;

fn rgb(hex: &str) -> Color {
    let n = u32::from_str_radix(hex, 16).unwrap_or(0);
    Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

fn panel(title: &str, focused: bool) -> Block<'static> {
    let (border, name) = if focused {
        (
            Style::new().fg(accent()),
            Style::new().fg(accent()).add_modifier(Modifier::BOLD),
        )
    } else {
        (Style::new().fg(DIM), Style::new())
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Span::styled(format!(" {title} "), name))
}

/// A panel for text, which unlike a list brings no margin of its own.
fn text_panel(title: &str, focused: bool) -> Block<'static> {
    panel(title, focused).padding(Padding::horizontal(1))
}

/// `key label` pairs for the bottom line.
fn keys(pairs: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (key, label) in pairs {
        spans.push(Span::styled(
            format!(" {key} "),
            Style::new().fg(accent()).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(format!("{label} "), Style::new().fg(DIM)));
    }
    Line::from(spans)
}

struct App {
    panes: Vec<Pane>,
    tab: usize,
    focus: usize,
    status: Vec<(String, String)>,
    plugged: Option<bool>,
    percent: Option<u32>,
    cpu_history: Vec<u64>,
    temp_history: Vec<u64>,
    available: bool,
    profile: Option<usize>,
    cpu: u32,
    cpu_prev: Option<(u64, u64)>,
    message: String,
    /// The fan curve being typed, when the input line is open.
    curve: Option<String>,
    /// Ollama options as shown, and as the service has them.
    ollama: Vec<Option<String>>,
    ollama_live: Vec<Option<String>>,
}

impl App {
    fn new() -> Self {
        let colours = || {
            let mut v: Vec<String> = COLOURS.iter().map(|c| c.0.to_string()).collect();
            v.push("Off".into());
            v
        };
        let strs = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut app = Self {
            panes: vec![
                Pane::new(
                    "Performance",
                    PROFILES.iter().map(|p| p.0.to_string()).collect(),
                ),
                Pane::new(
                    "Battery limit",
                    LIMITS.iter().map(|l| format!("{l}%")).collect(),
                ),
                Pane::new("Keyboard colour", colours()),
                Pane::new("Lightbar colour", colours()),
                Pane::new("Keyboard brightness", strs(&LEVELS)),
                Pane::new("Keyboard effect", strs(&EFFECTS)),
                Pane::new("Ollama", Vec::new()),
                Pane::new("Lightbar effect", strs(&EFFECTS)),
            ],
            tab: 0,
            focus: PERFORMANCE,
            plugged: None,
            percent: None,
            cpu_history: Vec::new(),
            temp_history: Vec::new(),
            status: Vec::new(),
            available: false,
            profile: None,
            cpu: 0,
            cpu_prev: cpu_times(),
            message: String::new(),
            curve: None,
            ollama: Vec::new(),
            ollama_live: Vec::new(),
        };
        app.load_ollama();
        app.refresh();
        if let Some(i) = app.profile {
            app.panes[PERFORMANCE].state.select(Some(i));
        }
        if let Some(i) = app
            .limit()
            .and_then(|l| LIMITS.iter().position(|x| *x == l))
        {
            app.panes[LIMIT].state.select(Some(i));
        }
        app
    }

    fn refresh(&mut self) {
        let (ok, text) = z13ctl(&["status"]);
        self.available = ok;
        if ok {
            self.status = parse_status(&text);
            self.profile = live_profile(field(&self.status, "Profile"), field(&self.status, "TDP"));
        }
        if let (Some(prev), Some(now)) = (self.cpu_prev, cpu_times()) {
            if now.1 > prev.1 {
                self.cpu = ((now.0.saturating_sub(prev.0)) * 100 / (now.1 - prev.1)) as u32;
            }
            self.cpu_prev = Some(now);
        }
        (self.plugged, self.percent) = battery();
        let temp = field(&self.status, "APU")
            .split('°')
            .next()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0);
        for (history, value) in [
            (&mut self.cpu_history, self.cpu as u64),
            (&mut self.temp_history, temp),
        ] {
            history.push(value);
            if history.len() > HISTORY {
                history.remove(0);
            }
        }
    }

    fn load_ollama(&mut self) {
        self.ollama_live = ollama_values(&ollama_environment());
        self.ollama = self.ollama_live.clone();
        self.list_ollama();
    }

    fn list_ollama(&mut self) {
        self.panes[OLLAMA].items = OLLAMA_OPTIONS
            .iter()
            .enumerate()
            .map(|(i, (label, _, _))| {
                let value = self.ollama[i].as_deref().unwrap_or("default");
                let staged = if self.ollama[i] != self.ollama_live[i] {
                    " *"
                } else {
                    ""
                };
                format!("{label:<18}{value}{staged}")
            })
            .collect();
    }

    /// Stage the Flow Z13 preset and write it, in one step.
    fn optimize_ollama(&mut self) {
        self.ollama = OLLAMA_Z13.iter().map(|v| v.map(String::from)).collect();
        self.list_ollama();
        if self.ollama == self.ollama_live {
            self.message = "Ollama already has the Z13 preset".into();
        } else {
            self.write_ollama();
        }
    }

    /// Write the staged options as a drop-in and restart Ollama, as root via polkit.
    fn write_ollama(&mut self) {
        if self.ollama == self.ollama_live {
            self.message = "Ollama: nothing staged (Enter on an option changes it)".into();
            return;
        }
        // Root installs this file, so it must not sit where others can swap it.
        let staged = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("armoury-crate-ollama.conf");
        let result = fs::write(&staged, ollama_dropin(&self.ollama))
            .and_then(|_| {
                Command::new("pkexec")
                    .args(["--disable-internal-agent", "sh", "-c"])
                    .arg("install -Dm644 \"$1\" \"$2\" && systemctl daemon-reload && systemctl try-restart ollama")
                    .arg("sh")
                    .arg(&staged)
                    .arg(OLLAMA_DROPIN)
                    .output()
            })
            .map(|o| {
                (
                    o.status.success(),
                    String::from_utf8_lossy(&o.stderr).trim().to_string(),
                )
            })
            .unwrap_or_else(|e| (false, e.to_string()));
        let _ = fs::remove_file(&staged);
        self.load_ollama();
        self.report("Ollama options written, service restarted", result);
    }

    fn report(&mut self, what: &str, result: (bool, String)) {
        self.message = if result.0 {
            what.to_string()
        } else {
            format!("{what} failed: {}", result.1.lines().next().unwrap_or(""))
        };
        self.refresh();
    }

    fn set_profile(&mut self, i: usize) {
        let (label, _, firmware, tdp) = PROFILES[i];
        let mut result = z13ctl(&["profile", "--set", firmware]);
        if result.0 {
            if let Some(watts) = tdp {
                let watts = watts.to_string();
                let mut args = vec!["tdp", "--set", watts.as_str()];
                if tdp > Some(75) {
                    args.push("--force");
                }
                result = z13ctl(&args);
            }
            self.panes[PERFORMANCE].state.select(Some(i));
        }
        self.report(
            &format!(
                "Profile: {}",
                label.split_whitespace().next().unwrap_or(label)
            ),
            result,
        );
    }

    fn auto_optimize(&mut self) {
        let i = recommend(self.plugged, self.percent, self.cpu);
        if self.profile == Some(i) {
            self.message = format!("Auto Optimize: already on {}", PROFILES[i].1);
        } else {
            self.set_profile(i);
            self.message = format!("Auto Optimize: {}", self.message);
        }
    }

    fn autoswitch(&self) -> bool {
        field(&self.status, "Power").contains("autoswitch")
    }

    /// The charge limit in force, from `100% (limit: 80%)`.
    fn limit(&self) -> Option<u32> {
        let (_, limit) = field(&self.status, "Battery").split_once("limit:")?;
        limit.trim().trim_end_matches("%)").parse().ok()
    }

    fn switch_tab(&mut self, tab: usize) {
        self.tab = tab % TABS.len();
        self.focus = TABS[self.tab].1[0];
    }

    fn step_pane(&mut self, forward: bool) {
        let panes = TABS[self.tab].1;
        let at = panes.iter().position(|p| *p == self.focus).unwrap_or(0);
        let next = if forward {
            at + 1
        } else {
            at + panes.len() - 1
        };
        self.focus = panes[next % panes.len()];
    }

    fn toggle_autoswitch(&mut self) {
        let on = self.autoswitch();
        let result = z13ctl(&["autoswitch", if on { "--off" } else { "--on" }]);
        self.report(
            if on {
                "Auto Switch off"
            } else {
                "Auto Switch on"
            },
            result,
        );
    }

    fn apply(&mut self) {
        let i = self.panes[self.focus].selected();
        match self.focus {
            PERFORMANCE => self.set_profile(i),
            LIMIT => {
                let limit = LIMITS[i].to_string();
                let result = z13ctl(&["batterylimit", "--set", &limit]);
                self.report(&format!("Battery limit {limit}%"), result);
            }
            KEYBOARD | LIGHTBAR => {
                let zone = if self.focus == KEYBOARD {
                    "keyboard"
                } else {
                    "lightbar"
                };
                let result = match COLOURS.get(i) {
                    Some((_, hex)) => z13ctl(&["--device", zone, "apply", "--color", hex]),
                    None => z13ctl(&["--device", zone, "off"]),
                };
                let what = COLOURS.get(i).map_or("off", |c| c.0);
                self.report(&format!("{zone}: {what}"), result);
            }
            BRIGHTNESS => {
                let result = z13ctl(&["--device", "keyboard", "brightness", LEVELS[i]]);
                self.report(&format!("Keyboard brightness {}", LEVELS[i]), result);
            }
            EFFECT | LIGHTBAR_EFFECT => {
                let (zone, colours) = if self.focus == EFFECT {
                    ("keyboard", KEYBOARD)
                } else {
                    ("lightbar", LIGHTBAR)
                };
                // The effect keeps the colour highlighted in the zone's colour
                // pane; without one z13ctl would fall back to red.
                let mut args = vec!["--device", zone, "apply", "--mode", EFFECTS[i]];
                if let Some((_, hex)) = COLOURS.get(self.panes[colours].selected()) {
                    args.extend(["--color", hex]);
                }
                let result = z13ctl(&args);
                self.report(&format!("{zone} effect {}", EFFECTS[i]), result);
            }
            OLLAMA => {
                let (label, _, offered) = OLLAMA_OPTIONS[i];
                self.ollama[i] = next_value(self.ollama[i].as_deref(), offered);
                self.list_ollama();
                self.message = format!(
                    "Ollama {label} staged: w writes it and restarts Ollama, unloading any model"
                );
            }
            _ => {}
        }
    }

    /// Handle a key; returns false to quit.
    fn key(&mut self, code: KeyCode) -> bool {
        if let Some(curve) = &mut self.curve {
            match code {
                KeyCode::Esc => self.curve = None,
                KeyCode::Backspace => {
                    curve.pop();
                }
                KeyCode::Char(c) => curve.push(c),
                KeyCode::Enter => {
                    let text = self.curve.take().unwrap_or_default();
                    let result = if text.trim().is_empty() {
                        z13ctl(&["fancurve", "--reset"])
                    } else {
                        z13ctl(&["fancurve", "--set", text.trim()])
                    };
                    self.report("Fan curve", result);
                }
                _ => {}
            }
            return true;
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return false,
            KeyCode::Tab => self.switch_tab(self.tab + 1),
            KeyCode::BackTab => self.switch_tab(self.tab + TABS.len() - 1),
            KeyCode::Char(c @ '1'..='3') => self.switch_tab(c as usize - '1' as usize),
            KeyCode::Right | KeyCode::Char('l') => self.step_pane(true),
            KeyCode::Left | KeyCode::Char('h') => self.step_pane(false),
            KeyCode::Down | KeyCode::Char('j') => self.panes[self.focus].step(true),
            KeyCode::Up | KeyCode::Char('k') => self.panes[self.focus].step(false),
            KeyCode::Enter | KeyCode::Char(' ') => self.apply(),
            KeyCode::Char('o') => self.auto_optimize(),
            KeyCode::Char('a') => self.toggle_autoswitch(),
            KeyCode::Char('f') => self.curve = Some(String::new()),
            KeyCode::Char('w') => self.write_ollama(),
            KeyCode::Char('p') => self.optimize_ollama(),
            KeyCode::Char('r') => {
                self.load_ollama();
                self.refresh();
                self.message = "Refreshed".into();
            }
            _ => {}
        }
        true
    }

    fn list(&mut self, frame: &mut Frame, area: Rect, pane: usize) {
        let focused = pane == self.focus;
        let limit = self.limit();
        let mark = |on: bool, text: &str| {
            let item = ListItem::new(format!("{} {text}", if on { "●" } else { " " }));
            if on {
                item.style(Style::new().fg(accent()).add_modifier(Modifier::BOLD))
            } else {
                item
            }
        };
        let items: Vec<ListItem> = self.panes[pane]
            .items
            .iter()
            .enumerate()
            .map(|(row, text)| match pane {
                PERFORMANCE => mark(self.profile == Some(row), text),
                LIMIT => mark(limit == Some(LIMITS[row]), text),
                KEYBOARD | LIGHTBAR => {
                    let swatch = match COLOURS.get(row) {
                        Some((_, hex)) => Span::styled("██ ", Style::new().fg(rgb(hex))),
                        None => Span::styled("░░ ", Style::new().fg(DIM)),
                    };
                    ListItem::new(Line::from(vec![swatch, Span::raw(text.clone())]))
                }
                _ => ListItem::new(text.clone()),
            })
            .collect();
        // No foreground here: it would repaint the colour swatches.
        let highlight = if focused {
            Style::new().bg(selected()).add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD)
        };
        let list = List::new(items)
            .block(panel(self.panes[pane].title, focused))
            .highlight_style(highlight)
            .highlight_symbol("▸ ");
        frame.render_stateful_widget(list, area, &mut self.panes[pane].state);
    }

    /// The four cards under the title: temperature, load, battery, power.
    fn cards(&self, frame: &mut Frame, area: Rect) {
        let bold = Style::new().add_modifier(Modifier::BOLD);
        let dim = Style::new().fg(DIM);
        let cards: [Rect; 4] = Layout::horizontal([Constraint::Ratio(1, 4); 4]).areas(area);
        let rows = |frame: &mut Frame, area: Rect, title: &str| -> [Rect; 2] {
            let block = panel(title, false);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            Layout::vertical([Constraint::Length(1); 2]).areas(inner)
        };
        let graph = |frame: &mut Frame, area: Rect, history: &[u64], max: u64| {
            let from = history.len().saturating_sub(area.width as usize);
            frame.render_widget(
                Sparkline::default()
                    .data(history[from..].iter().copied())
                    .max(max)
                    .style(Style::new().fg(accent())),
                area,
            );
        };

        let [top, bottom] = rows(frame, cards[0], "Temperature");
        let fans = field(&self.status, "Fans").replace(", mode:", " ·");
        frame.render_widget(
            Line::from(vec![
                Span::styled(format!(" {}  ", field(&self.status, "APU")), bold),
                Span::styled(fans, dim),
            ]),
            top,
        );
        graph(frame, bottom, &self.temp_history, 100);

        let [top, bottom] = rows(frame, cards[1], "CPU");
        frame.render_widget(Span::styled(format!(" {}%", self.cpu), bold), top);
        graph(frame, bottom, &self.cpu_history, 100);

        let [top, bottom] = rows(frame, cards[2], "Battery");
        let percent = self.percent.unwrap_or(0).min(100);
        frame.render_widget(
            LineGauge::default()
                .ratio(percent as f64 / 100.0)
                .label(Span::styled(format!(" {percent}%"), bold))
                .filled_style(Style::new().fg(accent()))
                .unfilled_style(dim),
            top,
        );
        let source = match self.plugged {
            Some(true) => "mains",
            Some(false) => "battery",
            None => "",
        };
        let limit = self
            .limit()
            .map_or(String::new(), |l| format!(" · limit {l}%"));
        frame.render_widget(Span::styled(format!(" {source}{limit}"), dim), bottom);

        let [top, bottom] = rows(frame, cards[3], "Power");
        let profile = match self.profile {
            Some(i) => PROFILES[i].0.split_whitespace().next().unwrap_or(""),
            None => field(&self.status, "Profile")
                .split_whitespace()
                .next()
                .unwrap_or(""),
        };
        let switching = if self.autoswitch() {
            "  autoswitch on"
        } else {
            ""
        };
        frame.render_widget(
            Line::from(vec![
                Span::styled(format!(" {profile}"), bold),
                Span::styled(switching, dim),
            ]),
            top,
        );
        let tdp: String = field(&self.status, "TDP")
            .split('/')
            .filter_map(|part| part.split_whitespace().next())
            .collect::<Vec<_>>()
            .join(" / ");
        frame.render_widget(Span::styled(format!(" {tdp}"), dim), bottom);
    }

    fn power_tab(&mut self, frame: &mut Frame, area: Rect) {
        let dim = Style::new().fg(DIM);
        let bold = Style::new().add_modifier(Modifier::BOLD);
        let [top, history] =
            Layout::vertical([Constraint::Length(15), Constraint::Min(0)]).areas(area);
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(42), Constraint::Percentage(58)]).areas(top);
        let [profiles, detail] =
            Layout::vertical([Constraint::Length(10), Constraint::Length(5)]).areas(left);
        let [limit, controls] =
            Layout::vertical([Constraint::Length(5), Constraint::Length(10)]).areas(right);
        self.list(frame, profiles, PERFORMANCE);
        self.list(frame, limit, LIMIT);

        let (label, _, firmware, tdp) = PROFILES[self.panes[PERFORMANCE].selected()];
        let name = label.split_whitespace().next().unwrap_or(label);
        let watts = tdp.map_or("the firmware's own".to_string(), |w| format!("{w} W"));
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(vec![
                    Span::styled("Firmware profile  ", dim),
                    Span::raw(firmware),
                ]),
                Line::from(vec![
                    Span::styled("Power limit       ", dim),
                    Span::raw(watts),
                ]),
            ])
            .block(text_panel(name, false)),
            detail,
        );

        let pick = recommend(self.plugged, self.percent, self.cpu);
        let pick_name = PROFILES[pick].0.split_whitespace().next().unwrap_or("");
        let why = match (self.plugged, self.percent) {
            (Some(false), Some(p)) => format!("on battery at {p}%"),
            _ => format!("on mains, CPU at {}%", self.cpu),
        };
        let switching = if self.autoswitch() { "on" } else { "off" };
        let entry = |name: &str, value: String, note: String| {
            Line::from(vec![
                Span::styled(format!("{name:<15}"), dim),
                Span::styled(value, bold),
                Span::styled(note, dim),
            ])
        };
        let hint = |text: &str| Line::styled(format!("{:15}{text}", ""), dim);
        frame.render_widget(
            Paragraph::new(vec![
                entry("Auto Optimize", pick_name.into(), format!("  ({why})")),
                hint("o applies it once"),
                Line::raw(""),
                entry("Autoswitch", switching.into(), String::new()),
                hint("a lets z13ctl follow the charger"),
                Line::raw(""),
                entry("Fans", field(&self.status, "Fans").into(), String::new()),
                hint("f sets a curve; empty returns to firmware"),
            ])
            .block(text_panel("Controls", false)),
            controls,
        );

        let [temp, cpu] =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .areas(history);
        for (area, title, data) in [
            (temp, "Temperature, last four minutes", &self.temp_history),
            (cpu, "CPU load, last four minutes", &self.cpu_history),
        ] {
            let block = panel(title, false);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            let from = data.len().saturating_sub(inner.width as usize);
            frame.render_widget(
                Sparkline::default()
                    .data(data[from..].iter().copied())
                    .max(100)
                    .style(Style::new().fg(accent())),
                inner,
            );
        }
    }

    fn lighting_tab(&mut self, frame: &mut Frame, area: Rect) {
        let columns: [Rect; 4] = Layout::horizontal([Constraint::Ratio(1, 4); 4]).areas(area);
        let [effect, brightness] =
            Layout::vertical([Constraint::Length(6), Constraint::Length(6)]).areas(columns[1]);
        let [bar_effect] = Layout::vertical([Constraint::Length(6)]).areas(columns[3]);
        let [keyboard] = Layout::vertical([Constraint::Length(11)]).areas(columns[0]);
        let [lightbar] = Layout::vertical([Constraint::Length(11)]).areas(columns[2]);
        self.list(frame, keyboard, KEYBOARD);
        self.list(frame, effect, EFFECT);
        self.list(frame, brightness, BRIGHTNESS);
        self.list(frame, lightbar, LIGHTBAR);
        self.list(frame, bar_effect, LIGHTBAR_EFFECT);
        let [_, note] =
            Layout::vertical([Constraint::Length(12), Constraint::Length(4)]).areas(area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::raw("An effect uses the colour highlighted in its zone's colour list."),
                Line::styled(
                    "The lists start on Cyan and Off, not on what the lights show now.",
                    Style::new().fg(DIM),
                ),
            ])
            .block(text_panel("How it applies", false)),
            note,
        );
    }

    fn ollama_tab(&mut self, frame: &mut Frame, area: Rect) {
        let dim = Style::new().fg(DIM);
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(42), Constraint::Percentage(58)])
                .areas(area);
        let [options, changes] =
            Layout::vertical([Constraint::Length(8), Constraint::Length(9)]).areas(left);
        let [about] = Layout::vertical([Constraint::Length(17)]).areas(right);
        self.list(frame, options, OLLAMA);

        let staged = (0..self.ollama.len())
            .filter(|i| self.ollama[*i] != self.ollama_live[*i])
            .count();
        let pending = if staged == 0 {
            Line::styled("Nothing staged. Enter steps the highlighted option.", dim)
        } else {
            Line::styled(
                format!("{staged} staged, marked *."),
                Style::new().fg(accent()).add_modifier(Modifier::BOLD),
            )
        };
        frame.render_widget(
            Paragraph::new(vec![
                pending,
                Line::raw(""),
                Line::raw("w writes the staged values and restarts Ollama, which unloads any loaded model."),
                Line::raw(""),
                Line::raw("p does the same with the Flow Z13 preset."),
            ])
            .wrap(Wrap { trim: true })
            .block(text_panel("Changes", false)),
            changes,
        );

        let i = self.panes[OLLAMA].selected();
        let (label, variable, offered) = OLLAMA_OPTIONS[i];
        let preset = OLLAMA_Z13[i].unwrap_or("default");
        let row = |name: &str, value: String| {
            Line::from(vec![
                Span::styled(format!("{name:<11}"), dim),
                Span::raw(value),
            ])
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::raw(OLLAMA_HELP[i]),
                Line::raw(""),
                row("Variable", variable.into()),
                row("Values", format!("default, {}", offered.join(", "))),
                row("Z13 preset", preset.into()),
                Line::raw(""),
                Line::styled(format!("Written to {OLLAMA_DROPIN}"), dim),
            ])
            .wrap(Wrap { trim: true })
            .block(text_panel(label, false)),
            about,
        );
    }

    fn draw(&mut self, frame: &mut Frame) {
        let dim = Style::new().fg(DIM);
        let strong = Style::new().fg(accent()).add_modifier(Modifier::BOLD);
        let [title, cards, tabs, body, message, help] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(1),
            Constraint::Min(12),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());

        frame.render_widget(
            Line::from(vec![
                Span::styled(" ARMOURY CRATE", strong),
                Span::styled("  ROG Flow Z13", dim),
            ]),
            title,
        );
        frame.render_widget(
            Paragraph::new(Span::styled(
                concat!("v", env!("CARGO_PKG_VERSION"), " "),
                dim,
            ))
            .alignment(Alignment::Right),
            title,
        );
        self.cards(frame, cards);
        frame.render_widget(
            Tabs::new(
                TABS.iter()
                    .enumerate()
                    .map(|(i, (name, _))| format!(" {} {name} ", i + 1)),
            )
            .select(self.tab)
            .style(dim)
            .highlight_style(
                Style::new()
                    .bg(accent())
                    .fg(Color::Black)
                    .add_modifier(Modifier::BOLD),
            )
            .divider("")
            .padding("", " "),
            tabs,
        );
        match self.tab {
            0 => self.power_tab(frame, body),
            1 => self.lighting_tab(frame, body),
            _ => self.ollama_tab(frame, body),
        }

        let status = if !self.available {
            Line::styled(
                " z13ctl is not answering: showing nothing, changing nothing",
                strong,
            )
        } else if self.message.is_empty() {
            Line::raw("")
        } else {
            Line::from(vec![
                Span::styled(" › ", strong),
                Span::raw(self.message.clone()),
            ])
        };
        frame.render_widget(status, message);

        let mut pairs = vec![
            ("Tab", "section"),
            ("←→", "pane"),
            ("↑↓", "move"),
            ("Enter", "apply"),
        ];
        pairs.extend(match self.tab {
            0 => vec![("o", "optimize"), ("a", "autoswitch"), ("f", "fan curve")],
            1 => vec![],
            _ => vec![("w", "write"), ("p", "Z13 preset")],
        });
        pairs.extend([("r", "reload"), ("q", "quit")]);
        frame.render_widget(keys(&pairs), help);

        if let Some(curve) = &self.curve {
            let [across] = Layout::horizontal([Constraint::Length(74)])
                .flex(Flex::Center)
                .areas(frame.area());
            let [popup] = Layout::vertical([Constraint::Length(5)])
                .flex(Flex::Center)
                .areas(across);
            frame.render_widget(Clear, popup);
            frame.render_widget(
                Paragraph::new(vec![
                    Line::raw(format!("{curve}▏")),
                    Line::raw(""),
                    Line::styled(
                        "eight temp:percent pairs · empty resets · Enter applies · Esc cancels",
                        dim,
                    ),
                ])
                .block(text_panel("Fan curve", true)),
                popup,
            );
        }
    }
}

fn run(mut terminal: DefaultTerminal) -> std::io::Result<()> {
    let mut app = App::new();
    let mut last = Instant::now();
    loop {
        terminal.draw(|frame| app.draw(frame))?;
        if event::poll(Duration::from_millis(500))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press && !app.key(key.code) {
                    return Ok(());
                }
            }
        }
        if last.elapsed() >= Duration::from_secs(2) {
            app.refresh();
            last = Instant::now();
        }
    }
}

fn main() -> std::io::Result<()> {
    let terminal = ratatui::init();
    let result = run(terminal);
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(plugged: Option<bool>, percent: Option<u32>, cpu: u32) -> &'static str {
        PROFILES[recommend(plugged, percent, cpu)].1
    }

    #[test]
    fn ollama_options_are_read_cycled_and_written() {
        let values = ollama_values("HOME=/x OLLAMA_KEEP_ALIVE=2h OLLAMA_KV_CACHE_TYPE=q8_0");
        assert_eq!(values[0].as_deref(), Some("2h"));
        assert_eq!(values[1], None);
        assert_eq!(next_value(None, &["1", "2"]).as_deref(), Some("1"));
        assert_eq!(next_value(Some("1"), &["1", "2"]).as_deref(), Some("2"));
        assert_eq!(next_value(Some("2"), &["1", "2"]), None);
        assert_eq!(next_value(Some("7"), &["1", "2"]).as_deref(), Some("1"));
        assert_eq!(OLLAMA_Z13.len(), OLLAMA_OPTIONS.len());
        for (value, (_, _, offered)) in OLLAMA_Z13.iter().zip(OLLAMA_OPTIONS) {
            assert!(value.is_none_or(|v| offered.contains(&v)));
        }
        let text = ollama_dropin(&values);
        assert!(text.contains("[Service]\nEnvironment=\"OLLAMA_KEEP_ALIVE=2h\"\n"));
        assert!(text.contains("UnsetEnvironment=OLLAMA_MAX_LOADED_MODELS\n"));
    }

    #[test]
    fn the_active_profile_is_read_from_the_machine() {
        let label = |p, t| live_profile(p, t).map(|i| PROFILES[i].1);
        let tdp = "40W (PL1) / 40W (PL2) / 45W (PL3)";
        assert_eq!(label("custom (platform: balanced)", tdp), Some("balanced"));
        assert_eq!(
            label("custom (platform: quiet)", "18W (PL1)"),
            Some("battery")
        );
        assert_eq!(label("custom (platform: balanced)", "52W (PL1)"), None);
        assert_eq!(label("quiet (platform: quiet)", "30W (PL1)"), Some("quiet"));
        assert_eq!(label("performance (platform: balanced)", "70W (PL1)"), None);
        assert_eq!(label("", ""), None);
    }

    #[test]
    fn every_section_draws_at_any_size() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = App::new();
        app.curve = Some("50:30".into());
        for (width, height) in [(109, 32), (40, 10), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            for tab in 0..TABS.len() {
                app.switch_tab(tab);
                terminal.draw(|frame| app.draw(frame)).unwrap();
            }
        }
        let mut terminal = Terminal::new(TestBackend::new(109, 32)).unwrap();
        app.curve = None;
        app.switch_tab(2);
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        for text in [
            "ARMOURY CRATE",
            "3 Ollama",
            "OLLAMA_KEEP_ALIVE",
            "Z13 preset",
        ] {
            assert!(screen.contains(text), "{text} is not on screen");
        }
    }

    #[test]
    fn the_accent_is_the_palette_primary() {
        let json = r##"{ "dark": { "mError": "#b01624", "mPrimary": "#5dc4e6" }, "light": { "mPrimary": "#000000" } }"##;
        assert_eq!(parse_primary(json), Some(Color::Rgb(0x5d, 0xc4, 0xe6)));
        assert_eq!(parse_primary("{}"), None);
        assert_eq!(parse_primary(r##"{"mPrimary": "#zz"}"##), None);
    }

    #[test]
    fn battery_charge_decides_the_profile() {
        assert_eq!(name(Some(false), Some(15), 99), "emergency");
        assert_eq!(name(Some(false), Some(16), 0), "battery");
        assert_eq!(name(Some(false), Some(40), 0), "battery");
        assert_eq!(name(Some(false), Some(41), 99), "efficient");
        assert_eq!(name(Some(false), None, 0), "efficient");
    }

    #[test]
    fn mains_load_decides_the_profile() {
        assert_eq!(name(Some(true), Some(100), 59), "balanced");
        assert_eq!(name(Some(true), Some(100), 60), "performance");
        assert_eq!(name(None, None, 80), "performance");
    }

    #[test]
    fn status_lines_are_split_on_the_first_colon() {
        let status = parse_status("APU:     47°C\nFans:    3300 RPM, mode: custom\nnoise\n");
        assert_eq!(field(&status, "APU"), "47°C");
        assert_eq!(field(&status, "Fans"), "3300 RPM, mode: custom");
        assert_eq!(field(&status, "TDP"), "--");
    }
}
