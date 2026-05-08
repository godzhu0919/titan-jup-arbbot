use std::fs;
use std::sync::Arc;

use crate::jupiter::quote::InstructionVersion;
use anyhow::{bail, Result};
use serde::de::{self, Deserializer};
use serde::Deserialize;

/// 顶层配置
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    /// Swap 相关配置
    pub swap: Vec<SwapConfig>,
    /// 日志相关配置
    #[serde(default)]
    pub logging: LoggingConfig,
    /// API 相关配置
    #[serde(default)]
    pub api: ApiConfig,
    /// RPC 相关配置
    #[serde(default)]
    pub rpc: RpcConfig,
    /// 动态 Jito tip 配置
    #[serde(default)]
    pub dynamic_jito_tip: DynamicJitoConfig,
    /// OKX / 跨聚合器配置
    #[serde(default)]
    pub okx: OkxConfig,
}

#[derive(Debug, Default, Clone)]
pub struct ConfigOverrides {
    pub swap_tag: Option<String>,
    pub swap_token_a: Option<String>,
    pub swap_token_x: Option<Vec<String>>,
    pub swap_single_hop: Option<bool>,
    pub swap_instruction_version: Option<InstructionVersion>,
    pub swap_restrict_intermediate_tokens: Option<bool>,
    pub swap_amount_min: Option<f64>,
    pub swap_amount_max: Option<f64>,
    pub swap_output_decimals: Option<u8>,
    pub swap_jito_enable: Option<bool>,
    pub swap_jito_min_ratio: Option<f64>,
    pub swap_jito_max_ratio: Option<f64>,
    pub swap_jito_tip_sol: Option<f64>,
    pub log_dir: Option<String>,
    pub log_file_name: Option<String>,
    pub log_level: Option<String>,
    pub log_write_to_file: Option<bool>,
    pub log_write_to_stdout: Option<bool>,
    pub api_base_url: Option<String>,
    pub api_pool_max_idle_per_host: Option<usize>,
    pub api_timeout_secs: Option<u64>,
    pub rpc_refresh_interval_secs: Option<u64>,
    pub rpc_timeout_secs: Option<u64>,
    pub rpc_block_refresh_interval: Option<u64>,
    pub rpc_endpoints: Option<Vec<RpcEndpoint>>,
}

impl AppConfig {
    /// 配置校验
    pub fn validate(&self) -> Result<()> {
        if self.swap.is_empty() {
            bail!("swap 配置不能为空");
        }
        for swap in &self.swap {
            swap.validate()?;
        }
        self.logging.validate()?;
        self.api.validate()?;
        self.rpc.validate()?;
        self.dynamic_jito_tip.validate()?;
        self.okx.validate()?;
        Ok(())
    }
}

/// Swap 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwapConfig {
    /// 状态 / 类型标记（如策略名，可选）
    pub tag: Option<String>,

    /// 输入代币 mint（Token A）
    pub token_a: String,

    /// 输出代币 mint（Token X）
    #[serde(deserialize_with = "deserialize_token_x")]
    pub token_x: Vec<String>,

    /// 是否为单跳 swap
    #[serde(default)]
    pub single_hop: bool,

    /// /quote 指令版本（V1/V2）
    #[serde(default = "default_instruction_version")]
    pub instruction_version: InstructionVersion,

    /// 限制中间路由代币
    #[serde(default = "default_restrict_intermediate_tokens")]
    pub restrict_intermediate_tokens: bool,

    /// Jupiter 普通 roundtrip 滑点，单位 bps。
    #[serde(default = "default_jupiter_slippage_bps")]
    pub jupiter_slippage_bps: u16,

    /// 是否为原生 SOL（根据 token_a 自动计算）
    #[serde(skip)]
    pub is_native_sol: bool,

    /// 金额及精度配置
    pub amount_config: AmountConfig,
}

