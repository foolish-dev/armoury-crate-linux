# Armoury Crate for Linux

A system tray app and dashboard for the ASUS ROG Flow Z13 and other AMD Strix
Halo machines on Linux. It is a small PyQt6 front end to
[`z13ctl`](https://github.com/dahui/z13ctl): power profiles, TDP, battery charge
limit, fan curve and keyboard/lightbar colour, plus live temperature, load and
fan readings. On a machine without `z13ctl` it still runs, monitoring only.

It is distilled from the `command-center` directory of
[strix-halo-linux-setup](https://github.com/foolish-dev/strix-halo-linux-setup)
(version 6.10.0) into a repository of its own. It is not an ASUS product.

## What it does

- **Power**: eight profiles from Emergency (10 W) to Maximum (90 W), automatic
  switching between an AC and a battery profile, and a battery charge limit.
- **Auto Optimize**: one click picks the profile for right now. On battery the
  charge decides (Emergency at 15% or less, Battery at 40% or less, Efficient
  above that); on mains the CPU load decides (Turbo at 60% or more, Balanced
  below). It applies once and does not keep adjusting; Auto Switch is the
  setting that follows the charger.
- **Lighting**: static colours per zone (keyboard, lightbar), brightness, and
  the rainbow, colour-cycle and breathing effects.
- **Dashboard**: APU temperature, CPU load, battery state and fan speed, with a
  fan-curve editor.
- **Applied fixes**: when a checkout of
  [strix-halo-linux-setup](https://github.com/foolish-dev/strix-halo-linux-setup)
  is installed (`~/strix-halo-linux-setup`, `/opt/strix-halo-linux-setup` or
  `strix-halo-setup.sh` on `PATH`), the dashboard shows what that installer
  reports as applied, pending a reboot, or rejected. Without it the panel is
  simply absent.
- **Tray icon**: the ROG eye in `assets/rog.png`. Delete that file to get an
  icon that changes with the power profile and the AC/battery state instead.

## Terminal UI

`tui/` holds the same controls as a terminal app, written in Rust with
[ratatui](https://ratatui.rs): the eight power profiles, battery limit, keyboard
and lightbar colour, keyboard brightness and effect, fan curve, Auto Switch and
Auto Optimize, under a live status header.

```bash
cargo install --path tui     # installs the `armoury-crate` binary
armoury-crate
```

| Key | Action |
|---|---|
| `Tab` / `←` `→` | next / previous pane |
| `↑` `↓` | move within a pane |
| `Enter` | apply the highlighted entry |
| `o` | Auto Optimize |
| `a` | turn z13ctl's autoswitch on or off |
| `f` | type a fan curve (empty resets to the firmware's) |
| `r` | refresh, `q` quit |

It talks to `z13ctl` directly and needs neither Python nor a tray. It shares
the tray app's record of the chosen profile, so the two agree. Its Auto Switch
is z13ctl's own `autoswitch`, which keeps working after the terminal closes; the
tray app's Auto Switch is separate and only runs while the tray does.

## Install

Dependencies (Arch / CachyOS; other distributions carry the same packages under
their own names):

```bash
sudo pacman -S python-pyqt6 qt6-svg python-psutil
```

Then, from a checkout of this repository:

```bash
./install-tray.sh            # launcher entry + start at login
sudo ./install-policy.sh     # optional: let z13ctl run through sudo without a password
```

`install-tray.sh` points the launcher at the checkout, so keep the directory
where it is. The name shown in the tray and the launcher is read from
`APP_NAME` in `/etc/strix-halo/tray.conf` and defaults to "Armoury Crate".

## Use

- Left-click the tray icon for the dashboard, right-click for the quick menu.
- The dashboard closes when it loses focus.
- `SIGUSR1` makes the running app reload its configuration.
- `SIGUSR2` opens the dashboard, or closes it if it is open. That is how to put
  it on the laptop's Armoury Crate key (`XF86Launch1`):

  ```bash
  pkill -USR2 -f 'src/command_center\.py$'
  ```

  The `$` matters: without it the pattern also matches the shell that runs the
  command.

## Troubleshooting

- **No tray icon on GNOME**: install the "AppIndicator and KStatusNotifierItem
  Support" extension.
- **Changes do not apply**: check that the `z13ctl` user daemon is running
  (`systemctl --user status z13ctl.service`). If your account was only just
  added to the `users` group, log out and back in.

## Licence

MIT, see [LICENSE](LICENSE). The licence covers the code. The ROG logo in
`assets/rog.png` and the names "ROG" and "Armoury Crate" are trademarks of
ASUSTeK Computer Inc. and are not licensed by this repository.
