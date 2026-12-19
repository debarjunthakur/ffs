> [!IMPORTANT]
> This project has moved. It is now maintained at **<https://github.com/Itshardtofindagoodname/ffs>**.

# ffs

A fast, animated terminal, written in Rust.

![Typing and running commands in ffs](website/demo.gif)

## Install

On Windows, run this in PowerShell. It downloads the latest installer, checks it and runs it. The same line updates ffs.

```powershell
irm https://raw.githubusercontent.com/debarjunthakur/ffs/main/install.ps1 | iex
```

For macOS get the `.dmg`, for Linux the `.deb`, `.AppImage` or `.tar.gz` from the
[latest release](https://github.com/debarjunthakur/ffs/releases/latest). The installer for Windows is there too.

The files are not signed yet. Windows shows "Windows protected your PC" for an installer you downloaded with a browser:
choose "More info", then "Run anyway". On macOS, allow ffs under System Settings, Privacy & Security.

Developed on Windows. On Linux and macOS only the automated tests have run so far.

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
| `ffs show <file or address>` | look at it next to the shell, `--tab` for a tab, `--close` |
| `ffs agents on` | tell AI agents about that |
| `ffs default-terminal on` | open programs and scripts in ffs (Windows 11) |
| `ffs why-slow` | find slow lines in your shell profile |
| `ffs add <url or zip>` | install a pack |
| `ffs packs`, `ffs remove <pack>` | list and remove packs |

| keys (Cmd instead of Ctrl+Shift on macOS) | |
|---|---|
| Ctrl+Shift+K | command palette |
| Ctrl+, | settings |
| Ctrl+Space | suggest commands and files |
| Ctrl+Shift+M | start or stop recording |
| Ctrl+Shift+T, Ctrl+Shift+N | new tab, new window |
| Ctrl+Tab, Ctrl+Shift+Tab | next tab, previous tab |
| Ctrl+Shift+W | close |
| Ctrl+Shift+F | search the output |
| Ctrl+Shift+L | list the links and files on the screen |
| Ctrl+Shift+P | move the preview to a tab, or back |
| Ctrl+Shift+D, Ctrl+Shift+S | split to the right, down |
| Ctrl+Shift+J, Ctrl+Shift+Z | next pane, show only this pane |
| Ctrl+Shift+C, Ctrl+Shift+V | copy, paste |
| Ctrl+Plus, Ctrl+Minus, Ctrl+0 | text size |
| Shift+PageUp, Shift+PageDown | scroll |

Shift selects text in programs that use the mouse.

ffs stays in the background after the last window closes, so the next one opens at once.
`background = false` turns that off.

It also keeps one shell started for the next tab or window. `prewarm = false` turns that off.

### Links and previews

Ctrl+click (Cmd+click on macOS) a web address or a file name in the output, and it opens next to the shell. Names like
`src/app.rs:120` go to that line. Ctrl+Shift+click opens it outside of ffs: in the browser, or the program for that kind
of document.

| what | how |
|---|---|
| Markdown, text, source code, folders | in the colors and font of the terminal, with working links |
| PNG, JPEG, GIF, WebP, BMP, ICO | Ctrl+wheel zooms |
| PDF, HTML, SVG, audio, video, web pages | in a web view, on Windows and macOS. Linux opens them in your own programs |

A preview follows changes of its file. Drag the line next to it to change its width. Its buttons go back, reload, open
the page outside, move it to a tab of its own and close it. Pages cannot use the camera, the microphone or your
location, cannot download files and cannot start programs. Pictures from the web are not loaded in Markdown files.

`ffs show notes.md` and `ffs show http://localhost:3000` do the same from any shell or script.

### AI agents

`ffs agents on` adds ffs to Claude Code, Codex and Gemini CLI. From their next start they know that this terminal can
show files and web pages, so "open the report" opens it right next to the conversation. `ffs agents off` takes it back.

For any other agent, add the MCP server `ffs mcp`, or write into its instructions: *Run `ffs show <file or address>` to
show the user a document, a picture or a web page.*

### Search

Ctrl+Shift+F searches everything that can be scrolled back to. Enter goes to older matches, Shift+Enter to newer ones.

| keys | |
|---|---|
| Alt+C | match upper and lower case |
| Alt+R | regular expression |
| Ctrl+Enter | copy every line with a match |

### Panes

Split as often as you like, and drag the lines between the panes to resize them. Ctrl+Shift+Z shows only the pane in use
and brings the others back.

### Default terminal

On Windows 11, `ffs default-terminal on` opens console programs and scripts in ffs, for example a `.bat` file you
double-click. It uses the console host of Windows Terminal, which has to stay installed. The settings of Windows do not
list ffs, and changing the terminal there turns it off again, as does `ffs default-terminal off`.

The installer also adds "Open in ffs" to the menu of folders. On Windows 11 it is under "Show more options".

### Layout

The shell, folder and branch are at the top, commands and their output in the middle, and you type in the box at the
bottom. Full-screen programs like vim get the whole pane. This layout hides your shell's
own prompt, oh-my-posh and the like too. `ffs input inline` brings it back, and you type after it as usual. Shells that
are not listed below always work that way.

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

### Suggestions

ffs completes commands you ran before in grey; Right or End accepts. It stays out of the way when the shell does this
itself. Ctrl+Space opens a list of commands and files.

Commands are kept in `history.txt` in the data folder. Those that start with a space or contain words like `password` or
`token` are not. bash hides the leading space from ffs.

### Recording

ffs records itself, no screen recorder needed. Every frame comes straight from the GPU with all effects, and other
windows, notifications and the desktop are never in the picture.

1. Give the window the size the video should have. A recording ends when the size changes.
2. Press Ctrl+Shift+M, or choose "Start or stop recording" in the command palette. A red sign at the bottom shows the
   time. It is not part of the recording.
3. Press Ctrl+Shift+M again. ffs shows where the file is: `ffs-1.gif`, `ffs-2.gif` and so on in your videos folder.

| | |
|---|---|
| `ffs recording mp4` | record MP4, smaller and with all colors. Needs [ffmpeg](https://ffmpeg.org/download.html) on the PATH |
| `ffs recording gif` | back to GIF, which needs nothing |
| `folder = "~/clips"` under `[recording]` in `ffs.toml` | save somewhere else |
| `record = "F9"` under `[keys]` in `ffs.toml` | another shortcut |

For a good recording, use larger text (`ffs size 18`) and a window of about 1000 by 600 pixels. See-through windows are
solid while they are recorded.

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

## Packs

A pack is a zip with themes and effects. Install it with `ffs add` or drop it on the settings panel.

```
pack.toml            name = "ember"; optional: about, author
themes/ember.toml    bg, fg, dim, selection, accent = "#1a1210"; ansi = eight colors, black to white
effects/burn.wgsl    used with `ffs typing burn`
```

An effect is one WGSL function, without loops or bindings:

```wgsl
fn effect(l: Letter) -> vec4<f32> {
    let wobble = sin(l.at.y * 12.0 + l.seed * 6.0) * 0.3 * (1.0 - l.progress);
    return vec4<f32>(l.color, glyph(l, l.at + vec2<f32>(wobble, 0.0)) * l.progress);
}
```

| | |
|---|---|
| `l.at` | pixel position, 0 to 1 inside the glyph |
| `l.size` | glyph size in pixels |
| `l.progress` | 0 gone, 1 settled |
| `l.seed` | random per letter |
| `glyph(l, p)` | coverage of the glyph at `p` |
| `noise(p)` | random, 0 to 1 |

## Settings

Ctrl+, opens the panel. The same settings work from any shell: `ffs typing blur`, `ffs opacity 85`,
`ffs font "Fira Code" 14`, `ffs wallpaper desktop ascii 60`.

`ffs.toml` is in `%APPDATA%\ffs` on Windows, `~/.config/ffs` on Linux and `~/Library/Application Support/ffs` on macOS.
Changes apply when you save it. The defaults:

```toml
theme = "ffs"            # or "ffs-light" and 50 more
input = "bottom"         # or "inline"
scrollback = 10000
padding = 24
background = true
prewarm = true
notifications = true
shell_integration = true
suggestions = "ghost"   # keycap, off

[font]
family = ""             # any installed monospace font
size = 13
line_height = 1.7

[recording]
format = "gif"          # mp4
folder = ""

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
