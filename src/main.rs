//! Armoury Crate in the terminal: power profiles, battery limit, fan curve and
//! lighting for the ROG Flow Z13, through `z13ctl`.

use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

use ratatui::{
    crossterm::event::{self, Event, KeyCode, KeyEventKind},
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
    DefaultTerminal, Frame,
};

const ACCENT: Color = Color::Rgb(0xe0, 0x4a, 0x5a);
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

struct App {
    panes: Vec<Pane>,
    focus: usize,
    status: Vec<(String, String)>,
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
            focus: PERFORMANCE,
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
        let (plugged, percent) = battery();
        let i = recommend(plugged, percent, self.cpu);
        if self.profile == Some(i) {
            self.message = format!("Auto Optimize: already on {}", PROFILES[i].1);
        } else {
            self.set_profile(i);
            self.message = format!("Auto Optimize: {}", self.message);
        }
    }

    fn toggle_autoswitch(&mut self) {
        let on = field(&self.status, "Power").contains("autoswitch");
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
        let panes = self.panes.len();
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return false,
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => {
                self.focus = (self.focus + 1) % panes
            }
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                self.focus = (self.focus + panes - 1) % panes
            }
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

    fn draw(&mut self, frame: &mut Frame) {
        let [header, body, input, footer] = Layout::vertical([
            Constraint::Length(5),
            Constraint::Min(10),
            Constraint::Length(3),
            Constraint::Length(1),
        ])
        .areas(frame.area());

        let stat = |label: &str, value: &str| {
            vec![
                Span::styled(format!("{label} "), Style::new().fg(DIM)),
                Span::styled(
                    format!("{value}   "),
                    Style::new().add_modifier(Modifier::BOLD),
                ),
            ]
        };
        let row = |keys: &[&str]| {
            Line::from(
                keys.iter()
                    .flat_map(|k| stat(k, field(&self.status, k)))
                    .collect::<Vec<_>>(),
            )
        };
        let mut first = row(&["APU", "Fans", "Battery"]);
        first.spans.extend(stat("CPU", &format!("{}%", self.cpu)));
        let lines = if self.available {
            vec![first, row(&["Profile", "Power"]), row(&["TDP"])]
        } else {
            vec![
                first,
                Line::styled(
                    "z13ctl is not answering: showing nothing, changing nothing",
                    Style::new().fg(ACCENT),
                ),
            ]
        };
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::new()
                    .borders(Borders::ALL)
                    .border_style(Style::new().fg(ACCENT))
                    .title(Span::styled(
                        " ARMOURY CRATE ",
                        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
                    )),
            ),
            header,
        );

        let [left, middle, right] = Layout::horizontal([
            Constraint::Percentage(34),
            Constraint::Percentage(33),
            Constraint::Percentage(33),
        ])
        .areas(body);
        let [limit, brightness, effect, bar_effect] = Layout::vertical([
            Constraint::Length(5),
            Constraint::Length(6),
            Constraint::Length(6),
            Constraint::Min(6),
        ])
        .areas(middle);
        let [keyboard, lightbar] =
            Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(right);
        let [left, ollama] =
            Layout::vertical([Constraint::Length(10), Constraint::Min(8)]).areas(left);
        let areas: [Rect; 8] = [
            left, limit, keyboard, lightbar, brightness, effect, ollama, bar_effect,
        ];
        let active = self.profile;
        for (i, pane) in self.panes.iter_mut().enumerate() {
            let focused = i == self.focus;
            let items: Vec<ListItem> = pane
                .items
                .iter()
                .enumerate()
                .map(|(row, text)| {
                    let current = i == PERFORMANCE && active == Some(row);
                    let style = if current {
                        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new()
                    };
                    ListItem::new(format!("{}{text}", if current { "● " } else { "  " }))
                        .style(style)
                })
                .collect();
            let border = if focused {
                Style::new().fg(ACCENT)
            } else {
                Style::new().fg(DIM)
            };
            let list = List::new(items)
                .block(
                    Block::new()
                        .borders(Borders::ALL)
                        .border_style(border)
                        .title(format!(" {} ", pane.title)),
                )
                .highlight_style(if focused {
                    Style::new().add_modifier(Modifier::REVERSED)
                } else {
                    Style::new()
                });
            frame.render_stateful_widget(list, areas[i], &mut pane.state);
        }

        let (title, text) = match &self.curve {
            Some(curve) => (
                " Fan curve: eight temp:percent pairs, empty to reset, Enter to apply, Esc to cancel ",
                format!("{curve}▏"),
            ),
            None => (" Last action ", self.message.clone()),
        };
        frame.render_widget(
            Paragraph::new(text).block(
                Block::new()
                    .borders(Borders::ALL)
                    .border_style(Style::new().fg(DIM))
                    .title(title),
            ),
            input,
        );
        frame.render_widget(
            Paragraph::new("Tab pane  ↑↓ move  Enter apply  o Optimize  a Autoswitch  f fans  w Ollama  p Z13 preset  r reload  q quit")
                .style(Style::new().fg(DIM)),
            footer,
        );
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
