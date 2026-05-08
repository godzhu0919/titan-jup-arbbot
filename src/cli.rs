use anyhow::{anyhow, Result};
use clap::Parser;

use crate::jupiter::quote::InstructionVersion;
use crate::swap_config::{ConfigOverrides, RpcEndpoint};

#[derive(Parser, Debug)]
#[command(name = "metis_arbitrage", version, about = "Metis arbitrage runner")]
pub struct CliArgs {
    /// 配置文件路径（默认 config.toml）
    #[arg(long, short = 'c', value_name = "PATH")]
    pub config: Option<String>,

    // -------------------- swap --------------------
    #[arg(long, value_name = "TAG")]
    pub swap_tag: Option<String>,

    #[arg(long, value_name = "MINT")]
    pub swap_token_a: Option<String>,

    /// 输出 token mint，支持多次传入或逗号分隔
    #[arg(long, value_name = "MINT", value_delimiter = ',')]
    pub swap_token_x: Vec<String>,

    /// 是否单跳路由（true/false）
    #[arg(long, value_parser = clap::value_parser!(bool), value_name = "BOOL")]
    pub swap_single_hop: Option<bool>,

    /// 最小输入金额
    #[arg(long, value_name = "FLOAT")]
    pub swap_amount_min: Option<f64>,

    /// 最大输入金额
    #[arg(long, value_name = "FLOAT")]
    pub swap_amount_max: Option<f64>,

    /// 输出代币小数位数
    #[arg(long, value_name = "INT")]
    pub swap_output_decimals: Option<u8>,

    /// 是否启用动态 Jito tip（true/false）
    #[arg(long, value_parser = clap::value_parser!(bool), value_name = "BOOL")]
    pub swap_jito_enable: Option<bool>,

    /// Jito tip 最小比例（0.0~1.0）
    #[arg(long, value_name = "FLOAT")]
    pub swap_jito_min_ratio: Option<f64>,

    /// Jito tip 最大比例（0.0~1.0）
    #[arg(long, value_name = "FLOAT")]
    pub swap_jito_max_ratio: Option<f64>,

    /// 兜底 Jito tip（SOL）
    #[arg(long, value_name = "FLOAT")]
    pub swap_jito_tip_sol: Option<f64>,

    // -------------------- logging --------------------
    #[arg(long, value_name = "DIR")]
    pub log_dir: Option<String>,

    #[arg(long, value_name = "NAME")]
    pub log_file_name: Option<String>,

    /// 日志级别（trace/debug/info/warn/error）
    #[arg(long, short = 'l', value_name = "LEVEL")]
    pub log_level: Option<String>,

    /// 是否写入文件（true/false）
    #[arg(long, value_parser = clap::value_parser!(bool), value_name = "BOOL")]
    pub log_write_to_file: Option<bool>,

    /// 是否输出到控制台（true/false）
    #[arg(long, value_parser = clap::value_parser!(bool), value_name = "BOOL")]
    pub log_write_to_stdout: Option<bool>,

    /// /quote 指令版本（V1/V2）
    #[arg(long = "swap-instruction-version", value_name = "V1|V2")]
    pub swap_instruction_version: Option<String>,

    /// 是否限制中间路由代币（true/false）
    #[arg(
        long = "swap-restrict-intermediate-tokens",
        value_parser = clap::value_parser!(bool),
        value_name = "BOOL"
    )]
    pub swap_restrict_intermediate_tokens: Option<bool>,

    // -------------------- rpc --------------------
    #[arg(long, value_name = "SECS")]
    pub rpc_refresh_interval_secs: Option<u64>,

    #[arg(long, value_name = "SECS")]
    pub rpc_timeout_secs: Option<u64>,

    /// RPC 端点，格式：URL[,WEIGHT]，可多次传入
    #[arg(long, value_name = "URL[,WEIGHT]")]
    pub rpc_endpoint: Vec<String>,
}

