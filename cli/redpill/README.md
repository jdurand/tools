# redpill

Matrix-style terminal screensaver and display-off keep-awake CLI written in Rust. Replaces the `matrix-nap` and `powernap` bash scripts with a single standalone binary (no `cmatrix`, `cc`/`gcc`, or `LD_PRELOAD`/`DYLD_INSERT_LIBRARIES` shims required).

## Install

Pre-built release from GitHub (macOS arm64/x86_64, Linux x86_64/arm64 glibc):

```sh
curl -fsSL https://raw.githubusercontent.com/jdurand/tools/main/cli/redpill/install-release.sh | sh
```

`PREFIX` overrides `~/.local/bin`. Installs `redpill` plus `matrix-nap` and `powernap` compatibility symlinks.

Build from this checkout:

```sh
cd cli/redpill
make install
```

Upgrade later:

```sh
redpill update --check
redpill update
```

Set `REDPILL_NO_UPDATE_CHECK=1` to hide the quiet exit notice when an update is cached.

## Usage

```sh
redpill                        # Themed Japanese katakana Matrix rain until keypress
redpill 15m --color green      # Green matrix for 15 minutes
redpill --rainbow --lock       # Rainbow matrix; lock screen on focus loss or exit
redpill 1h --ascii             # Classic ASCII matrix for 1 hour
redpill --font-size -4         # Temporarily shrink terminal font size, restore on exit
redpill --no-screensaver       # Interactive mode (q/Esc/Ctrl+C exits; 0-9 speed, a async, f fade, d depth, w dense, k shimmer, b/B/n bold, r rainbow, p pause)
redpill -k -M "Wake up, Neo"   # Intense glyph mutation with a centered message overlay
redpill --static               # Stationary trails (disable default subtle shimmer)
redpill --sync                 # Uniform column speed (disable default async scroll; or --no-fractional)
redpill --no-fade --no-depth   # Flat classic brightness (also: --no-flash, --spaced, --ansi)
redpill brew install xyz -y    # Stay awake while running a task (interactive prompts & Ctrl+C pass through)
redpill -d -- cargo test       # Keep both system and display awake while running a command
redpill --lock brew upgrade    # Stay awake during command, then lock screen when it finishes
redpill --blank 30m            # Turn off displays while keeping the system awake (same as `powernap 30m`)
redpill powernap               # Turn off displays until wake or Ctrl+C
redpill doctor                 # Check OS, terminal, lock, font, and self-update compatibility
redpill doctor --json          # Machine-readable compatibility report
```

### Compatibility aliases

- `matrix-nap ...`: runs Matrix rain mode with flag compatibility (`-C`, `-r`, `-b`, `-B`, `-n`, `-c`, `-u`, `-m`, `-o`, `-s`, `--color`, `--rainbow`, `--font-size`, `--ascii`, `--no-jp`, `--sync`, `--lock`).
- `powernap [<duration>]`: runs display-off stay-awake mode (`redpill --blank`).

### Theme integration

Reads `$HOME/.dotfiles/themes/current/redpill`, falling back to `$HOME/.dotfiles/themes/current/matrix-nap`, then `cyan`.

### Sleep inhibition

- **macOS**: `caffeinate -dimsu` (Matrix mode) or `caffeinate -is` + `pmset displaysleepnow` + native CoreGraphics `CGDisplayIsAsleep` (powernap mode).
- **Linux**: `/usr/bin/systemd-inhibit`, `omarchy-toggle-idle`, Hyprland `+noidle` window tag, and Omarchy/Hyprland DPMS controls.

## Development

```sh
make        # release build -> bin/redpill (+ matrix-nap, powernap links)
make test   # cargo test
make check  # rustfmt --check + clippy (redpill and lib/update)
```

## Inspiration

The Matrix digital rain screensaver aesthetic and CLI ergonomics are inspired by [cmatrix](https://github.com/abishekvashok/cmatrix).