impl SwapConfig {
    /// Swap 配置校验
    pub fn validate(&self) -> Result<()> {
        if let Some(tag) = &self.tag {
            if tag.trim().is_empty() {
                bail!("swap.tag 不能为空");
            }
        }
        if self.token_a.trim().is_empty() || self.token_x.is_empty() {
            bail!("swap.token_a / swap.token_x 不能为空");
        }
        if self.token_x.iter().any(|t| t.trim().is_empty()) {
            bail!("swap.token_x 不能为空字符串");
        }
        if self.token_x.iter().all(|t| t == &self.token_a) {
            bail!("swap.token_x 不能全部等于 swap.token_a");
        }
        if self.jupiter_slippage_bps > 10_000 {
            bail!("swap.jupiter_slippage_bps 不能超过 10000");
        }
        self.amount_config.validate()?;
        Ok(())
    }

    /// 根据 token_a 自动填充派生字段
    pub fn apply_derived(&mut self) {
        self.is_native_sol = self.token_a == SOL_MINT;
        self.amount_config.input_decimals = if self.is_native_sol { 9 } else { 6 };
    }
}

/// Swap 金额及精度配置
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AmountConfig {
    /// 最小输入金额（人类可读）
    #[serde(deserialize_with = "deserialize_strict_float")]
    pub min: f64,

    /// 最大输入金额（人类可读）
    #[serde(deserialize_with = "deserialize_strict_float")]
    pub max: f64,

    /// 输入代币精度（如 SOL=9，USDC=6）
    #[serde(skip)]
    pub input_decimals: u8,

    /// 输出代币的小数位数
    pub output_decimals: u8,
}

/// 动态 Jito tip 配置（全局）
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DynamicJitoConfig {
    /// 是否启用动态费用策略
    #[serde(default)]
    pub jito_enable: bool,

    /// 最小比例（0.0 ~ 1.0）
    #[serde(
        default = "default_jito_min_ratio",
        deserialize_with = "deserialize_strict_float"
    )]
    pub min_ratio: f64,

    /// 最大比例（0.0 ~ 1.0）
    #[serde(
        default = "default_jito_max_ratio",
        deserialize_with = "deserialize_strict_float"
    )]
    pub max_ratio: f64,

    /// Jito tip（单位：SOL）
    #[serde(
        default = "default_jito_tip_sol",
        deserialize_with = "deserialize_strict_float"
    )]
    pub jito_tip_sol: f64,

    /// Jito dispatcher worker 数量
    #[serde(default = "default_jito_worker_count")]
    pub worker_count: usize,

    /// 每个 worker 的队列容量
    #[serde(default = "default_jito_queue_per_worker")]
    pub queue_per_worker: usize,
}