impl CliArgs {
    pub fn into_overrides(self) -> Result<(Option<String>, ConfigOverrides)> {
        let overrides = ConfigOverrides {
            swap_tag: self.swap_tag,
            swap_token_a: self.swap_token_a,
            swap_token_x: normalize_list(self.swap_token_x),
            swap_single_hop: self.swap_single_hop,
            swap_amount_min: self.swap_amount_min,
            swap_amount_max: self.swap_amount_max,
            swap_output_decimals: self.swap_output_decimals,
            swap_jito_enable: self.swap_jito_enable,
            swap_jito_min_ratio: self.swap_jito_min_ratio,
            swap_jito_max_ratio: self.swap_jito_max_ratio,
            swap_jito_tip_sol: self.swap_jito_tip_sol,

            log_dir: self.log_dir,
            log_file_name: self.log_file_name,
            log_level: self.log_level.map(|level| level.to_lowercase()),
            log_write_to_file: self.log_write_to_file,
            log_write_to_stdout: self.log_write_to_stdout,

            swap_instruction_version: match self.swap_instruction_version {
                Some(value) => Some(parse_instruction_version(&value)?),
                None => None,
            },
            swap_restrict_intermediate_tokens: self.swap_restrict_intermediate_tokens,

            rpc_refresh_interval_secs: self.rpc_refresh_interval_secs,
            rpc_timeout_secs: self.rpc_timeout_secs,
            // rpc_endpoints 下面单独处理，因为要 parse
            ..Default::default()
        };

        // 注意：overrides 现在不是 mut 了，如果你要后面再写入 rpc_endpoints，
        // 可以把 overrides 先声明成 mut，或者用 let mut overrides = ...
        let mut overrides = overrides;

        if !self.rpc_endpoint.is_empty() {
            let mut endpoints = Vec::with_capacity(self.rpc_endpoint.len());
            for raw in self.rpc_endpoint {
                endpoints.push(parse_rpc_endpoint(&raw)?);
            }
            overrides.rpc_endpoints = Some(endpoints);
        }

        let has_config_flag = self.config.is_some();
        ensure_required_cli(&overrides, has_config_flag)?;
        Ok((self.config, overrides))
    }
}

fn ensure_required_cli(overrides: &ConfigOverrides, has_config_flag: bool) -> Result<()> {
    if has_config_flag {
        // 使用 -c/--config 时，不强制要求 CLI 必填项
        return Ok(());
    }

    let mut missing = Vec::new();

    if overrides.swap_token_x.as_ref().is_none_or(|v| v.is_empty()) {
        missing.push("--swap-token-x");
    }
    if overrides.swap_token_a.is_none() {
        missing.push("--swap-token-a");
    }
    if overrides.swap_amount_min.is_none() {
        missing.push("--swap-amount-min");
    }
    if overrides.swap_amount_max.is_none() {
        missing.push("--swap-amount-max");
    }
    if overrides.swap_output_decimals.is_none() {
        missing.push("--swap-output-decimals");
    }
    if missing.is_empty() {
        return Ok(());
    }

    Err(anyhow!(
        "缺少必填命令行参数（必填项不会从 swap_config.toml 读取）：{}",
        missing.join(", ")
    ))
}

fn normalize_list(values: Vec<String>) -> Option<Vec<String>> {
    if values.is_empty() {
        return None;
    }
    let mut result = Vec::new();
    for raw in values {
        for part in raw.split(',') {
            let token = part.trim();
            if !token.is_empty() {
                result.push(token.to_string());
            }
        }
    }
    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

fn parse_instruction_version(value: &str) -> Result<InstructionVersion> {
    let normalized = value.trim().to_uppercase();
    match normalized.as_str() {
        "V1" => Ok(InstructionVersion::V1),
        "V2" => Ok(InstructionVersion::V2),
        _ => Err(anyhow!(
            "swap-instruction-version 仅支持 V1/V2，当前为: {value}"
        )),
    }
}

fn parse_rpc_endpoint(value: &str) -> Result<RpcEndpoint> {
    let raw = value.trim();
    if raw.is_empty() {
        return Err(anyhow!("rpc-endpoint 不能为空"));
    }

    let (url, weight) = if let Some((left, right)) = raw.rsplit_once(',') {
        let url = left.trim();
        let weight = parse_weight(right.trim())?;
        (url, weight)
    } else if let Some((left, right)) = raw.rsplit_once('@') {
        let url = left.trim();
        let weight = parse_weight(right.trim())?;
        (url, weight)
    } else {
        (raw, 1)
    };

    if url.is_empty() {
        return Err(anyhow!("rpc-endpoint URL 不能为空"));
    }

    Ok(RpcEndpoint {
        url: url.to_string(),
        weight,
    })
}

fn parse_weight(value: &str) -> Result<u32> {
    if value.is_empty() {
        return Err(anyhow!("rpc-endpoint 权重不能为空"));
    }
    let weight: u32 = value
        .parse()
        .map_err(|_| anyhow!("rpc-endpoint 权重必须是正整数: {value}"))?;
    if weight == 0 {
        return Err(anyhow!("rpc-endpoint 权重不能为 0"));
    }
    Ok(weight)
}
