use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "musicbox",
    version,
    about = "NetEase-MusicBox — 网易云音乐命令行与终端客户端 (Rust)",
    long_about = "musicbox — NetEase MusicBox CLI & TUI.\n\n无参数运行启动交互式终端界面；传入子命令进入无状态查询或守护进程播放控制模式。"
)]
pub struct Cli {
    /// 以 JSON 信封输出（stdout `{ok, data}` / stderr `{ok: false, error}`）
    #[arg(long, global = true)]
    pub json: bool,

    /// 静默管道模式，仅输出关键值
    #[arg(long, short = 'q', global = true)]
    pub quiet: bool,

    /// 预演模式：仅输出将发送的 RPC，不产生副作用
    #[arg(long, global = true)]
    pub dry_run: bool,

    /// 禁用自动拉起后台守护进程（未运行时直接返回退出码 4）
    #[arg(long, global = true)]
    pub no_daemon_autostart: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SearchTypeArg {
    Song,
    Artist,
    Album,
    Playlist,
    Dj,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum RecommendTarget {
    Songs,
    Playlists,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum PlayModeArg {
    Ordered,
    #[value(name = "ordered-loop")]
    OrderedLoop,
    #[value(name = "single-loop")]
    SingleLoop,
    Random,
    #[value(name = "random-loop")]
    RandomLoop,
}

impl PlayModeArg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ordered => "ordered",
            Self::OrderedLoop => "ordered-loop",
            Self::SingleLoop => "single-loop",
            Self::Random => "random",
            Self::RandomLoop => "random-loop",
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum DaemonAction {
    Start,
    Stop,
    Status,
    Restart,
    /// Internal foreground daemon server entrypoint used by `spawn_daemon`.
    #[value(name = "__serve", hide = true)]
    Serve,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// 搜索歌曲、歌手、专辑、歌单或电台
    Search {
        keyword: String,
        #[arg(long = "type", value_enum, default_value_t = SearchTypeArg::Song)]
        search_type: SearchTypeArg,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },

    /// 查询歌曲详情或播放链接
    Song {
        #[command(subcommand)]
        sub: SongCommands,
    },

    /// 查询歌单内容
    Playlist {
        #[command(subcommand)]
        sub: PlaylistCommands,
    },

    /// 查看排行榜列表或指定榜单歌曲
    Toplist {
        #[arg(long)]
        index: Option<usize>,
    },

    /// 查看每日推荐（需登录）
    Recommend {
        #[arg(value_enum)]
        target: RecommendTarget,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },

    /// 获取私人 FM 歌曲（需登录）
    Fm,

    /// 查看歌曲评论
    Comments {
        id: u64,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },

    /// 红心喜爱歌曲（需登录）
    Like { id: u64 },

    /// 查询歌手热门歌曲
    Artist {
        id: u64,
        #[arg(long)]
        limit: Option<usize>,
    },

    /// 查询专辑歌曲
    Album {
        id: u64,
        #[arg(long)]
        limit: Option<usize>,
    },

    /// 登录认证管理
    Auth {
        #[command(subcommand)]
        sub: AuthCommands,
    },

    /// 读取本地配置
    Config {
        #[command(subcommand)]
        sub: ConfigCommands,
    },

    /// 批量下载歌曲/专辑/歌单/歌手热门曲目到本地
    Download(DownloadArgs),

    /// 播放歌曲/专辑/歌单/歌手热门，或恢复当前播放（经 daemon）
    Play(PlayArgs),

    /// 暂停播放（经 daemon）
    Pause,

    /// 继续播放（经 daemon）
    Resume,

    /// 播放/暂停切换（经 daemon）
    Toggle,

    /// 停止播放（经 daemon）
    Stop,

    /// 下一曲（经 daemon）
    Next {
        #[arg(default_value_t = 1)]
        n: usize,
    },

    /// 上一曲（经 daemon）
    Prev {
        #[arg(default_value_t = 1)]
        n: usize,
    },

    /// 设置音量 (0-100) 或相对增减 (+n / -n)
    Volume {
        #[arg(allow_hyphen_values = true)]
        value: String,
    },

    /// 设置播放模式
    Mode {
        #[arg(value_enum)]
        mode: PlayModeArg,
    },

    /// 跳转到指定秒数或相对增减 (+n / -n)
    Seek {
        #[arg(allow_hyphen_values = true)]
        position: String,
    },

    /// 查询当前播放状态
    Status,

    /// 获取当前播放歌曲歌词
    Lyrics {
        #[arg(long)]
        current: bool,
    },

    /// 播放队列操作（经 daemon）
    Queue {
        #[command(subcommand)]
        sub: QueueCommands,
    },

    /// 后台守护进程生命周期管理
    Daemon {
        #[arg(value_enum)]
        action: DaemonAction,
    },
}

#[derive(Debug, Subcommand)]
pub enum SongCommands {
    /// 获取歌曲元数据
    Info { id: u64 },
    /// 获取歌曲播放链接
    Url {
        id: u64,
        #[arg(long)]
        quality: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum PlaylistCommands {
    /// 展示歌单内所有曲目
    Show { id: u64 },
}

#[derive(Debug, Subcommand)]
pub enum AuthCommands {
    /// 查询当前登录状态
    Status,
    /// 扫码登录（支持 --no-wait 与 --check <unikey> 两轮 split-flow）
    Login {
        #[arg(long)]
        no_wait: bool,
        #[arg(long)]
        check: Option<String>,
    },
    /// 登出并清除 Cookie（需 --yes 确认）
    Logout {
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommands {
    /// 获取单个配置项的值
    Get { key: String },
    /// 列出全部配置项
    List,
}

#[derive(Debug, Subcommand)]
pub enum QueueCommands {
    /// 查看播放队列
    List,
    /// 追加歌曲 ID 到播放队列
    Add {
        #[arg(required = true)]
        ids: Vec<u64>,
    },
    /// 播放队列中第 index 首
    Play { index: usize },
    /// 清空播放队列（高风险，需 --yes 确认）
    Clear {
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Args)]
#[group(id = "source", required = true, multiple = false)]
pub struct DownloadSource {
    #[arg(long)]
    pub artist: Option<u64>,
    #[arg(long)]
    pub album: Option<u64>,
    #[arg(long, num_args = 1..)]
    pub songs: Option<Vec<u64>>,
    #[arg(long)]
    pub playlist: Option<u64>,
}

#[derive(Debug, Args)]
pub struct DownloadArgs {
    #[command(flatten)]
    pub source: DownloadSource,
    #[arg(long, default_value = ".")]
    pub path: String,
    #[arg(long)]
    pub limit: Option<usize>,
}

#[derive(Debug, Args)]
#[group(id = "play_source", required = false, multiple = false)]
pub struct PlaySource {
    #[arg(long)]
    pub id: Option<u64>,
    #[arg(long)]
    pub playlist: Option<u64>,
    #[arg(long)]
    pub index: Option<usize>,
    #[arg(long)]
    pub artist: Option<u64>,
    #[arg(long)]
    pub album: Option<u64>,
    #[arg(long, num_args = 1..)]
    pub songs: Option<Vec<u64>>,
}

#[derive(Debug, Args)]
pub struct PlayArgs {
    #[command(flatten)]
    pub source: PlaySource,
    #[arg(long)]
    pub limit: Option<usize>,
}
