# NetEase-MusicBox (Rust)

A fast, high-quality command-line and terminal client for NetEase Cloud Music rewritten in Rust. Built as a modular multi-crate Cargo Workspace, it provides an **interactive Terminal UI (TUI)**, a **script & AI-agent-friendly CLI**, and a **resident playback daemon (`musicboxd`)**.

This project maintains full compatibility with the original Python [NetEase-MusicBox](https://github.com/darknessomi/musicbox) (`v0.5.3`) — including configuration files, Netscape cookies, local database, CLI commands, JSON envelopes, and exit codes — so existing users can switch seamlessly without re-logging in or reconfiguring.

---

## Screenshots

### Now Playing & Aligned Track List

![Now Playing TUI](https://raw.githubusercontent.com/ohmycloud/musicbox/main/assets/tui-playing.png)

### Main Menu (Minimalist Idle View)

![Main Menu TUI](https://raw.githubusercontent.com/ohmycloud/musicbox/main/assets/tui-main.png)

### Featured Playlists & Fuzzy Search

![Playlists and Fuzzy Search TUI](https://raw.githubusercontent.com/ohmycloud/musicbox/main/assets/tui-playlists.png)

---

## Features

- **Single Static Binary, Zero Runtime Dependencies**: Built-in pure-Rust audio decoding (`rodio` + `symphonia`) plays MP3 and lossless FLAC / Hi-Res (up to 192kHz/24bit) out of the box without needing `mpg123` or `mpv`, with native `seek` and volume control.
- **Multi-Backend Audio Engine**: Switch freely between `native` (default built-in decoder), `mpv` (Unix socket JSON IPC with live sample-rate/bit-depth reporting), and `mpg123` (lightweight legacy backend), with automatic graceful fallback to `native`.
- **Async Non-Blocking TUI**: Powered by `ratatui` + `crossterm` with a clean borderless layout, aligned 3-column song tables (`Title` / `Artist` / `Album`), smooth progress bar, CJK-aware marquee scrolling, alternating dual-line bilingual lyrics, Vim numeric-prefix shortcuts, in-place fuzzy search (`nucleo-matcher`), and terminal QR code login.
- **AI-Agent-Friendly CLI**: Every command supports `--json` structured output envelopes, `--quiet` pipe output, `--dry-run` RPC previews, and deterministic exit codes (`0/1/2/3/4/5/10`).
- **Native Proxy Support**: Powered by `reqwest` (`rustls-tls` + `socks`), supporting HTTP, HTTPS, and SOCKS5 proxies directly via environment variables.

---

## Installation

### Prerequisites

- **Rust Toolchain**: Rust `1.85+` (Edition 2024)
- **Optional External Audio Backends** (only required if you explicitly set `player_backend` to `"mpv"` or `"mpg123"`):
  - macOS: `brew install mpv mpg123`
  - Ubuntu / Debian: `sudo apt-get install mpv mpg123`

### Install from crates.io (Recommended)

```bash
cargo install netease-musicbox
```

This installs the `musicbox` executable into `~/.cargo/bin/musicbox`.

### Build from Source

```bash
git clone https://github.com/ohmycloud/musicbox.git
cd musicbox

# Install globally as `musicbox`
cargo install --path crates/musicbox-cli

# Or build a release binary at target/release/musicbox
cargo build --release

# Or run directly during development
cargo run --release
```

---

## Interactive Terminal UI (TUI)

Run `musicbox` with no arguments to launch the interactive TUI:

```bash
musicbox
```

> **Note**: The TUI and the background daemon (`musicboxd`) are mutually exclusive via a `flock` instance lock. If the daemon is running, stop it first with `musicbox daemon stop` before launching the TUI, or control playback directly via the CLI commands below.

### Main Menu Channels

1. **Top Charts** (Rising, New Songs, Hot Songs, and all official NetEase charts)
2. **Artists** (Top artists → Hot tracks / Albums)
3. **New Albums**
4. **Featured Playlists** (Global top playlists & categorized discovery)
5. **My Playlists** *(login required)*
6. **My Cloud Drive** *(login required)*
7. **DJ Radio**
8. **Daily Recommended Songs** *(login required)*
9. **Daily Recommended Playlists** *(login required)*
10. **Personal FM** *(login required; supports trash & auto-refill)*
11. **Search** (Playlists, Songs, Artists, Albums, DJ Radios)
12. **Help** (Keyboard shortcut reference)

### QR Code Login

Accessing any login-protected channel automatically displays a half-block Unicode QR code in the terminal (a terminal height of at least 25 rows and a monospace font are recommended):

1. Scan the QR code using the **NetEase Cloud Music mobile app** and confirm on your phone.
2. The UI polls login status every 2 seconds (`Waiting for scan` → `Confirm on phone` → `Logged in`).
3. Press `Enter` to refresh an expired QR code, or `q` / `Esc` to cancel.
4. Session cookies are automatically persisted to `cookie.txt`, and user metadata is saved to `database.json`.

### TUI Keyboard Shortcuts

Vim-style numeric prefixes are supported (e.g. `10j` moves down 10 items, `3]` skips forward 3 tracks, `15G` jumps to index 15).

| Key | Action | Description |
| :--- | :--- | :--- |
| `j` / `↓` | Down | Move selection down (supports `<num>j`) |
| `k` / `↑` | Up | Move selection up (supports `<num>k`) |
| `h` / `←` / `Esc` | Back | Return to previous page |
| `l` / `→` / `Enter` | Forward | Open item (on a song, opens song comments) |
| `u` / `PgUp` | Prev Page | Previous page |
| `d` / `PgDn` | Next Page | Next page |
| `g` | Top | Jump to first item |
| `G` | Bottom / Goto | Jump to last item; `<num>G` or `<num>Enter` jumps to index `num` |
| `f` | Fuzzy Search | Instant in-place fuzzy filter on the current list |
| `Space` | Play / Pause | Play selected track, or toggle pause/resume |
| `[` / `]` | Prev / Next Song | Previous / next track (supports `<num>[` / `<num>]`) |
| `=` / `+` / `-` | Volume +/- | Adjust volume in 5% increments |
| `P` (`Shift+p`) | Play Mode | Cycle through 5 playback modes (`ordered`, `ordered-loop`, `single-loop`, `random`, `random-loop`) |
| `?` | Shuffle | Shuffle and play the current queue |
| `m` | Menu | Return to the main menu |
| `p` | Playing List | Jump to the active / history playback queue |
| `i` | Music Info | Show full track info and audio quality in the footer |
| `A` (`Shift+a`) | Enter Album | Open the album of the selected or currently playing song |
| `a` / `z` | DJ Add / List | Add selected song to temporary DJ list / open DJ list |
| `s` / `c` | Star / Collection | Save to local collection / open local collection |
| `r` | Remove | Remove selected item from local collection or DJ list |
| `J` / `K` | Move Down / Up | Reorder items in local collection or DJ list |
| `C` (`Shift+c`) | Cache | Cache selected or currently playing song to local disk |
| `,` | Like | Heart / favorite the current track *(login required)* |
| `.` / `/` | FM Trash / Next | Move Personal FM track to trash / fetch next FM batch |
| `t` | Countdown | Set a sleep timer in minutes |
| `y` | Help | Open shortcut help screen |
| `q` / `Ctrl+c` | Quit | Stop playback and exit |
| `w` | Quit & Clear | Log out, clear cookies, and exit |

---

## CLI & AI Agent Guide

### Global Flags

All subcommands accept the following global flags (either before or after the subcommand):

| Flag | Description |
| :--- | :--- |
| `--json` | Machine-readable JSON output: `{"ok":true,"data":...}` on `stdout`; `{"ok":false,"error":{"type","message","hint"}}` on `stderr` |
| `-q` / `--quiet` | Pipe-friendly output printing only the primary value (song ID, stream URL, `unikey`, `running`/`stopped`) |
| `--dry-run` | Print the JSON-RPC request that would be sent to the daemon without executing side effects |
| `--no-daemon-autostart` | Prevent control commands from auto-spawning `musicboxd` (exits with code `4` if not running) |

### 1. Stateless Data Queries (No Daemon Needed)

```bash
# Search: --type supports song | artist | album | playlist | dj
musicbox search "Jay Chou" --type song --limit 10 --json
musicbox search "Teresa Teng" --type artist --json
musicbox search "Yeh Hui-Mei" --type album --json
musicbox search "Mandopop" --type playlist --json

# Track metadata & playable URL (optional quality override)
musicbox song info 33894312 --json
musicbox song url 33894312 --quality lossless --quiet

# Artist top songs, album tracks, playlists, and charts
musicbox artist 6452 --limit 10 --json
musicbox album 32311 --json
musicbox playlist show 3778678 --json
musicbox toplist --json                 # List all charts and indices
musicbox toplist --index 0 --json       # Show tracks in chart #0

# Comments, like, daily recommendations, and Personal FM (last three require login)
musicbox comments 33894312 --limit 20 --json
musicbox like 33894312 --json
musicbox recommend songs --limit 20 --json
musicbox recommend playlists --json
musicbox fm --json
```

### 2. Authentication (Terminal Scan & AI Agent Split-Flow)

**Interactive terminal usage (renders multi-line QR directly; omit `--json`):**

```bash
# Recommended: interactive QR login (displays QR and polls until confirmed)
musicbox auth login

# Or two-step non-blocking mode (prints multi-line QR + copy-pasteable --check command)
musicbox auth login --no-wait
musicbox auth login --check <unikey>
```

**AI Agent / Script mode (`--json`):**

> Note: `--json` emits strict single-line JSON where newlines inside `data.qr_ascii` are JSON-escaped as `\n`. Do not scan raw JSON output directly; parse JSON first and render `data.qr_ascii` with real newlines (e.g. `musicbox auth login --no-wait --json | jq -r .data.qr_ascii`).

```bash
# Check login status
musicbox auth status --json

# Round 1: fetch unikey and qr_ascii (non-blocking)
musicbox auth login --no-wait --json

# Round 2: after user scans and confirms in the NetEase app
musicbox auth login --check <unikey> --json

# Logout (destructive action; requires --yes or exits with code 10)
musicbox auth logout --yes --json
```

### 3. Playback & Queue Control (via `musicboxd`)

Control commands automatically start the background daemon if it is not running:

```bash
# Play by song ID / playlist / artist / album / explicit song IDs / queue index / resume
musicbox play --id 33894312 --json
musicbox play --playlist 3778678 --json
musicbox play --artist 6452 --limit 20 --json
musicbox play --album 32311 --json
musicbox play --songs 33894312 28258988 --json
musicbox play --index 2 --json
musicbox play --json

# Transport controls
musicbox pause --json
musicbox resume --json
musicbox toggle --json
musicbox stop --json
musicbox next 2 --json                  # Skip forward 2 tracks (default 1)
musicbox prev --json                    # Previous track

# Volume and seek (absolute or +/- relative)
musicbox volume 60 --json
musicbox volume +10 --json
musicbox volume -10 --json
musicbox seek 90 --json                 # Seek to 01:30
musicbox seek +15 --json                # Seek forward 15s
musicbox seek -15 --json                # Seek backward 15s

# Playback mode: ordered | ordered-loop | single-loop | random | random-loop
musicbox mode ordered-loop --json

# Query live status and current track lyrics
musicbox status --json
musicbox lyrics --current --json

# Queue management
musicbox queue list --json
musicbox queue add 33894312 28258988 --json
musicbox queue play 0 --json
musicbox queue clear --yes --json       # Requires --yes confirmation
```

Example `musicbox status --json` output:

```json
{
  "ok": true,
  "data": {
    "state": "playing",
    "song": {
      "id": 33894312,
      "name": "Sunny Day",
      "artist": "Jay Chou",
      "album": "Yeh Hui-Mei",
      "duration": 269
    },
    "position": 42.6,
    "length": 269,
    "volume": 60,
    "mode": "ordered",
    "backend": "native",
    "queue_index": 0,
    "queue_size": 10
  }
}
```

### 4. Batch Downloads

```bash
musicbox download --playlist 3778678 --path ./music --json
musicbox download --artist 6452 --limit 20 --path ./music --json
musicbox download --album 32311 --path ./music --json
musicbox download --songs 33894312 28258988 --path ./music --json
```

Files are saved as `<artist>-<song>.mp3` or `.flac` with path-unsafe characters sanitized.

### 5. Daemon & Configuration Management

```bash
musicbox daemon start --json
musicbox daemon status --json
musicbox daemon restart --json
musicbox daemon stop --json

musicbox config list --json
musicbox config get music_quality --json
```

### 6. Exit Codes

| Code | Meaning | Typical Scenario |
| :--- | :--- | :--- |
| `0` | Success | Command completed normally |
| `1` | General / API error | Network error, missing track, or failed downloads (see `error.message`) |
| `2` | Invalid arguments | Invalid subcommand, out-of-range index, or unsupported quality (e.g. `vivid`) |
| `3` | Not logged in | Session missing or expired; run `auth login` |
| `4` | Daemon not running / lock conflict | `--no-daemon-autostart` set while daemon is stopped, or TUI/daemon lock conflict |
| `5` | Unsupported operation | Calling `seek` while using the `mpg123` backend (switch to `native` or `mpv`) |
| `10` | Confirmation required | High-risk command (`queue clear`, `auth logout`) invoked without `--yes` |

---

## Configuration & Data Directories

Follows XDG base directory conventions, falling back to `~/.netease-musicbox/` when XDG variables are unset (100% compatible with the Python version):

| Purpose | With XDG Env Vars Set | Default Path |
| :--- | :--- | :--- |
| Configuration | `$XDG_CONFIG_HOME/netease-musicbox/config.json` | `~/.netease-musicbox/config.json` |
| Account Cookies | `$XDG_DATA_HOME/netease-musicbox/cookie.txt` | `~/.netease-musicbox/cookie.txt` |
| Local DB & Queue | `$XDG_DATA_HOME/netease-musicbox/database.json` | `~/.netease-musicbox/database.json` |
| Runtime Logs | `$XDG_DATA_HOME/netease-musicbox/musicbox.log` | `~/.netease-musicbox/musicbox.log` |
| Cached Tracks | `$XDG_CACHE_HOME/netease-musicbox/cached/` | `~/.netease-musicbox/cached/` |
| Daemon Socket / Lock | `$XDG_RUNTIME_DIR/netease-musicbox/musicboxd-<uid>.{sock,lock}` | `/tmp/netease-musicbox/musicboxd-<uid>.{sock,lock}` |

### Key `config.json` Options

Each entry uses the `{ "value": ..., "default": ..., "describe": ... }` format — edit `"value"` to customize:

- **`player_backend`**: Audio playback backend
  - `"native"` *(default)*: Built-in pure-Rust decoder (`rodio` + `symphonia`), supports MP3 / FLAC / Hi-Res and native `seek` with zero external dependencies
  - `"mpv"`: External `mpv` controlled via Unix socket JSON IPC
  - `"mpg123"`: External `mpg123` for MP3; automatically switches to `mpv` for FLAC
- **`music_quality`**: Preferred audio quality (numeric ID or level name)
  - `"jymaster"`: Master (192kHz / 24bit FLAC)
  - `4` / `"hires"`: Hi-Res (96kHz / 24bit FLAC)
  - `3` / `"lossless"`: Lossless (up to 48kHz / 16bit FLAC)
  - `0` / `"exhigh"`: Very High (320kbps MP3, default)
  - `1` / `"higher"`: High (192kbps MP3)
  - `2` / `"standard"`: Standard (128kbps MP3)
- **`cache`**: Automatically cache streamed tracks to `cached/` when `true`.
- **`notifier`**: Send desktop notifications on track changes and playback notices when `true`.
- **`translation`**: Display bilingual lyrics (`translation || original`) in the TUI when `true`.
- **`mouse_movement`**: Enable mouse/trackpad scroll wheel navigation when `true`.
- **`left_margin_ratio` / `right_margin_ratio`**: Horizontal margin ratios for the TUI canvas (set `0` to disable margins).
- **`keymap`**: Customize all TUI key bindings.

### Proxy Configuration (Outside Mainland China)

NetEase Cloud Music APIs restrict access to Mainland China IPs. Because the Rust client uses `reqwest` with built-in HTTP and SOCKS5 support, you can configure proxies directly via environment variables:

```bash
export HTTP_PROXY="http://127.0.0.1:7890"
export HTTPS_PROXY="http://127.0.0.1:7890"
# Or use a SOCKS5 proxy directly
export ALL_PROXY="socks5h://127.0.0.1:1080"
```

---

## Troubleshooting & Development

### Logs & Debugging

```bash
# Tail runtime logs
tail -f ~/.netease-musicbox/musicbox.log
# Or when XDG_DATA_HOME is set:
tail -f "$XDG_DATA_HOME/netease-musicbox/musicbox.log"

# Enable verbose debug logging
RUST_LOG=debug musicbox status --json
```

### Common Issues

- **Copyright / VIP Preview Tracks**: For VIP-restricted songs when not logged into a VIP account, NetEase returns a 30–60s preview clip. Once the preview finishes, MusicBox displays a brief notice and automatically advances to the next track.
- **External `mpv` / `mpg123` Backend Unavailable**: Ensure the binary is on your `PATH`, or switch `player_backend` to `"native"` in `config.json` to use the built-in Rust decoder.
- **QR Code Hard to Scan**: Increase your terminal window height (≥ 25 rows), use a monospace font, and scan with the **NetEase Cloud Music mobile app**.

### Workspace Layout & Checks

```text
musicbox/
├── Cargo.toml                  # Workspace root manifest
└── crates/
    ├── musicbox-core/          # Crate: netease-musicbox-core (API, crypto, storage, lyrics, fuzzy search, QR)
    ├── musicbox-player/        # Crate: netease-musicbox-player (engine, native/mpv/mpg123 backends, downloader)
    ├── musicbox-daemon/        # Crate: netease-musicbox-daemon (Unix socket JSON-RPC server/client, flock)
    ├── musicbox-tui/           # Crate: netease-musicbox-tui (Ratatui + Crossterm interactive TUI)
    └── musicbox-cli/           # Crate: netease-musicbox (Clap CLI & `musicbox` binary entrypoint)
```

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## License

MIT
