mod args;
mod commands;
mod output;

use std::process::ExitCode;

use clap::Parser;
use musicbox_core::{AppPaths, Config, NetEaseApi};
use musicbox_daemon::{InstanceLock, is_daemon_running};
use tracing_subscriber::EnvFilter;

use crate::args::Cli;
use crate::output::{CliContext, EXIT_DAEMON_NOT_RUNNING, EXIT_GENERIC};

fn init_logging(paths: &AppPaths) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let _ = paths.ensure_dirs();
    let dir = paths.log_path.parent()?;
    let file_name = paths.log_path.file_name()?.to_str()?;
    let file_appender = tracing_appender::rolling::never(dir, file_name);
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(non_blocking)
        .try_init();
    Some(guard)
}

#[tokio::main]
async fn main() -> ExitCode {
    let paths = AppPaths::resolve();
    let _log_guard = init_logging(&paths);

    let cli = Cli::parse();

    let Some(command) = cli.command else {
        // No subcommand -> launch interactive TUI (mutually exclusive with daemon via flock)
        if is_daemon_running(&paths).await {
            eprintln!(
                "musicbox daemon 正在运行，TUI 与 daemon 互斥。\n\
                 请先 `musicbox daemon stop`，或直接用 `musicbox status` 等命令控制播放。"
            );
            return ExitCode::from(EXIT_DAEMON_NOT_RUNNING as u8);
        }
        let Some(_lock) = InstanceLock::try_acquire(&paths.lock_path) else {
            eprintln!("无法获取 musicbox 运行锁，可能已有实例在运行。");
            return ExitCode::from(EXIT_GENERIC as u8);
        };
        if let Err(e) = musicbox_tui::run_tui(paths).await {
            eprintln!("TUI 运行错误: {e}");
            return ExitCode::from(EXIT_GENERIC as u8);
        }
        return ExitCode::SUCCESS;
    };

    let ctx = CliContext {
        json_mode: cli.json,
        quiet: cli.quiet,
        dry_run: cli.dry_run,
        no_daemon_autostart: cli.no_daemon_autostart,
    };

    let config = match Config::load(&paths) {
        Ok(c) => c,
        Err(e) => {
            let code = ctx.emit_err("api_error", &format!("加载配置失败: {e}"), None, EXIT_GENERIC);
            return ExitCode::from(code as u8);
        }
    };
    let api = match NetEaseApi::new(paths.clone(), config) {
        Ok(a) => a,
        Err(e) => {
            let code = ctx.emit_err(
                "api_error",
                &format!("初始化 API 客户端失败: {e}"),
                None,
                EXIT_GENERIC,
            );
            return ExitCode::from(code as u8);
        }
    };

    let code = commands::dispatch(&paths, &api, ctx, command).await;
    ExitCode::from(code as u8)
}
