# Armoury Crate for Linux

A terminal app for the ASUS ROG Flow Z13 on Linux: power profiles, battery
charge limit, fan curve and keyboard/lightbar lighting, under a live status
header. It is written in Rust with [ratatui](https://ratatui.rs) and drives
[`z13ctl`](https://github.com/dahui/z13ctl), which must be installed. It is not
an ASUS product.

Up to 0.x this repository held a PyQt6 tray app distilled from
[strix-halo-linux-setup](https://github.com/foolish-dev/strix-halo-linux-setup);
1.0.0 replaces it with the terminal app. The tray app is in the history, at
commit `39c614e`.

![The Power section: status cards, performance profiles, battery limit, automation and history graphs](assets/screenshot.png)

| Lighting | Ollama |
|---|---|
| ![The Lighting section: colour lists with swatches, effects and brightness](assets/screenshot-lighting.png) | ![The Ollama section: six server settings with an explanation of the highlighted one](assets/screenshot-ollama.png) |

The screen has three sections under a row of live cards (temperature and fans,
CPU load, battery, power): **Power**, **Lighting** and **Ollama**.

## What it does

- **Status**: APU temperature, fan speed, battery and charge limit, CPU load,
  active profile, power source and TDP, refreshed every two seconds.
- **Performance**: eight profiles from Emergency (10 W) to Maximum (90 W). Each
  sets a z13ctl firmware profile and, where it has one, a TDP.
- **Auto Optimize** (`o`): picks the profile for right now and applies it once.
  On battery the charge decides (Emergency at 15% or less, Battery at 40% or
  less, Efficient above that); on mains the CPU load decides (Turbo at 60% or
  more, Balanced below).
- **Auto Switch** (`a`): turns z13ctl's own `autoswitch` on or off. z13ctl's
  daemon does the switching, so it keeps following the charger after this app
  is closed. Its AC and battery targets are set with `z13ctl autoswitch`.
- **Battery limit**: 60, 80 or 100%.
- **Lighting**: a colour for the keyboard and for the lightbar, keyboard
  brightness, and the static, rainbow, breathe and cycle effects for each of
  the two. An effect uses the colour highlighted in that zone's colour pane.
- **Ollama**: six server settings for running local models on this machine:
  keep-alive, loaded models, parallel requests, context length, flash attention
  and KV cache type. `Enter` steps an option through its values and back to
  Ollama's default; changes are only staged (marked `*`) until `w` writes them
  to `/etc/systemd/system/ollama.service.d/zz-armoury-crate.conf` and restarts
  the `ollama` service, which unloads any loaded model. That step asks for
  authorisation through polkit. The file sorts last, so it overrides other
  drop-ins for those six settings; delete it to get them back.
  `p` applies the Flow Z13 preset in one step: keep-alive 2h, one loaded model,
  one parallel request, flash attention on, q8_0 KV cache, context length left
  to the model. It writes and restarts straight away, after the same
  authorisation, and does nothing if the service already has those values.
- **Fan curve** (`f`): type eight `temp:percent` pairs; an empty line hands the
  fans back to the firmware.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/foolish-dev/armoury-crate-linux/main/install.sh | sh
```

That needs `git` and `cargo`. It builds the app into cargo's bin directory
(`~/.cargo/bin/armoury-crate`) and adds a launcher entry with the ROG icon.
Nothing is installed as root; run it again to update. Read
[install.sh](install.sh) first if you prefer, or do the build by hand from a
clone:

```bash
cargo install --path . --locked
```

## Keys

| Key | Action |
|---|---|
| `Tab` / `1` `2` `3` | switch section |
| `←` `→` | next / previous list in the section |
| `↑` `↓` | move within a list |
| `Enter` | apply the highlighted entry |
| `o` | Auto Optimize |
| `a` | Auto Switch on or off |
| `f` | type a fan curve |
| `w` | write the staged Ollama options and restart Ollama |
| `p` | apply the Flow Z13 Ollama preset |
| `r` | reload |
| `q` | quit |

## On the Armoury Crate button

The 2025 Flow Z13's button sends `XF86Launch3`. Bound to this command it opens
the app in a terminal, and closes it if it is open:

```bash
pkill -x armoury-crate || kitty --class=armoury-crate -e armoury-crate
```

A window rule on the `armoury-crate` class makes it a floating panel.

## Notes

- Every action is a `z13ctl` call. If the plain call fails it is retried with
  `sudo -n`, which only works where sudo allows z13ctl without a password.
- The `●` beside a profile is read from the machine every two seconds, from
  the TDP and firmware profile z13ctl reports, so it follows changes made by
  autoswitch or another tool. No profile is marked when the machine is in a
  state none of the eight describes.
- The accent colour is the primary of Noctalia's `Grogu` palette
  (`~/.config/noctalia/palettes/Grogu.json`) when that file exists, so on a
  desktop themed by [grogu](https://github.com/foolish-dev/grogu) the app
  follows the wallpaper. Without it the accent is crimson.
- If `z13ctl` does not answer, the header says so and nothing is changed.

## Licence

MIT, see [LICENSE](LICENSE). The app icon in `assets/logo.png` is original art
and covered by the same licence. The names "ROG" and "Armoury Crate" are
trademarks of ASUSTeK Computer Inc. and are not licensed by this repository.
