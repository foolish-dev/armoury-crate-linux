<img src="assets/logo.png" alt="Armoury Crate for Linux icon" width="96">

# Armoury Crate for Linux

A terminal app for the ASUS ROG Flow Z13 on Linux: power profiles, battery limit, fans, lighting and Ollama settings.

[![CI](https://github.com/foolish-dev/armoury-crate-linux/actions/workflows/ci.yml/badge.svg)](https://github.com/foolish-dev/armoury-crate-linux/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

`armoury-crate` is a Rust and [ratatui](https://ratatui.rs) front end for [`z13ctl`](https://github.com/dahui/z13ctl), which must be installed. It is for Flow Z13 owners who want the Windows Armoury Crate controls in a terminal. It is not an ASUS product.

![The Power section: status cards, performance profiles, battery limit, automation and history graphs](assets/screenshot.png)

| Lighting | Ollama |
|---|---|
| ![The Lighting section: colour lists with swatches, effects and brightness](assets/screenshot-lighting.png) | ![The Ollama section: six server settings with an explanation of the highlighted one](assets/screenshot-ollama.png) |

## Features

The screen has four live cards (Temperature, CPU, Battery, Power) above three sections: **Power**, **Lighting** and **Ollama**. Status refreshes every two seconds from `z13ctl status`, `/proc/stat` and `/sys/class/power_supply`.

- **Performance profiles**: eight, from Emergency (10 W) to Maximum (90 W). Each sets a z13ctl firmware profile (`quiet`, `balanced` or `performance`) and, except Silent, a TDP.

  | Profile | Firmware | TDP |
  |---|---|---|
  | Emergency | quiet | 10 W |
  | Battery | quiet | 18 W |
  | Efficient | quiet | 30 W |
  | Silent | quiet | firmware default |
  | Balanced | balanced | 40 W |
  | Turbo | performance | 55 W |
  | Gaming | performance | 70 W |
  | Maximum | performance | 90 W (sent with `--force`) |

- **Active profile marker**: read back from the TDP and firmware profile z13ctl reports, so it follows changes made by autoswitch or other tools. No profile is marked when the machine matches none of the eight.
- **Auto Optimize** (`o`): applies the profile for right now, once. On battery the charge decides: Emergency at 15% or less, Battery at 40% or less, Efficient above. On mains CPU load decides: Turbo at 60% or more, Balanced below.
- **Auto Switch** (`a`): toggles z13ctl's own `autoswitch`. z13ctl's daemon does the switching, so it keeps working after the app is closed. Set its AC and battery targets with `z13ctl autoswitch`.
- **Battery limit**: 60, 80 or 100%.
- **Fan curve** (`f`): type eight `temp:percent` pairs. An empty line resets the curve to the firmware's.
- **Lighting**: keyboard and lightbar colour (Cyan, Green, Yellow, Orange, Red, Pink, Purple, White or Off), keyboard brightness (off, low, medium, high), and the static, rainbow, breathe and cycle effects for each zone. An effect uses the colour highlighted in that zone's colour list.
- **Ollama**: six server settings for running local models on the machine.

  | Setting | Variable | Values offered |
  |---|---|---|
  | Keep alive | `OLLAMA_KEEP_ALIVE` | 5m, 30m, 2h, -1 |
  | Loaded models | `OLLAMA_MAX_LOADED_MODELS` | 1, 2, 3 |
  | Parallel requests | `OLLAMA_NUM_PARALLEL` | 1, 2, 4 |
  | Context length | `OLLAMA_CONTEXT_LENGTH` | 4096 to 65536 |
  | Flash attention | `OLLAMA_FLASH_ATTENTION` | 0, 1 |
  | KV cache type | `OLLAMA_KV_CACHE_TYPE` | f16, q8_0, q4_0 |

  `Enter` steps a setting through its values and back to Ollama's default. Changes are staged (marked `*`) until `w` writes them and restarts Ollama. `p` applies the Flow Z13 preset in one step: keep-alive 2h, one loaded model, one parallel request, flash attention on, q8_0 KV cache, context length left to the model. It does nothing if the service already has those values.
- **Accent colour**: the `mPrimary` of `~/.config/noctalia/palettes/Grogu.json` when that file exists, so on a desktop themed by [grogu](https://github.com/foolish-dev/grogu) the app matches the wallpaper. Otherwise crimson.

## Install

Needs `git` and `cargo`:

```bash
curl -fsSL https://raw.githubusercontent.com/foolish-dev/armoury-crate-linux/main/install.sh | sh
```

[install.sh](install.sh) clones the repo, runs `cargo install --locked`, and adds a desktop entry and icon under `$XDG_DATA_HOME` (default `~/.local/share`). Nothing is installed as root. Run it again to update. It warns if `z13ctl` is missing.

Or build from a clone:

```bash
cargo install --path . --locked
```

The binary is `armoury-crate` in cargo's bin directory.

## Keys

| Key | Action |
|---|---|
| `Tab` / `Shift+Tab`, `1` `2` `3` | switch section |
| `←` `→` or `h` `l` | previous / next list in the section |
| `↑` `↓` or `k` `j` | move within a list |
| `Enter` or `Space` | apply the highlighted entry |
| `o` | Auto Optimize |
| `a` | Auto Switch on or off |
| `f` | type a fan curve (`Enter` applies, `Esc` cancels) |
| `w` | write the staged Ollama settings and restart Ollama |
| `p` | apply the Flow Z13 Ollama preset |
| `r` | reload status and Ollama settings |
| `q` or `Esc` | quit |

## Armoury Crate button

The 2025 Flow Z13's Armoury Crate button sends `XF86Launch3`. Bind it to this command to toggle the app in a terminal:

```bash
pkill -x armoury-crate || kitty --class=armoury-crate -e armoury-crate
```

A compositor window rule on the `armoury-crate` class can make it a floating panel.

## How it works

- Every hardware action is a `z13ctl` call. If the plain call fails it is retried as `sudo -n z13ctl`, which only works where sudo allows z13ctl without a password.
- If `z13ctl status` does not answer, the app says so and changes nothing.
- Ollama settings are read from `systemctl show ollama -p Environment`. `w` writes a drop-in to `/etc/systemd/system/ollama.service.d/zz-armoury-crate.conf` via `pkexec`, then runs `systemctl daemon-reload` and `systemctl try-restart ollama`. This asks for polkit authorisation and unloads any loaded model. Settings left at default are written as `UnsetEnvironment=`. The file sorts last, so it overrides other drop-ins for those six variables; delete it to undo.

## Development

As CI runs it:

```bash
sh -n install.sh && shellcheck install.sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

All code is in `src/main.rs`. Before 1.0.0 this repository held a PyQt6 tray app distilled from [strix-halo-linux-setup](https://github.com/foolish-dev/strix-halo-linux-setup); it is in the history at commit `39c614e`.

## License

MIT, see [LICENSE](LICENSE). The app icon in `assets/logo.png` is original art under the same licence. "ROG" and "Armoury Crate" are trademarks of ASUSTeK Computer Inc. and are not licensed by this repository.
