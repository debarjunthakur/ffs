# ffs

A fast, animated terminal, written in Rust.

Early version. Runs on Windows; Linux and macOS are untested.

## Build

```
cargo build --release
```

Windows needs the MSVC toolchain with the C++ Build Tools. Build from PowerShell, Git Bash has its own `link`.

## Use

| command | |
|---|---|
| `ffs` | open a window |
| `ffs <folder>` | open a window in that folder |
| `ffs quit` | close everything |
| `ffs settings` | list all settings |
| `ffs theme nord` | change a setting, open windows follow |
| `ffs theme` | show the choices |
| `ffs why-slow` | find slow lines in your shell profile |

| keys (Cmd instead of Ctrl+Shift on macOS) | |
|---|---|
| Ctrl+Shift+K | command palette |
| Ctrl+, | settings |
| Ctrl+Shift+T, Ctrl+Shift+N | new tab, new window |
| Ctrl+Tab, Ctrl+Shift+Tab | next tab, previous tab |
| Ctrl+Shift+W | close |
| Ctrl+Shift+D, Ctrl+Shift+J | split, other half |
| Ctrl+Shift+C, Ctrl+Shift+V | copy, paste |
| Ctrl+Plus, Ctrl+Minus, Ctrl+0 | text size |
| Shift+PageUp, Shift+PageDown | scroll |

Shift selects text in programs that use the mouse.

ffs stays in the background after the last window closes, so the next one opens at once.
`background = false` turns that off.

It also keeps one shell started for the next tab or window. `prewarm = false` turns that off.

### Command blocks

Every command shows its run time and exit code. Needs PowerShell, bash 4.4, zsh or fish, and works with oh-my-posh,
starship and the like.

| keys | |
|---|---|
| Ctrl+Shift+Up, Ctrl+Shift+Down | previous, next command |
| Ctrl+Shift+O | copy its output |
| Ctrl+Shift+E, or click the bar next to it | fold its output |
| Ctrl+Shift+R | type it again |

When ffs is in the background, it notifies you when a command that ran for 10 seconds ends, and when a program asks
for attention.

### Animations

Text is always on screen at once, effects only change how it is drawn. They work in every shell and in full-screen
programs like vim.

```toml
[animations]
enabled = true          # follows the system setting by default
speed = 1.0             # 0.25 to 4
typing = "glitch"       # blink, particles, blur, spring, tracking, none
backspace = "dissolve"  # blink, erase, particles, accelerate, blur, none
completion = "scramble" # typeout, particles, snap, blur, none
history = "wipe"        # blur, typeout, scramble, particles, none
submit = true           # fade the command on Enter
reveal = true           # fade in output
power = true            # sparks and cursor trail
```

### Wallpaper and opacity

```toml
opacity = 85            # 10 to 100
blur = true

[wallpaper]
image = "~/Pictures/hills.jpg"   # or "desktop" (Windows)
style = "image"                  # or "ascii", "ascii-theme"
transparency = 70
```

## Settings

Ctrl+, opens the panel. The same settings work from any shell: `ffs typing blur`, `ffs opacity 85`,
`ffs font "Fira Code" 14`, `ffs wallpaper desktop ascii 60`.

`ffs.toml` is in `%APPDATA%\ffs` on Windows, `~/.config/ffs` on Linux and `~/Library/Application Support/ffs` on macOS.
Changes apply when you save it. The defaults:

```toml
theme = "ffs"
scrollback = 10000
padding = 24
background = true
prewarm = true
notifications = true
shell_integration = true

[font]
family = ""             # any installed monospace font
size = 13
line_height = 1.7

[keys]
new-tab = "Ctrl+Alt+T"

[shell]                 # default: PowerShell, or your login shell
program = "C:/Program Files/Git/bin/bash.exe"
args = ["-l", "-i"]
```

## Development

`FFS_TRACE=1` prints timings, `FFS_INSTANCE=name` runs a second ffs next to yours, `FFS_CONFIG=path` uses another
settings file.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). Themes come from [aniterm](https://github.com/debarjunthakur/aniterm) and belong to their
authors. Font licenses are in `assets/fonts`. `vendor/wgpu-hal` is wgpu-hal (MIT or Apache-2.0) with one line changed.