impl Default for DynamicJitoConfig {
    fn default() -> Self {
        Self {
            jito_enable: false,
            min_ratio: default_jito_min_ratio(),
            max_ratio: default_jito_max_ratio(),
            jito_tip_sol: default_jito_tip_sol(),
            worker_count: default_jito_worker_count(),
            queue_per_worker: default_jito_queue_per_worker(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OkxConfig {
    pub okx_enabled: bool,
    pub okx_chain_index: u16,
    #[serde(deserialize_with = "deserialize_strict_float")]
    pub okx_slippage_percent: f64,
    pub okx_min_profit_lamports: u64,
    #[serde(deserialize_with = "deserialize_strict_float")]
    pub okx_min_profit_bps: f64,
    pub okx_timeout_ms: u64,
    pub okx_max_retries: usize,
    pub cross_aggregator_enabled: bool,
    #[serde(default)]
    pub cross_aggregator_mode: CrossAggregatorMode,
    #[serde(default)]
    #[allow(dead_code)]
    pub cross_aggregator_allow_loss_send: bool,
    #[serde(default = "default_cross_aggregator_slippage_bps")]
    pub cross_aggregator_slippage_bps: u16,
    #[serde(default = "default_cross_titan_slippage_bps")]
    pub cross_titan_slippage_bps: u16,
}

impl Default for OkxConfig {
    fn default() -> Self {
        Self {
            okx_enabled: true,
            okx_chain_index: 501,
            okx_slippage_percent: 0.3,
            okx_min_profit_lamports: 5_000,
            okx_min_profit_bps: 20.0,
            okx_timeout_ms: 800,
            okx_max_retries: 2,
            cross_aggregator_enabled: true,
            cross_aggregator_mode: CrossAggregatorMode::Live,
            cross_aggregator_allow_loss_send: false,
            cross_aggregator_slippage_bps: default_cross_aggregator_slippage_bps(),
            cross_titan_slippage_bps: default_cross_titan_slippage_bps(),
        }
    }
}

impl OkxConfig {
    pub fn validate(&self) -> Result<()> {
        if self.okx_chain_index != 501 {
            bail!("okx_chain_index 当前仅支持 Solana 主网 501");
        }
        if !self.okx_slippage_percent.is_finite() || self.okx_slippage_percent <= 0.0 {
            bail!("okx_slippage_percent 必须为正数");
        }
        if !self.okx_min_profit_bps.is_finite() || self.okx_min_profit_bps < 0.0 {
            bail!("okx_min_profit_bps 必须为非负有效数字");
        }
        if self.okx_timeout_ms == 0 {
            bail!("okx_timeout_ms 不能为 0");
        }
        if self.okx_max_retries == 0 {
            bail!("okx_max_retries 不能为 0");
        }
        if self.cross_aggregator_slippage_bps > 10_000 {
            bail!("cross_aggregator_slippage_bps 不能超过 10000");
        }
        if self.cross_titan_slippage_bps > 10_000 {
            bail!("cross_titan_slippage_bps 不能超过 10000");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CrossAggregatorMode {
    QuoteOnly,
    InstructionOnly,
    SimulateOnly,
    #[default]
    Live,
}

const SOL_MINT: &str = "So11111111111111111111111111111111111111112";

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TokenXInput {
    One(String),
    Many(Vec<String>),
}

fn deserialize_token_x<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let input = TokenXInput::deserialize(deserializer)?;
    let raw: Vec<String> = match input {
        TokenXInput::One(s) => vec![s],
        TokenXInput::Many(v) => v,
    };

    let mut cleaned = Vec::new();
    for item in raw {
        let value = item.trim();
        if value.is_empty() {
            continue;
        }
        if value.contains(',') {
            for part in value.split(',') {
                let token = part.trim();
                if token.is_empty() {
                    continue;
                }
                cleaned.push(token.to_string());
            }
        } else {
            cleaned.push(value.to_string());
        }
    }

    if cleaned.is_empty() {
        return Err(de::Error::custom("swap.token_x 不能为空"));
    }

    Ok(cleaned)
}

fn deserialize_strict_float<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    match value {
        toml::Value::Float(value) => Ok(value),
        toml::Value::Integer(value) => Err(de::Error::custom(format!(
            "必须是小数（例如 1.0），不能是整数 {value}"
        ))),
        _ => Err(de::Error::custom("必须是小数（例如 1.0）")),
    }
}

impl DynamicJitoConfig {
    /// 动态费用策略配置校验
    pub fn validate(&self) -> Result<()> {
        if self.worker_count == 0 {
            bail!("dynamic_jito_tip.worker_count 不能为 0");
        }
        if self.queue_per_worker == 0 {
            bail!("dynamic_jito_tip.queue_per_worker 不能为 0");
        }
        if self.jito_tip_sol < 0.0 {
            bail!("dynamic_jito_tip.jito_tip_sol 不能为负数");
        }
        // 未启用时，不强制校验具体参数
        if !self.jito_enable {
            return Ok(());
        }
        if !self.min_ratio.is_finite() || !self.max_ratio.is_finite() {
            bail!("dynamic_jito_tip.min_ratio/max_ratio 必须为有效数字");
        }
        if !(0.0..=1.0).contains(&self.min_ratio) || !(0.0..=1.0).contains(&self.max_ratio) {
            bail!("dynamic_jito_tip.min_ratio/max_ratio 必须在 0.0~1.0");
        }
        if self.min_ratio > self.max_ratio {
            bail!("dynamic_jito_tip.min_ratio 不能大于 max_ratio");
        }
        Ok(())
    }
}

impl AmountConfig {
    /// 金额配置校验
    pub fn validate(&self) -> Result<()> {
        if self.min <= 0.0 || self.max <= 0.0 {
            bail!("swap.amount_config.min/max 必须为正数");
        }
        if self.min > self.max {
            bail!("swap.amount_config.min 不能大于 max");
        }
        if self.output_decimals > 18 {
            bail!("swap.amount_config.output_decimals 不能大于 18");
        }
        if self.input_decimals == 0 || self.input_decimals > 18 {
            bail!("swap.amount_config.input_decimals 必须在 1~18 之间");
        }
        Ok(())
    }
}

/// 日志配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoggingConfig {
    /// 日志目录
    pub log_dir: String,
    /// 日志文件名前缀（按天滚动）
    pub file_name: String,
    /// 日志级别（info/debug/warn/error）
    pub level: String,
    /// 是否写入文件
    pub write_to_file: bool,
    /// 是否输出到控制台
    pub write_to_stdout: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            log_dir: "logs".to_string(),
            file_name: "app.log".to_string(),
            level: "info".to_string(),
            write_to_file: true,
            write_to_stdout: false,
        }
    }
}

impl LoggingConfig {
    /// 日志配置校验
    pub fn validate(&self) -> Result<()> {
        if self.log_dir.trim().is_empty() {
            bail!("logging.log_dir 不能为空");
        }
        if self.file_name.trim().is_empty() {
            bail!("logging.file_name 不能为空");
        }
        let level = self.level.to_lowercase();
        let allowed = ["trace", "debug", "info", "warn", "error"];
        if !allowed.contains(&level.as_str()) {
            bail!("logging.level 仅支持 trace/debug/info/warn/error");
        }
        Ok(())
    }
}

/// API 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiConfig {
    /// API Base URL
    pub base_url: String,
    /// 连接池最大空闲连接数
    pub pool_max_idle_per_host: usize,
    /// 请求超时（秒）
    pub timeout_secs: u64,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:9601".to_string(),
            pool_max_idle_per_host: 16,
            timeout_secs: 10,
        }
    }
}

