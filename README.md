# NetEase-MusicBox (Rust)

高品质网易云音乐命令行与终端客户端的 Rust 重写版本，基于多 Crate Cargo Workspace 构建，提供**交互式终端界面（TUI）**、**面向脚本与 AI Agent 的命令行接口（CLI）**以及**常驻后台播放守护进程（`musicboxd`）**。

本项目完整对齐原 Python 版 [NetEase-MusicBox](https://github.com/darknessomi/musicbox)（`v0.5.3`）的配置文件、Cookie、数据存储、CLI 协议与退出码规范，老用户可直接平滑切换而无需重新扫码或重配。

---

## 核心特性

- **单一静态二进制，开箱即用**：内置纯 Rust 音频解码栈（`rodio` + `symphonia`），无需安装 `mpg123` / `mpv` 即可播放 MP3 与无损 FLAC / Hi-Res（最高 192kHz/24bit），并原生支持毫秒级 `seek` 与进度条控制。
- **双模音频后端**：支持 `native`（默认，内置解码）、`mpv`（JSON IPC，实时读取采样率与位深）、`mpg123`（轻量兼容模式）自由切换；外部后端不可用时自动优雅回退至原生解码。
- **异步非阻塞 TUI**：基于 `ratatui` + `crossterm` 重构，网络请求与歌词拉取全在后台异步执行，支持 CJK 宽字符跑马灯、双语滚动歌词、Vim 数字前缀快捷键、列表内即时模糊搜索（`nucleo-matcher`）与终端扫码登录。
- **AI Agent 友好 CLI**：全部命令支持 `--json` 结构化信封输出、`--quiet` 管道输出、`--dry-run` 预演及标准化退出码，与现有 `skills/musicbox/SKILL.md` 无缝兼容。
- **原生代理支持**：内置 `reqwest`（`rustls-tls` + `socks`），直接支持 HTTP / HTTPS / SOCKS5 环境变量代理。

---

## 安装与编译

### 环境要求

- **Rust 工具链**：Rust `1.85+`（Edition 2024）
- **可选系统依赖**（仅当显式将 `player_backend` 设为 `mpv` 或 `mpg123` 时需要）：
  - macOS: `brew install mpv mpg123`
  - Ubuntu / Debian: `sudo apt-get install mpv mpg123`

### 安装与编译

**从 crates.io 安装（推荐）：**

```bash
cargo install netease-musicbox
```

安装后生成的命令名为 `musicbox`（位于 `~/.cargo/bin/musicbox`）。

**从源码编译或本地开发：**

```bash
cd /Users/ohmycloud/opt/rust/rust-ui/musicbox

# 方式一：安装为全局命令 `musicbox`（写入 ~/.cargo/bin/musicbox）
cargo install --path crates/musicbox-cli

# 方式二：本地构建 Release 二进制（产物位于 target/release/musicbox）
cargo build --release

# 方式三：开发期直接运行
cargo run --release
```

---

## 交互式终端界面（TUI）使用说明

无参数运行即可进入交互式 TUI：

```bash
musicbox
```

> **注意**：TUI 与后台守护进程（`musicboxd`）通过 `flock` 文件锁保持互斥。如果后台守护进程正在运行，请先执行 `musicbox daemon stop` 再进入 TUI，或直接通过下方 CLI 命令控制播放。

### 主菜单频道

进入后支持以下 12 个主频道：
1. **排行榜**（飙升榜、新歌榜、热歌榜等全站榜单）
2. **艺术家**（热门歌手 → 热门歌曲 / 全部专辑）
3. **新碟上架**
4. **精选歌单**（全站置顶 / 按语种、风格、场景、情感、主题分类精选）
5. **我的歌单**（需登录）
6. **我的云盘**（需登录）
7. **主播电台**
8. **每日推荐歌曲**（需登录）
9. **每日推荐歌单**（需登录）
10. **私人 FM**（需登录，支持垃圾桶与自动续拉）
11. **搜索**（精选歌单、歌曲、艺术家、专辑、主播电台）
12. **帮助**（快捷键速查）

### 扫码登录

访问需要登录的频道时，终端会自动弹出半高字符块二维码弹窗（建议终端高度 ≥ 25 行并使用等宽字体）：

1. 打开网易云音乐手机 App 扫描二维码并在手机上确认。
2. 界面每 2 秒自动轮询登录状态（等待扫码 → 待确认 → 登录成功）。
3. 期间可按 `Enter` 刷新过期二维码，或按 `q` / `Esc` 取消。
4. 登录凭证自动持久化到 `cookie.txt`，账号信息写入 `database.json`。

### TUI 快捷键总览

支持 **Vim 数字前缀**（先按数字再按动作键，例如 `10j` 向下移动 10 行、`3]` 往后切 3 首歌、`15G` 跳到第 15 条）。

| 按键 | 功能 | 说明 |
| :--- | :--- | :--- |
| `j` / `↓` | Down | 下移（支持 `<num>j`） |
| `k` / `↑` | Up | 上移（支持 `<num>k`） |
| `h` / `←` / `Esc` | Back | 返回上一级页面 |
| `l` / `→` / `Enter` | Forward | 进入下一级（歌曲条目上按 `l`/`Enter` 查看歌曲评论） |
| `u` / `PgUp` | Prev Page | 上一页 |
| `d` / `PgDn` | Next Page | 下一页 |
| `g` | Top | 跳至列表首项 |
| `G` | Bottom / Goto | 跳至列表尾项；`<num>G` 或 `<num>Enter` 跳至第 `num` 项 |
| `f` | Fuzzy Search | 当前列表内即时模糊搜索 |
| `Space` | Play / Pause | 播放选中歌曲，或暂停/恢复当前播放 |
| `[` / `]` | Prev / Next Song | 上一曲 / 下一曲（支持 `<num>[` / `<num>]`） |
| `=` / `+` / `-` | Volume +/- | 音量每次增减 5% |
| `P` (`Shift+p`) | Play Mode | 循环切换 5 种播放模式（顺序 / 顺序循环 / 单曲循环 / 随机 / 随机循环） |
| `?` | Shuffle | 随机打乱并播放当前列表（手气不错） |
| `m` | Menu | 一键返回主菜单 |
| `p` | Playing List | 查看并定位到当前/历史播放列表 |
| `i` | Music Info | 在底栏显示当前播放歌曲的完整信息与音质 |
| `A` (`Shift+a`) | Enter Album | 直接进入选中或当前播放歌曲所属专辑 |
| `a` / `z` | DJ Add / List | 将选中歌曲加入临时打碟列表 / 打开打碟列表 |
| `s` / `c` | Star / Collection | 加入本地永久收藏 / 打开本地收藏列表 |
| `r` | Remove | 在本地收藏或打碟列表中删除当前条目 |
| `J` / `K` | Move Down / Up | 在本地收藏或打碟列表中调整条目顺序 |
| `C` (`Shift+c`) | Cache | 手动缓存选中/当前歌曲到本地缓存目录 |
| `,` | Like | 红心喜爱当前歌曲（需登录） |
| `.` / `/` | FM Trash / Next | 私人 FM 移入垃圾桶 / 加载下一组 FM |
| `t` | Countdown | 弹出输入框设置定时退出（分钟） |
| `y` | Help | 打开快捷键帮助页 |
| `q` / `Ctrl+c` | Quit | 停止播放并退出 |
| `w` | Quit & Clear | 登出账号、清除 Cookie 并退出 |

---

## CLI 与 AI Agent 使用指南

### 全局选项

所有子命令均支持以下全局参数（可放在子命令前或后）：

| 参数 | 说明 |
| :--- | :--- |
| `--json` | 机器可读 JSON 模式：成功输出 `{"ok":true,"data":...}` 至 `stdout`；失败输出 `{"ok":false,"error":{"type","message","hint"}}` 至 `stderr` |
| `-q` / `--quiet` | 静默管道模式，仅打印核心值（如歌曲 ID、播放 URL、`unikey`、`running`/`stopped`） |
| `--dry-run` | 仅打印即将发送给守护进程的 JSON-RPC 载荷，不执行实际操作 |
| `--no-daemon-autostart` | 禁止控制类命令自动拉起后台守护进程（未运行时直接返回退出码 `4`） |

### 1. 无状态数据查询（无需启动 Daemon）

```bash
# 搜索：--type 支持 song | artist | album | playlist | dj
musicbox search 周杰伦 --type song --limit 10 --json
musicbox search 邓丽君 --type artist --json
musicbox search 叶惠美 --type album --json
musicbox search 华语经典 --type playlist --json

# 查询歌曲详情与直链（支持指定音质）
musicbox song info 33894312 --json
musicbox song url 33894312 --quality lossless --quiet

# 查看歌手热门歌曲、专辑曲目、歌单与榜单
musicbox artist 6452 --limit 10 --json
musicbox album 32311 --json
musicbox playlist show 3778678 --json
musicbox toplist --json                 # 列出所有榜单及索引
musicbox toplist --index 0 --json       # 查看第 0 号榜单歌曲

# 查看评论、红心、每日推荐与私人 FM（后三项需登录）
musicbox comments 33894312 --limit 20 --json
musicbox like 33894312 --json
musicbox recommend songs --limit 20 --json
musicbox recommend playlists --json
musicbox fm --json
```

### 2. 登录认证（终端直接扫码 & AI Agent 两轮 Split-Flow）

**人类终端使用（直接渲染多行二维码，不加 `--json`）：**

```bash
# 推荐：交互式扫码登录（直接打印二维码并自动轮询直到手机确认）
musicbox auth login

# 或分步模式（不加 --json，正常换行展示二维码并附带 --check 命令）
musicbox auth login --no-wait
musicbox auth login --check <unikey>
```

**AI Agent / 脚本模式（`--json`）：**

> 注意：`--json` 输出的是严格单行 JSON，字符串字段 `data.qr_ascii` 中的换行符会按 JSON 规范转义为 `\n`，**不可直接在终端肉眼扫描原始 JSON 输出**；需由调用方解析 JSON 后按多行打印（例如 `musicbox auth login --no-wait --json | jq -r .data.qr_ascii`）。

```bash
# 查看当前登录态
musicbox auth status --json

# 第一轮：获取 unikey 与 qr_ascii（非阻塞）
musicbox auth login --no-wait --json

# 第二轮：用户使用网易云音乐 App 扫码确认后，检查结果并持久化 Cookie
musicbox auth login --check <unikey> --json

# 登出（高风险操作，必须显式传 --yes，否则返回退出码 10）
musicbox auth logout --yes --json
```

### 3. 播放控制与队列管理（经 `musicboxd` 守护进程）

控制类命令默认会自动拉起后台守护进程：

```bash
# 播放单曲 / 歌单 / 歌手热门 / 整张专辑 / 多首指定歌曲 / 队列索引 / 恢复当前队列
musicbox play --id 33894312 --json
musicbox play --playlist 3778678 --json
musicbox play --artist 6452 --limit 20 --json
musicbox play --album 32311 --json
musicbox play --songs 33894312 28258988 --json
musicbox play --index 2 --json
musicbox play --json

# 播放状态控制
musicbox pause --json
musicbox resume --json
musicbox toggle --json
musicbox stop --json
musicbox next 2 --json                  # 向后切 2 首（默认 1）
musicbox prev --json                    # 上一曲

# 音量与进度控制（支持绝对值与 +/- 相对值）
musicbox volume 60 --json
musicbox volume +10 --json
musicbox volume -10 --json
musicbox seek 90 --json                 # 跳至 01:30
musicbox seek +15 --json                # 快进 15 秒
musicbox seek -15 --json                # 快退 15 秒

# 播放模式：ordered | ordered-loop | single-loop | random | random-loop
musicbox mode ordered-loop --json

# 查询实时播放状态与当前歌词
musicbox status --json
musicbox lyrics --current --json

# 队列管理
musicbox queue list --json
musicbox queue add 33894312 28258988 --json
musicbox queue play 0 --json
musicbox queue clear --yes --json       # 需 --yes 确认
```

`musicbox status --json` 示例输出：

```json
{
  "ok": true,
  "data": {
    "state": "playing",
    "song": {
      "id": 33894312,
      "name": "晴天",
      "artist": "周杰伦",
      "album": "叶惠美",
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

### 4. 批量下载歌曲

```bash
musicbox download --playlist 3778678 --path ./music --json
musicbox download --artist 6452 --limit 20 --path ./music --json
musicbox download --album 32311 --path ./music --json
musicbox download --songs 33894312 28258988 --path ./music --json
```

下载文件按 `<歌手>-<歌名>.mp3` 或 `.flac` 自动命名并过滤非法路径字符。

### 5. 守护进程与配置管理

```bash
musicbox daemon start --json
musicbox daemon status --json
musicbox daemon restart --json
musicbox daemon stop --json

musicbox config list --json
musicbox config get music_quality --json
```

### 6. CLI 退出码规范

| 退出码 | 含义 | 典型场景与处理建议 |
| :--- | :--- | :--- |
| `0` | 成功 | 正常完成 |
| `1` | 通用/API 失败 | 网络异常、歌曲不存在或下载全失败，查看 `error.message` |
| `2` | 参数错误 | 非法子命令、越界索引、不支持的音质（如 `vivid`） |
| `3` | 未登录 | 调用需登录接口时未检测到有效会话，需执行 `auth login` |
| `4` | 守护进程未运行或锁冲突 | 使用了 `--no-daemon-autostart` 且 daemon 未跑，或 TUI 与 daemon 互斥冲突 |
| `5` | 后端不支持该操作 | 在 `mpg123` 后端下调用 `seek`，建议改为 `native` 或 `mpv` |
| `10` | 高风险写操作需确认 | `queue clear` 或 `auth logout` 未携带 `--yes` |

---

## 配置与数据目录

遵循 XDG 目录规范，未设置相应环境变量时默认统一落在 `~/.netease-musicbox/`，与 Python 原版 100% 互通：

| 用途 | 设置了 XDG 环境变量 | 默认路径 |
| :--- | :--- | :--- |
| 配置文件 | `$XDG_CONFIG_HOME/netease-musicbox/config.json` | `~/.netease-musicbox/config.json` |
| 账号 Cookie | `$XDG_DATA_HOME/netease-musicbox/cookie.txt` | `~/.netease-musicbox/cookie.txt` |
| 本地数据库与队列 | `$XDG_DATA_HOME/netease-musicbox/database.json` | `~/.netease-musicbox/database.json` |
| 运行日志 | `$XDG_DATA_HOME/netease-musicbox/musicbox.log` | `~/.netease-musicbox/musicbox.log` |
| 本地歌曲缓存 | `$XDG_CACHE_HOME/netease-musicbox/cached/` | `~/.netease-musicbox/cached/` |
| 守护进程 Socket / 锁 | `$XDG_RUNTIME_DIR/netease-musicbox/musicboxd-<uid>.{sock,lock}` | `/tmp/netease-musicbox/musicboxd-<uid>.{sock,lock}` |

### 常用 `config.json` 配置项

配置文件沿用 `{ "value": ..., "default": ..., "describe": ... }` 格式，修改 `value` 字段即可生效：

- **`player_backend`**：播放后端选择
  - `"native"`（默认）：纯 Rust 内置解码（支持 MP3 / FLAC / Hi-Res 与原生 `seek`，零外部依赖）
  - `"mpv"`：全程调用外部 `mpv`（通过 Unix Socket JSON IPC 控制）
  - `"mpg123"`：MP3 用 `mpg123`，无损 FLAC 自动切至 `mpv`
- **`music_quality`**：音质偏好（填数字或等级名）
  - `"jymaster"`：超清母带（192kHz / 24bit FLAC）
  - `4` / `"hires"`：高清臻音（96kHz / 24bit FLAC）
  - `3` / `"lossless"`：无损音质（最高 48kHz / 16bit FLAC）
  - `0` / `"exhigh"`：极高（320kbps MP3，默认）
  - `1` / `"higher"`：较高（192kbps MP3）
  - `2` / `"standard"`：标准（128kbps MP3）
- **`cache`**：设为 `true` 时播放过程中自动缓存音频到本地 `cached/` 目录。
- **`notifier`**：设为 `true` 开启切歌与异常系统桌面通知。
- **`translation`**：设为 `true` 在 TUI 中同步显示外语歌词中文翻译（`译文 || 原文`）。
- **`curses_transparency`**：设为 `true` 使 TUI 背景透明以继承终端配色。
- **`mouse_movement`**：设为 `true` 开启鼠标/触控板滚轮上下滚动列表。
- **`keymap` / `colors`**：支持自定义全部按键绑定与 xterm-256color 主题色对。

### 代理设置（非中国大陆地区）

网易云音乐接口限中国大陆 IP 访问。Rust 版内置 `reqwest` 代理支持，可直接通过环境变量配置 HTTP 或 SOCKS5 代理（无需额外工具转换）：

```bash
export HTTP_PROXY="http://127.0.0.1:7890"
export HTTPS_PROXY="http://127.0.0.1:7890"
# 或直接使用 SOCKS5 代理
export ALL_PROXY="socks5h://127.0.0.1:1080"
```

---

## 排错与开发

### 日志与调试

```bash
# 查看运行日志
tail -f ~/.netease-musicbox/musicbox.log
# 若设置了 XDG_DATA_HOME：
tail -f "$XDG_DATA_HOME/netease-musicbox/musicbox.log"

# 开启更详细的调试日志
RUST_LOG=debug musicbox status --json
```

### 常见问题

- **播放中途提前停止并提示“试听或链接中断”**：VIP 曲目在未登录或无会员权限时，网易云仅返回 30–60 秒试听片段；客户端会识别试听截断并停止播放，避免无声跳过整首歌。
- **使用 `mpv` / `mpg123` 后端报错**：确认本机已安装对应可执行文件，或将 `config.json` 中 `player_backend` 设为 `"native"` 使用内置纯 Rust 解码器。
- **二维码扫不出来**：增大终端窗口（建议 ≥ 25 行）并确认终端使用等宽字体，必须使用**网易云音乐手机 App** 扫描。

### Workspace 结构与测试命令

```text
musicbox/
├── Cargo.toml                  # Workspace 根配置
└── crates/
    ├── musicbox-core/          # 协议加解密、网易云 API、Cookie/缓存、配置、存储、歌词、模糊搜索、二维码
    ├── musicbox-player/        # 播放引擎、native/mpv/mpg123 三后端、下载器、桌面通知
    ├── musicbox-daemon/        # Unix Domain Socket JSON-RPC 服务端/客户端、flock 互斥锁
    ├── musicbox-tui/           # Ratatui + Crossterm 异步交互终端界面
    └── musicbox-cli/           # Clap 命令行入口与统一二进制 (musicbox)
```

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## License

MIT
