use serde::{Deserialize, Serialize};

/// /quote 的 swapMode
#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum SwapMode {
    #[default]
    ExactIn,
    ExactOut,
}

/// /quote 的 instructionVersion
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum InstructionVersion {
    #[serde(rename = "V1")]
    V1,
    #[serde(rename = "V2")]
    V2,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QuoteQuery {
    /// 输入代币 mint
    pub input_mint: String,
    /// 输出代币 mint
    pub output_mint: String,
    /// 交换数量（原始整数，未除 decimals）
    pub amount: u64,

    /// 如果为 true，则路由将排除 HumidiFi。 7.0.5版本
    #[serde(skip_serializing_if = "Option::is_none")]
    pub for_jito_bundle: Option<bool>,

    /// 如果为 true，这将始终允许选择排名前 3 的中间代币作为输入和输出的代币。7.0.4版本
    #[serde(skip_serializing_if = "Option::is_none")]
    pub support_dynamic_intermediate_tokens: Option<bool>,

    /// 滑点（bps），默认 50
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slippage_bps: Option<u16>,

    /// ExactIn / ExactOut
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swap_mode: Option<SwapMode>,

    /// 指定 DEX（逗号分隔）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dexes: Option<String>,

    /// 排除 DEX（逗号分隔）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_dexes: Option<String>,

    /// 预估最大账户数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_accounts: Option<u64>,

    /// 指令版本（V1/V2）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instruction_version: Option<InstructionVersion>,

    /// 强制使用 legacy 交易
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_legacy_transaction: Option<bool>,

    /// 平台费 bps
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform_fee_bps: Option<u16>,

    /// 仅直连路由
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only_direct_routes: Option<bool>,

    /// 限制中间路由代币
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restrict_intermediate_tokens: Option<bool>,

    /// 动态滑点（官方标注已不再适用）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dynamic_slippage: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QuoteResponse {
    /// 输入代币 mint
    pub input_mint: String,
    /// 输出代币 mint
    pub output_mint: String,
    pub in_amount: String,
    pub out_amount: String,
    /// 计入滑点后的最小成交数量
    pub other_amount_threshold: String,
    pub swap_mode: SwapMode,
    pub slippage_bps: u16,
    pub price_impact_pct: String,
    pub route_plan: Vec<RoutePlan>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform_fee: Option<PlatformFee>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub instruction_version: Option<InstructionVersion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_slot: Option<u64>,
    /// API 返回为 number，可能是小数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_taken: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoutePlan {
    pub swap_info: SwapInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bps: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SwapInfo {
    pub amm_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub input_mint: String,
    pub output_mint: String,
    pub in_amount: String,
    pub out_amount: String,
    /// 已废弃，但部分路由仍可能返回
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fee_amount: Option<String>,
    /// 已废弃，但部分路由仍可能返回
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fee_mint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlatformFee {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fee_bps: Option<u16>,
}