impl ApiConfig {
    /// API 配置校验
    pub fn validate(&self) -> Result<()> {
        if self.base_url.trim().is_empty() {
            bail!("api.base_url 不能为空");
        }
        if self.pool_max_idle_per_host == 0 {
            bail!("api.pool_max_idle_per_host 不能为 0");
        }
        if self.timeout_secs == 0 {
            bail!("api.timeout_secs 不能为 0");
        }
        Ok(())
    }
}

/// RPC 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RpcConfig {
    /// RPC 端点列表（带权重）
    #[serde(default)]
    pub endpoints: Vec<RpcEndpoint>,
    /// RPC 可用性刷新间隔（秒）
    #[serde(default = "default_rpc_refresh_interval_secs")]
    pub refresh_interval_secs: u64,
    /// RPC 请求超时（秒）
    #[serde(default = "default_rpc_timeout_secs")]
    pub timeout_secs: u64,
    /// blockhash 刷新间隔（秒）
    #[serde(default = "default_rpc_block_refresh_interval_secs")]
    pub block_refresh_interval: u64,
}

impl Default for RpcConfig {
    fn default() -> Self {
        Self {
            endpoints: Vec::new(),
            refresh_interval_secs: default_rpc_refresh_interval_secs(),
            timeout_secs: default_rpc_timeout_secs(),
            block_refresh_interval: default_rpc_block_refresh_interval_secs(),
        }
    }
}

impl RpcConfig {
    /// RPC 配置校验
    pub fn validate(&self) -> Result<()> {
        if self.endpoints.is_empty() {
            bail!("rpc.endpoints 不能为空");
        }
        for ep in &self.endpoints {
            ep.validate()?;
        }
        if self.refresh_interval_secs == 0 {
            bail!("rpc.refresh_interval_secs 不能为 0");
        }
        if self.timeout_secs == 0 {
            bail!("rpc.timeout_secs 不能为 0");
        }
        if self.block_refresh_interval == 0 {
            bail!("rpc.block_refresh_interval 不能为 0");
        }
        Ok(())
    }
}

