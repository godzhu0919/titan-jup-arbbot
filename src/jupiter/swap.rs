use serde::{Deserialize, Serialize};

use super::quote::QuoteResponse;

/// /swap 请求体
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SwapRequest {
    /// 用户公钥
    pub user_public_key: String,
    /// 自定义手续费支付人
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payer: Option<String>,
    /// 是否自动包裹/解包 SOL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrap_and_unwrap_sol: Option<bool>,
    /// 是否使用共享账户
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_shared_accounts: Option<bool>,
    /// 平台费收取账户（需要初始化的 ATA）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fee_account: Option<String>,
    /// 追踪账户（用于统计/归因）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking_account: Option<String>,
    /// 优先费 / Jito tip（二选一）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prioritization_fee_lamports: Option<PrioritizationFeeLamports>,
    /// 是否构建 legacy 交易（需要与 /quote 一致）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_legacy_transaction: Option<bool>,
    /// 目标 Token 账户（与 nativeDestinationAccount 互斥）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination_token_account: Option<String>,
    /// 目标原生 SOL 账户（与 destinationTokenAccount 互斥）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_destination_account: Option<String>,
    /// 动态计算 CU 限制
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dynamic_compute_unit_limit: Option<bool>,
    /// 跳过用户账户 RPC 检查
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_user_accounts_rpc_calls: Option<bool>,
    /// 使用 Jupiter token ledger，把前一腿输出作为 route_with_token_ledger 输入
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_token_ledger: Option<bool>,
    /// 动态滑点（官方标注已不再维护）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dynamic_slippage: Option<bool>,
    /// 手动指定 CU 单价（微 lamports）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compute_unit_price_micro_lamports: Option<u64>,
    /// 交易有效 slot 数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blockhash_slots_to_expiry: Option<u8>,
    /// /quote 返回结果
    pub quote_response: Option<QuoteResponse>,
}

/// /swap 返回体
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapResponse {
    /// base64 的未签名交易
    pub swap_transaction: String,
    /// 最后有效区块高度
    pub last_valid_block_height: u64,
    /// 计算得到的优先费（可选）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prioritization_fee_lamports: Option<u64>,
}

/// prioritizationFeeLamports 字段的联合类型
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PrioritizationFeeLamports {
    PriorityLevelWithMaxLamports(PriorityLevelWithMaxLamports),
    JitoTipLamports(JitoTipLamports),
    JitoTipLamportsWithPayer(JitoTipLamportsWithPayer),
}

/// 优先费：按等级估算并限制最大 lamports
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriorityLevelWithMaxLamports {
    pub priority_level_with_max_lamports: PriorityLevelWithMaxLamportsInner,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriorityLevelWithMaxLamportsInner {
    pub priority_level: PriorityLevel,
    pub max_lamports: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub global: Option<bool>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PriorityLevel {
    Medium,
    High,
    VeryHigh,
}

/// Jito tip：直接给定 lamports
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JitoTipLamports {
    pub jito_tip_lamports: u64,
}

/// Jito tip：指定付款人
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JitoTipLamportsWithPayer {
    pub jito_tip_lamports_with_payer: JitoTipLamportsWithPayerInner,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JitoTipLamportsWithPayerInner {
    pub lamports: u64,
    pub payer: String,
}
