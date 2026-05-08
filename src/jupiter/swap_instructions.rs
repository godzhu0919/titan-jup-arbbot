use serde::{Deserialize, Serialize};

use super::swap::SwapRequest;

/// /swap-instructions 请求体（与 /swap 相同）
pub type SwapInstructionsRequest = SwapRequest;

/// /swap-instructions 返回体
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapInstructionsResponse {
    /// 其他指令（如 Jito tip）
    #[serde(default)]
    pub other_instructions: Vec<Instruction>,
    /// ComputeBudget 指令
    #[serde(default)]
    pub compute_budget_instructions: Vec<Instruction>,
    /// 账户初始化等 setup 指令
    #[serde(default)]
    pub setup_instructions: Vec<Instruction>,
    /// Jupiter token ledger 指令；跨聚合器时必须放在第一腿 swap 之前
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_ledger_instruction: Option<Instruction>,
    /// 核心 swap 指令
    pub swap_instruction: Instruction,
    /// 清理指令（如 wrap/unwrap SOL）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup_instruction: Option<Instruction>,
    /// 地址查找表（V0 交易）
    pub address_lookup_table_addresses: Vec<String>,
}

/// 通用指令结构
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instruction {
    pub program_id: String,
    pub accounts: Vec<AccountMeta>,
    pub data: String,
}

/// 指令账户元信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountMeta {
    pub pubkey: String,
    pub is_signer: bool,
    pub is_writable: bool,
}