/// RPC 端点配置（带权重）
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RpcEndpoint {
    /// RPC URL
    pub url: String,
    /// 权重（越大被选中概率越高）
    #[serde(default = "default_rpc_weight")]
    pub weight: u32,
}

impl RpcEndpoint {
    pub fn validate(&self) -> Result<()> {
        if self.url.trim().is_empty() {
            bail!("rpc.endpoints.url 不能为空");
        }
        if self.weight == 0 {
            bail!("rpc.endpoints.weight 不能为 0");
        }
        Ok(())
    }
}

fn default_rpc_refresh_interval_secs() -> u64 {
    60
}

fn default_rpc_weight() -> u32 {
    1
}

fn default_rpc_timeout_secs() -> u64 {
    10
}

fn default_rpc_block_refresh_interval_secs() -> u64 {
    10
}

fn default_instruction_version() -> InstructionVersion {
    InstructionVersion::V2
}

fn default_restrict_intermediate_tokens() -> bool {
    true
}

fn default_jupiter_slippage_bps() -> u16 {
    200
}

fn default_cross_aggregator_slippage_bps() -> u16 {
    200
}

fn default_cross_titan_slippage_bps() -> u16 {
    50
}

fn default_jito_min_ratio() -> f64 {
    0.50
}

fn default_jito_max_ratio() -> f64 {
    0.97
}

fn default_jito_tip_sol() -> f64 {
    0.000001
}

fn default_jito_worker_count() -> usize {
    8
}

fn default_jito_queue_per_worker() -> usize {
    2
}

pub fn load_swap_config(config_path: Option<&str>, overrides: &ConfigOverrides) -> Arc<AppConfig> {
    Arc::new(load_swap_config_inner(config_path, overrides))
}

fn load_swap_config_inner(config_path: Option<&str>, overrides: &ConfigOverrides) -> AppConfig {
    let (content, source_path) = if let Some(path) = config_path {
        (
            fs::read_to_string(path).unwrap_or_else(|err| panic!("读取配置文件失败: {err}")),
            path.to_string(),
        )
    } else if let Ok(content) = fs::read_to_string("config.toml") {
        (content, "config.toml".to_string())
    } else if let Ok(content) = fs::read_to_string("config/config.toml") {
        (content, "config/config.toml".to_string())
    } else {
        panic!("读取配置文件失败：已尝试 config.toml、config/config.toml");
    };
    let mut config: AppConfig = toml::from_str(&content)
        .unwrap_or_else(|err| panic!("解析配置文件失败: {source_path}: {err}"));
    apply_overrides(&mut config, overrides);
    for swap in &mut config.swap {
        swap.apply_derived();
    }
    config
        .validate()
        .unwrap_or_else(|err| panic!("配置文件校验失败: {source_path}: {err}"));
    config
}

fn apply_if_some_ref<T: Clone>(dest: &mut T, src: Option<&T>) {
    if let Some(value) = src {
        *dest = value.clone();
    }
}

