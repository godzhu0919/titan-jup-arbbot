mod cli;
mod jupiter;
mod logging;
mod okx;
mod runner;
mod state;
mod swap_config;
mod titan;
mod utils;

use anyhow::Result;
use clap::Parser;
use rand::Rng;
use tracing::{debug, error, warn};

use tokio::time::{sleep as tokio_sleep, Duration as TokioDuration};

use crate::cli::CliArgs;
use crate::logging::init_logging;
use crate::runner::run;

use crate::swap_config::load_swap_config;
use crate::utils::sol_price::start_sol_price_updater;
use crate::utils::sol_tools::{get_address, init_rpc_clients, start_blockhash_refresher};
use crate::utils::types;

#[allow(unused_imports)]
use crate::utils::tx_builder::{
    build_swap_tx_from_response, build_swap_tx_from_responses, sign_swap_transaction,
};

#[tokio::main]
async fn main() -> Result<()> {
    let cli = CliArgs::parse();
    let (config_path, overrides) = cli.into_overrides()?;
    let config = load_swap_config(config_path.as_deref(), &overrides);
    debug!(logging = ?config.logging, "加载日志配置");

    warn!("当前运行账户是: {}", get_address());
    let jitter_ms = rand::rng().random_range(100..=1000);
    debug!(ms = jitter_ms, "random startup delay");
    // 停止1.5秒+随机延迟
    tokio_sleep(TokioDuration::from_millis(1500 + jitter_ms)).await;

    let _log_guard = init_logging(
        &config.logging.log_dir,
        &config.logging.file_name,
        &config.logging.level,
        config.logging.write_to_file,
        config.logging.write_to_stdout,
    )?;

    start_sol_price_updater(30, 1.0);

    let rpc_refresh_interval_secs = config.rpc.refresh_interval_secs;
    let rpc_block_refresh_interval = config.rpc.block_refresh_interval;
    let rpc_timeout_secs = config.rpc.timeout_secs;
    let rpc_endpoints: Vec<(String, u32)> = config
        .rpc
        .endpoints
        .clone()
        .into_iter()
        .map(|ep| (ep.url, ep.weight))
        .collect();
    init_rpc_clients(rpc_endpoints, rpc_refresh_interval_secs, rpc_timeout_secs)?;
    start_blockhash_refresher(rpc_block_refresh_interval)?;

    let swaps = config.swap.clone();
    if swaps.len() == 1 {
        if let Err(err) = run(
            swaps[0].clone(),
            config.api.clone(),
            config.dynamic_jito_tip.clone(),
            config.okx.clone(),
        )
        .await
        {
            error!(error = %err, "运行失败");
            return Err(err);
        }
        return Ok(());
    }

    let mut set = tokio::task::JoinSet::new();
    for swap in swaps {
        let api = config.api.clone();
        let dynamic_jito_tip = config.dynamic_jito_tip.clone();
        let okx = config.okx.clone();
        set.spawn(run(swap, api, dynamic_jito_tip, okx));
    }
    while let Some(res) = set.join_next().await {
        match res {
            Ok(Ok(())) => {}
            Ok(Err(err)) => error!(error = %err, "运行失败"),
            Err(err) => error!(error = %err, "任务异常退出"),
        }
    }

    Ok(())
}
