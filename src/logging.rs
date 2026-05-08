use std::fs;

use anyhow::{Context, Result};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{
    fmt,
    fmt::writer::{BoxMakeWriter, MakeWriterExt},
    EnvFilter,
};

/// 初始化 tracing 日志（可选输出到文件/控制台）
/// - log_dir: 日志目录
/// - file_name: 日志文件名前缀（按天滚动）
/// - level: 日志级别（如 "info" / "debug"）
/// - write_to_file: 是否写入文件
/// - write_to_stdout: 是否输出到控制台
pub fn init_logging(
    log_dir: &str,
    file_name: &str,
    level: &str,
    write_to_file: bool,
    write_to_stdout: bool,
) -> Result<Option<WorkerGuard>> {
    let bundle_log_only = std::env::var("BUNDLE_LOG_ONLY")
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(true);

    let filter = if bundle_log_only {
        EnvFilter::try_new("off,bundle=info").unwrap_or_else(|_| EnvFilter::new("bundle=info"))
    } else {
        EnvFilter::try_new(level).unwrap_or_else(|_| EnvFilter::new("info"))
    };
    let mut guard = None;

    let writer: BoxMakeWriter = if write_to_file {
        fs::create_dir_all(log_dir).context("创建日志目录失败")?;
        let appender = tracing_appender::rolling::daily(log_dir, file_name);
        let (non_blocking, new_guard) = tracing_appender::non_blocking(appender);
        guard = Some(new_guard);

        if write_to_stdout {
            BoxMakeWriter::new(std::io::stdout.and(non_blocking))
        } else {
            BoxMakeWriter::new(non_blocking)
        }
    } else if write_to_stdout {
        BoxMakeWriter::new(std::io::stdout)
    } else {
        BoxMakeWriter::new(std::io::sink)
    };

    // 同时写文件与控制台时，关闭 ANSI，避免日志文件包含转义字符
    let enable_ansi = write_to_stdout && !write_to_file;
    let builder = fmt()
        .with_env_filter(filter)
        .with_ansi(enable_ansi)
        .with_writer(writer)
        .with_target(!bundle_log_only)
        .with_level(!bundle_log_only);
    if bundle_log_only {
        builder.without_time().init();
    } else {
        builder.init();
    }

    Ok(guard)
}