fn apply_overrides(config: &mut AppConfig, overrides: &ConfigOverrides) {
    apply_if_some_ref(&mut config.logging.log_dir, overrides.log_dir.as_ref());
    apply_if_some_ref(
        &mut config.logging.file_name,
        overrides.log_file_name.as_ref(),
    );
    if let Some(value) = &overrides.log_level {
        config.logging.level = value.to_lowercase();
    }
    apply_if_some_ref(
        &mut config.logging.write_to_file,
        overrides.log_write_to_file.as_ref(),
    );
    apply_if_some_ref(
        &mut config.logging.write_to_stdout,
        overrides.log_write_to_stdout.as_ref(),
    );

    apply_if_some_ref(&mut config.api.base_url, overrides.api_base_url.as_ref());
    apply_if_some_ref(
        &mut config.api.pool_max_idle_per_host,
        overrides.api_pool_max_idle_per_host.as_ref(),
    );
    apply_if_some_ref(
        &mut config.api.timeout_secs,
        overrides.api_timeout_secs.as_ref(),
    );
    apply_if_some_ref(
        &mut config.rpc.refresh_interval_secs,
        overrides.rpc_refresh_interval_secs.as_ref(),
    );
    apply_if_some_ref(
        &mut config.rpc.timeout_secs,
        overrides.rpc_timeout_secs.as_ref(),
    );
    apply_if_some_ref(
        &mut config.rpc.block_refresh_interval,
        overrides.rpc_block_refresh_interval.as_ref(),
    );
    apply_if_some_ref(&mut config.rpc.endpoints, overrides.rpc_endpoints.as_ref());

    apply_if_some_ref(
        &mut config.dynamic_jito_tip.jito_enable,
        overrides.swap_jito_enable.as_ref(),
    );
    apply_if_some_ref(
        &mut config.dynamic_jito_tip.min_ratio,
        overrides.swap_jito_min_ratio.as_ref(),
    );
    apply_if_some_ref(
        &mut config.dynamic_jito_tip.max_ratio,
        overrides.swap_jito_max_ratio.as_ref(),
    );
    apply_if_some_ref(
        &mut config.dynamic_jito_tip.jito_tip_sol,
        overrides.swap_jito_tip_sol.as_ref(),
    );

    let has_swap_override = overrides.swap_tag.is_some()
        || overrides.swap_token_a.is_some()
        || overrides.swap_token_x.is_some()
        || overrides.swap_single_hop.is_some()
        || overrides.swap_instruction_version.is_some()
        || overrides.swap_restrict_intermediate_tokens.is_some()
        || overrides.swap_amount_min.is_some()
        || overrides.swap_amount_max.is_some()
        || overrides.swap_output_decimals.is_some();

    if !has_swap_override {
        return;
    }

    for swap in &mut config.swap {
        if let Some(value) = &overrides.swap_tag {
            swap.tag = Some(value.clone());
        }
        apply_if_some_ref(&mut swap.token_a, overrides.swap_token_a.as_ref());
        apply_if_some_ref(&mut swap.token_x, overrides.swap_token_x.as_ref());
        apply_if_some_ref(&mut swap.single_hop, overrides.swap_single_hop.as_ref());
        apply_if_some_ref(
            &mut swap.instruction_version,
            overrides.swap_instruction_version.as_ref(),
        );
        apply_if_some_ref(
            &mut swap.restrict_intermediate_tokens,
            overrides.swap_restrict_intermediate_tokens.as_ref(),
        );
        apply_if_some_ref(
            &mut swap.amount_config.min,
            overrides.swap_amount_min.as_ref(),
        );
        apply_if_some_ref(
            &mut swap.amount_config.max,
            overrides.swap_amount_max.as_ref(),
        );
        apply_if_some_ref(
            &mut swap.amount_config.output_decimals,
            overrides.swap_output_decimals.as_ref(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, CrossAggregatorMode};

    #[test]
    fn parses_usdc_swap_okx_config() {
        let mut config: AppConfig =
            toml::from_str(include_str!("../usdc_swap.toml")).expect("parse usdc_swap.toml");
        for swap in &mut config.swap {
            swap.apply_derived();
        }
        config.validate().expect("validate usdc_swap.toml");

        assert!(config.okx.okx_enabled);
        assert!(config.okx.cross_aggregator_enabled);
        assert_eq!(config.okx.okx_chain_index, 501);
        assert_eq!(config.okx.cross_aggregator_mode, CrossAggregatorMode::Live);
        assert_eq!(config.okx.cross_aggregator_slippage_bps, 0);
        assert_eq!(config.okx.cross_titan_slippage_bps, 50);
        assert_eq!(config.swap[0].jupiter_slippage_bps, 0);
        assert_eq!(
            config.swap[0].token_a,
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
        );
        assert!(!config.swap[0].token_x.is_empty());
    }
}
