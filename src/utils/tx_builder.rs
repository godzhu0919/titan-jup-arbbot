#![allow(dead_code)]
use anyhow::{anyhow, Result};
use std::{
    collections::HashSet,
    str::FromStr,
    sync::{Arc, OnceLock},
};

use crate::jupiter::swap::SwapRequest;
use crate::jupiter::swap_instructions::{AccountMeta, Instruction, SwapInstructionsResponse};
use crate::utils::flashBorrow::{build_flash_borrow, build_flash_repay, TokenType};
use crate::utils::sol_tools::{
    get_address, get_cached_blockhash_with_slot, get_pubkey, get_rpc_client, global_wallet_ref,
    SignedSwapResult,
};
use base64::{engine::general_purpose, Engine as _};
use dashmap::DashMap;
use once_cell::sync::Lazy;
use rand::Rng;
use solana_rpc_client::rpc_client::RpcClient;
use solana_rpc_client_api::config::RpcSimulateTransactionConfig;
use solana_rpc_client_api::response::RpcSimulateTransactionResult;
use solana_sdk::compute_budget::ComputeBudgetInstruction;
use solana_sdk::{
    account::Account,
    address_lookup_table::{state::AddressLookupTable, AddressLookupTableAccount},
    commitment_config::CommitmentConfig,
    hash::Hash,
    instruction::{AccountMeta as SolAccountMeta, Instruction as SolInstruction},
    message::{v0::Message as MessageV0, VersionedMessage},
    pubkey::Pubkey,
    signature::Signature,
    signer::Signer,
    system_instruction::transfer,
    transaction::VersionedTransaction,
};
use tracing::warn;

const MAX_TX_BYTES: usize = 1232;
const DEFAULT_MAX_ACCOUNT_LOCKS: usize = 64;
const DEFAULT_CROSS_COMPUTE_UNIT_LIMIT: u32 = 250_000;
const PROBE_CROSS_COMPUTE_UNIT_LIMIT: u32 = 1_400_000;
const DEFAULT_CROSS_TITAN_CU_UNITS: u32 = 105_000;
const DEFAULT_CROSS_JUPITER_BASE_CU_UNITS: u32 = 65_000;
const DEFAULT_CROSS_JUPITER_ACCOUNT_CU_UNITS: u32 = 1_500;
const DEFAULT_CROSS_JUPITER_EXTRA_INSTRUCTION_CU_UNITS: u32 = 8_000;
const DEFAULT_CROSS_JUPITER_SATURATED_CU_LIMIT: u32 = 1_300_000;
const DEFAULT_CROSS_CU_ESTIMATE_BUFFER_BPS: u32 = 800;
const DEFAULT_CROSS_CU_ESTIMATE_BUFFER_UNITS: u32 = 15_000;
const DEFAULT_CROSS_CU_BUFFER_BPS: u32 = 2_000;
const DEFAULT_CROSS_CU_BUFFER_UNITS: u32 = 20_000;
const DEFAULT_CROSS_CU_MIN_LIMIT: u32 = 220_000;
const DEFAULT_LOADED_ACCOUNTS_DATA_SIZE_LIMIT: u32 = 16_000_000;
const JITO_TIP_PROGRAM_ID: &str = "J1to1yufRnoWn81KYg1XkTWzmKjnYSnmE2VY8DGUJ9Qv";
const JUPITER_PROGRAM_ID: &str = "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4";
const TITAN_ROUTER_PROGRAM_ID: &str = "T1TANpTeScyeqVzzgNViGDNrkQ6qHz9KrSBS4aNXvGT";

pub const JITO_DONT_FRONT_PUBKEY: &str = "jitodontfrontrunfrfku3cGWtpWh2XhpCZ8Vqu36q1";

#[allow(dead_code)]
pub static JITO_DONTFRONT_ACCOUNT: Lazy<Arc<AccountMeta>> = Lazy::new(|| {
    Arc::new(AccountMeta {
        pubkey: JITO_DONT_FRONT_PUBKEY.to_string(),
        is_signer: false,
        is_writable: false,
    })
});

pub static JITO_DONT_FRONT_META: Lazy<AccountMeta> = Lazy::new(|| AccountMeta {
    pubkey: JITO_DONT_FRONT_PUBKEY.to_string(),
    is_signer: false,
    is_writable: false,
});

/// 全局只初始化一次
static PUBKEYS: Lazy<Vec<Pubkey>> = Lazy::new(|| {
    [
        "96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5",
        "HFqU5x63VTqvQss8hp11i4wVV8bD44PvwucfZ2bU7gRe",
        "Cw8CFyM9FkoMi7K7Crf6HNQqf4uEMzpKw6QNghXLvLkY",
        "ADaUMid9yfUytqMBgopwjb2DTLSokTSzL1zt6iGPaS49",
        "DfXygSm4jCyNCybVYYK6DwvWqjKee8pbDmJGcLWNDXjh",
        "ADuUkR4vqLUMWXxW9gh6D6L8pMSawimctcNZ5pGwDcEt",
        "DttWaMuVvTiduZRnguLF7jNxTgiMBZ1hyAumKUiL2KRL",
        "3AVi9Tg9Uo68tJfuvoKvqKNWKkC5wPdSSdeBnizKZ6jT",
    ]
    .into_iter()
    .map(|s| Pubkey::from_str(s).expect("invalid pubkey"))
    .collect()
});

/// 随机返回一个 Pubkey 的**借用**
pub fn random_pubkey() -> &'static Pubkey {
    if !env_bool("TITAN_DISABLE_BUILTIN_ROUTES") && !env_bool("JITO_RANDOM_TIP_ACCOUNT") {
        return &PUBKEYS[1];
    }
    let mut rng = rand::rng();
    let idx = rng.random_range(0..PUBKEYS.len());
    &PUBKEYS[idx]
}

/// ========================
/// ALT 缓存（pub）
/// ========================
pub struct AltCache {
    map: DashMap<Pubkey, (AddressLookupTableAccount, u64)>,
    max_staleness_slots: u64,
}

impl AltCache {
    /// max_staleness_slots：允许 ALT 缓存陈旧的 slot 数（ALT 变化少，可设大些）
    pub fn new(max_staleness_slots: u64) -> Self {
        Self {
            map: DashMap::new(),
            max_staleness_slots,
        }
    }
}

/// ========================
/// 全局缓存（并发安全）
/// ========================
static ALT_CACHE: OnceLock<AltCache> = OnceLock::new();
static PUBKEY_CACHE: OnceLock<DashMap<String, Pubkey>> = OnceLock::new();

fn alt_cache() -> &'static AltCache {
    ALT_CACHE.get_or_init(|| AltCache::new(10_000))
}

fn pubkey_cache() -> &'static DashMap<String, Pubkey> {
    PUBKEY_CACHE.get_or_init(DashMap::new)
}

#[derive(Debug, Clone)]
pub struct PreparedInstructionSet {
    pub instructions: Vec<Instruction>,
    pub address_lookup_table_addresses: Vec<String>,
}

/// ========================
/// 对外主入口（pub）
/// ========================
/// 从 SwapInstructionsResponse 构建 v0 交易（多线程安全）直接调用即可）
///
/// 返回：
/// - 已签名交易信息（base64 + signatures）
pub fn build_swap_tx_from_response(
    resp: &mut SwapInstructionsResponse,
    tx_buf: &mut Vec<u8>,
    b64_buf: &mut String,
    jito_tip_lamports: Option<u64>,
    swap_req: &SwapRequest,
) -> Result<Option<SignedSwapResult>> {
    if jito_tip_lamports.unwrap_or(0) > 0
        && !resp
            .swap_instruction
            .accounts
            .iter()
            .any(|a| a.pubkey == JITO_DONTFRONT_ACCOUNT.pubkey)
    {
        resp.swap_instruction
            .accounts
            .push((**JITO_DONTFRONT_ACCOUNT).clone());
    }
    resp.swap_instruction.accounts[3].pubkey = get_address().to_string();

    // 1) RPC / 钱包
    let rpc: Arc<RpcClient> = get_rpc_client()?;
    let payer = global_wallet_ref();

    // 2) 直接使用固定CU构建，跳过模拟环节（大幅提速）
    // 闪电贷套利对时间敏感，牺牲少量精确度换取速度
    let estimated_cu = resp
        .compute_budget_instructions
        .first()
        .and_then(|ix| {
            let decoded = general_purpose::STANDARD.decode(&ix.data).ok()?;
            if decoded.len() == 5 && decoded[0] == 0x02 {
                Some(u32::from_le_bytes([
                    decoded[1], decoded[2], decoded[3], decoded[4],
                ]))
            } else {
                None
            }
        })
        .unwrap_or(300000);

    // 闪电贷额外CU + 20%安全缓冲
    let final_cu = ((estimated_cu) as f64 * 1.2) as u32;
    let final_cu = final_cu.min(1_400_000);

    let instructions = build_instructions_with_cu(resp, jito_tip_lamports, swap_req, final_cu)?;

    // 3) blockhash/slot（全局刷新）
    let (blockhash, current_slot) = get_cached_blockhash_with_slot()?;

    // 4) ALT（缓存，多线程安全）
    let alts = {
        let alt_keys = parse_alt_pubkeys(&resp.address_lookup_table_addresses)?;
        fetch_alts_with_cache(&rpc, alt_cache(), &alt_keys, current_slot)?
    };

    // 5) 一次性构建最终交易
    let final_tx: VersionedTransaction =
        build_v0_tx(payer, instructions, blockhash, alts, swap_req)?;

    // 6) 序列化
    tx_buf.clear();
    bincode::serialize_into(&mut *tx_buf, &final_tx)?;

    // ✅ 关键校验：必须小于 1232
    if tx_buf.len() >= MAX_TX_BYTES {
        tracing::warn!("TX TOO LARGE!");
        return Ok(None);
    }

    let signature = final_tx
        .signatures
        .first()
        .map(|sig| sig.to_string())
        .ok_or_else(|| anyhow::anyhow!("交易签名为空"))?;
    b64_buf.clear();
    general_purpose::STANDARD.encode_string(tx_buf, b64_buf);
    let mut tx_base64 = String::with_capacity(b64_buf.capacity());
    std::mem::swap(&mut tx_base64, b64_buf);

    Ok(Some(SignedSwapResult {
        signatures: signature,
        signed_tx_base64s: Arc::new(vec![tx_base64]),
    }))
}

/// 模拟交易获取真实 CU 消耗
fn simulate_transaction_get_cu(rpc: &RpcClient, tx: &VersionedTransaction) -> Option<u32> {
    let config = RpcSimulateTransactionConfig {
        sig_verify: false,
        replace_recent_blockhash: true,
        commitment: Some(CommitmentConfig::processed()),
        ..Default::default()
    };

    match rpc.simulate_transaction_with_config(tx, config) {
        Ok(result) => {
            if let Some(err) = &result.value.err {
                tracing::warn!("模拟交易返回错误: {:?}", err);
                return None;
            }
            if let Some(units_consumed) = result.value.units_consumed {
                Some(units_consumed as u32)
            } else {
                tracing::warn!("模拟结果中没有 units_consumed");
                None
            }
        }
        Err(err) => {
            tracing::warn!("模拟交易失败: {:?}", err);
            None
        }
    }
}

/// 使用指定 CU 构建指令
fn build_instructions_with_cu(
    resp: &SwapInstructionsResponse,
    jito_tip_lamports: Option<u64>,
    _swap_req: &SwapRequest,
    cu_limit: u32,
) -> Result<Vec<SolInstruction>> {
    let mut out = Vec::new();

    // ComputeBudget instructions should be placed before swap/setup work.
    let mut cu_limit_ix = ComputeBudgetInstruction::set_compute_unit_limit(cu_limit);
    attach_jito_dont_front_account(&mut cu_limit_ix, jito_tip_lamports)?;
    out.push(cu_limit_ix);
    if let Some(bytes) = cross_loaded_accounts_data_size_limit() {
        out.push(ComputeBudgetInstruction::set_loaded_accounts_data_size_limit(bytes));
    }

    if let Some(lamports) = jito_tip_lamports {
        if lamports > 0 {
            out.push(transfer(&get_pubkey(), random_pubkey(), lamports));
        }
    }

    for ix in &resp.setup_instructions {
        out.push(to_sol_instruction(ix)?);
    }

    if let Some(ix) = &resp.token_ledger_instruction {
        out.push(to_sol_instruction(ix)?);
    }

    // 计算借款指令的索引
    // let borrow_instruction_index = (if jito_tip_lamports.unwrap_or(0) > 0 { 1 } else { 0 }) + resp.setup_instructions.len();

    // let user_wallet = get_pubkey();
    // // 从 swap_req.quote_response 中获取 in_amount 作为借款金额
    // let borrow_amount = swap_req
    //     .quote_response
    //     .as_ref()
    //     .and_then(|q| q.in_amount.parse::<u64>().ok())
    //     .unwrap_or(100000000); // 如果解析失败，使用默认值

    //  let flash_borrow_ix = build_flash_borrow(&user_wallet, TokenType::USDC, borrow_amount);
    //  out.push(flash_borrow_ix);

    out.push(to_sol_instruction(&resp.swap_instruction)?);

    if let Some(ix) = &resp.cleanup_instruction {
        out.push(to_sol_instruction(ix)?);
    }

    for ix in &resp.other_instructions {
        out.push(to_sol_instruction(ix)?);
    }

    // 添加闪电贷还款指令
    // let flash_repay_ix = build_flash_repay(&user_wallet, TokenType::USDC, borrow_amount, borrow_instruction_index as u8);
    // out.push(flash_repay_ix);

    Ok(out)
}

/// 从 SwapInstructionsResponse 数组构建 v0 交易（仅取 swap_instruction）
///
/// 规则：
/// - 仅取前两个 response 的 swap_instruction，顺序不变
/// - 合并两个 response 的 ALT 地址（去重）
pub fn build_swap_tx_from_responses(
    resps: &[SwapInstructionsResponse],
    tx_buf: &mut Vec<u8>,
    b64_buf: &mut String,
    jito_tip_lamports: Option<u64>,
    swap_req: &SwapRequest,
) -> Result<Option<SignedSwapResult>> {
    if resps.len() < 2 {
        anyhow::bail!("SwapInstructionsResponse 数量不足 2");
    }

    let rpc: Arc<RpcClient> = get_rpc_client()?;
    let payer = global_wallet_ref();

    let mut instructions = Vec::with_capacity(
        2 + if jito_tip_lamports.unwrap_or(0) > 0 {
            1
        } else {
            0
        },
    );
    instructions.push(to_sol_instruction(&resps[0].swap_instruction)?);
    instructions.push(to_sol_instruction(&resps[1].swap_instruction)?);
    if let Some(lamports) = jito_tip_lamports {
        if lamports > 0 {
            instructions.push(transfer(&get_pubkey(), random_pubkey(), lamports));
        }
    }

    let (blockhash, current_slot) = get_cached_blockhash_with_slot()?;
    let alt_keys = merge_alt_pubkeys(
        &resps[0].address_lookup_table_addresses,
        &resps[1].address_lookup_table_addresses,
    )?;
    let alts = fetch_alts_with_cache(&rpc, alt_cache(), &alt_keys, current_slot)?;

    let tx = build_v0_tx(payer, instructions, blockhash, alts, swap_req)?;

    tx_buf.clear();
    bincode::serialize_into(&mut *tx_buf, &tx)?;
    // ✅ 关键校验：必须小于 1232
    if tx_buf.len() >= MAX_TX_BYTES {
        tracing::warn!("TX TOO LARGE!");
        return Ok(None);
    }

    let signature = tx
        .signatures
        .first()
        .map(|sig| sig.to_string())
        .ok_or_else(|| anyhow::anyhow!("交易签名为空"))?;
    b64_buf.clear();
    general_purpose::STANDARD.encode_string(tx_buf, b64_buf);
    let mut tx_base64 = String::with_capacity(b64_buf.capacity());
    std::mem::swap(&mut tx_base64, b64_buf);

    Ok(Some(SignedSwapResult {
        signatures: signature,
        signed_tx_base64s: Arc::new(vec![tx_base64]),
    }))
}

pub fn build_swap_tx_from_instruction_sets(
    instruction_sets: &[PreparedInstructionSet],
    tx_buf: &mut Vec<u8>,
    b64_buf: &mut String,
    jito_tip_lamports: Option<u64>,
    swap_req: &SwapRequest,
) -> Result<Option<SignedSwapResult>> {
    if instruction_sets.is_empty() {
        return Err(anyhow!("instruction_sets 不能为空"));
    }

    let rpc: Arc<RpcClient> = get_rpc_client()?;
    let payer = global_wallet_ref();
    let (blockhash, current_slot) = get_cached_blockhash_with_slot()?;

    let mut merged_alt_addresses = Vec::new();
    let mut seen_alt_addresses = HashSet::new();
    let mut extra_compute_instructions = Vec::new();
    let mut seen_extra_compute = HashSet::new();
    let mut all_non_compute = Vec::new();
    let mut compute_limit_sum: u32 = 0;
    let mut compute_limit_count: u32 = 0;
    let mut has_titan_instruction = false;
    let mut max_jupiter_account_count: u32 = 0;
    let mut jupiter_instruction_count: u32 = 0;
    for set in instruction_sets {
        for alt in &set.address_lookup_table_addresses {
            if seen_alt_addresses.insert(alt.clone()) {
                merged_alt_addresses.push(alt.clone());
            }
        }

        for ix in &set.instructions {
            if is_compute_budget_instruction(ix) {
                let limit = parse_compute_unit_limit(ix);
                let loaded_accounts_data_size_limit = parse_loaded_accounts_data_size_limit(ix);
                if let Some(limit) = limit {
                    compute_limit_sum = compute_limit_sum.saturating_add(limit);
                    compute_limit_count = compute_limit_count.saturating_add(1);
                }
                if limit.is_none()
                    && parse_compute_unit_price(ix).is_none()
                    && loaded_accounts_data_size_limit.is_none()
                {
                    let key = (ix.program_id.clone(), ix.data.clone());
                    if seen_extra_compute.insert(key) {
                        extra_compute_instructions.push(to_sol_instruction(ix)?);
                    }
                }
                continue;
            }
            if ix.program_id == TITAN_ROUTER_PROGRAM_ID {
                has_titan_instruction = true;
            }
            if ix.program_id == JUPITER_PROGRAM_ID {
                jupiter_instruction_count = jupiter_instruction_count.saturating_add(1);
                max_jupiter_account_count = max_jupiter_account_count.max(ix.accounts.len() as u32);
            }
            all_non_compute.push(to_sol_instruction(ix)?);
        }
    }

    let loaded_accounts_data_size_limit = cross_loaded_accounts_data_size_limit();
    let tip_instruction = jito_tip_lamports
        .filter(|lamports| *lamports > 0)
        .map(|lamports| transfer(&get_pubkey(), random_pubkey(), lamports));

    let alt_keys = parse_alt_pubkeys(&merged_alt_addresses)?;
    let alts = fetch_alts_with_cache(&rpc, alt_cache(), &alt_keys, current_slot)?;

    let mut derived_limit = cross_static_compute_unit_limit(
        compute_limit_sum,
        compute_limit_count,
        has_titan_instruction,
        max_jupiter_account_count,
        jupiter_instruction_count,
    );
    if cross_dynamic_cu_enabled() {
        let probe_instructions = build_cross_final_instructions(
            &all_non_compute,
            &extra_compute_instructions,
            tip_instruction.as_ref(),
            jito_tip_lamports,
            cross_probe_compute_unit_limit(),
            loaded_accounts_data_size_limit,
        )?;
        match build_v0_tx(payer, probe_instructions, blockhash, alts.clone(), swap_req) {
            Ok(probe_tx) => {
                if let Some(actual_cu) = simulate_transaction_get_cu(&rpc, &probe_tx) {
                    derived_limit = cross_compute_unit_limit_from_actual(actual_cu);
                }
            }
            Err(err) => {
                tracing::warn!("动态CU probe交易构建失败: {:?}", err);
            }
        }
    }

    let final_instructions = build_cross_final_instructions(
        &all_non_compute,
        &extra_compute_instructions,
        tip_instruction.as_ref(),
        jito_tip_lamports,
        derived_limit,
        loaded_accounts_data_size_limit,
    )?;
    let tx = build_v0_tx(payer, final_instructions, blockhash, alts, swap_req)?;

    serialize_signed_tx(&tx, tx_buf, b64_buf)
}

fn build_cross_final_instructions(
    all_non_compute: &[SolInstruction],
    extra_compute_instructions: &[SolInstruction],
    tip_instruction: Option<&SolInstruction>,
    jito_tip_lamports: Option<u64>,
    cu_limit: u32,
    loaded_accounts_data_size_limit: Option<u32>,
) -> Result<Vec<SolInstruction>> {
    let mut final_instructions = Vec::with_capacity(
        all_non_compute.len()
            + extra_compute_instructions.len()
            + 1
            + usize::from(loaded_accounts_data_size_limit.is_some())
            + usize::from(tip_instruction.is_some()),
    );
    let mut cu_limit_ix = ComputeBudgetInstruction::set_compute_unit_limit(cu_limit);
    attach_jito_dont_front_account(&mut cu_limit_ix, jito_tip_lamports)?;
    final_instructions.push(cu_limit_ix);
    if let Some(micro_lamports) = cross_builtin_compute_unit_price() {
        final_instructions.push(ComputeBudgetInstruction::set_compute_unit_price(
            micro_lamports,
        ));
    } else if let Some(bytes) = loaded_accounts_data_size_limit {
        final_instructions
            .push(ComputeBudgetInstruction::set_loaded_accounts_data_size_limit(bytes));
    }
    final_instructions.extend(extra_compute_instructions.iter().cloned());
    final_instructions.extend(all_non_compute.iter().cloned());
    if let Some(ix) = tip_instruction {
        final_instructions.push(ix.clone());
    }
    Ok(final_instructions)
}

pub fn simulate_signed_transactions_base64(
    txs_base64: &[String],
) -> Result<Vec<RpcSimulateTransactionResult>> {
    let rpc: Arc<RpcClient> = get_rpc_client()?;
    let include_inner_instructions =
        std::env::var("SIM_INNER_INSTRUCTIONS")
            .ok()
            .is_some_and(|value| {
                matches!(
                    value.to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            });
    let config = RpcSimulateTransactionConfig {
        sig_verify: false,
        inner_instructions: include_inner_instructions,
        replace_recent_blockhash: true,
        commitment: Some(CommitmentConfig::processed()),
        ..Default::default()
    };

    let mut results = Vec::with_capacity(txs_base64.len());
    let mut tx_buf = Vec::with_capacity(MAX_TX_BYTES);
    for tx_base64 in txs_base64 {
        tx_buf.clear();
        general_purpose::STANDARD
            .decode_vec(tx_base64, &mut tx_buf)
            .map_err(|err| anyhow!("base64 解码失败: {err}"))?;
        let tx: VersionedTransaction = bincode::deserialize(tx_buf.as_slice())
            .map_err(|err| anyhow!("交易反序列化失败: {err}"))?;
        let result = rpc
            .simulate_transaction_with_config(&tx, config.clone())
            .map_err(|err| anyhow!("模拟交易失败: {err}"))?;
        if let Some(err) = &result.value.err {
            let log_tail = std::env::var("SIM_LOG_TAIL")
                .ok()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(80);
            let logs = result
                .value
                .logs
                .as_ref()
                .map(|logs| {
                    logs.iter()
                        .rev()
                        .take(log_tail)
                        .cloned()
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .unwrap_or_else(|| "<no logs>".to_string());
            let inner_instructions = if include_inner_instructions {
                format!("; inner_instructions={:?}", result.value.inner_instructions)
            } else {
                String::new()
            };
            return Err(anyhow!(
                "simulate 返回错误: {err:?}; logs={logs}{inner_instructions}"
            ));
        }
        results.push(result.value);
    }

    Ok(results)
}

/// 为 /swap 返回的 base64 未签名交易签名（复用缓冲区）
/// - 若交易大小超过 Solana 上限则返回 None
pub fn sign_swap_transaction(
    swap_tx_base64: &str,
    tx_buf: &mut Vec<u8>,
    b64_buf: &mut String,
) -> Result<Option<SignedSwapResult>> {
    tx_buf.clear();
    general_purpose::STANDARD
        .decode_vec(swap_tx_base64, tx_buf)
        .map_err(|err| anyhow::anyhow!("base64 解码失败: {err}"))?;
    if tx_buf.len() > MAX_TX_BYTES {
        return Ok(None);
    }

    let keypair = global_wallet_ref();

    let mut tx: VersionedTransaction = bincode::deserialize(tx_buf.as_slice())
        .map_err(|err| anyhow::anyhow!("交易反序列化失败: {err}"))?;
    let message_data = tx.message.serialize();
    let signature = keypair.sign_message(&message_data);

    let required = tx.message.header().num_required_signatures as usize;
    if tx.signatures.len() != required {
        tx.signatures.resize(required, Signature::default());
    }

    let signer_pubkey = keypair.pubkey();
    let signer_index = tx
        .message
        .static_account_keys()
        .get(0..required)
        .ok_or_else(|| anyhow::anyhow!("签名账户数量不足"))?
        .iter()
        .position(|key| key == &signer_pubkey)
        .ok_or_else(|| anyhow::anyhow!("签名账户不在必需签名列表中"))?;
    tx.signatures[signer_index] = signature;

    tx_buf.clear();

    bincode::serialize_into(&mut *tx_buf, &tx)
        .map_err(|err| anyhow::anyhow!("交易序列化失败: {err}"))?;
    if tx_buf.len() > MAX_TX_BYTES {
        return Ok(None);
    }
    b64_buf.clear();
    general_purpose::STANDARD.encode_string(tx_buf, b64_buf);
    let mut signed_tx_base64 = String::with_capacity(b64_buf.capacity());
    std::mem::swap(&mut signed_tx_base64, b64_buf);

    Ok(Some(SignedSwapResult {
        signatures: signature.to_string(),
        signed_tx_base64s: Arc::new(vec![signed_tx_base64]),
    }))
}

/// 构建独立的 Jito tip 交易，用于 bundle 中的第一笔交易
pub fn build_tip_transfer_tx(
    tx_buf: &mut Vec<u8>,
    b64_buf: &mut String,
    lamports: u64,
) -> Result<Option<SignedSwapResult>> {
    if lamports == 0 {
        return Ok(None);
    }

    let payer = global_wallet_ref();
    let (blockhash, _) = get_cached_blockhash_with_slot()?;
    let instructions = vec![transfer(&get_pubkey(), random_pubkey(), lamports)];
    let swap_req = SwapRequest::default();
    let tx = build_v0_tx(payer, instructions, blockhash, Vec::new(), &swap_req)?;

    tx_buf.clear();
    bincode::serialize_into(&mut *tx_buf, &tx)?;
    if tx_buf.len() >= MAX_TX_BYTES {
        tracing::warn!("TIP TX TOO LARGE!");
        return Ok(None);
    }

    let signature = tx
        .signatures
        .first()
        .map(|sig| sig.to_string())
        .ok_or_else(|| anyhow::anyhow!("tip 交易签名为空"))?;

    b64_buf.clear();
    general_purpose::STANDARD.encode_string(tx_buf, b64_buf);
    let mut tx_base64 = String::with_capacity(b64_buf.capacity());
    std::mem::swap(&mut tx_base64, b64_buf);

    Ok(Some(SignedSwapResult {
        signatures: signature,
        signed_tx_base64s: Arc::new(vec![tx_base64]),
    }))
}

fn serialize_signed_tx(
    tx: &VersionedTransaction,
    tx_buf: &mut Vec<u8>,
    b64_buf: &mut String,
) -> Result<Option<SignedSwapResult>> {
    let account_locks = versioned_account_key_count(&tx.message);
    let max_account_locks = max_account_locks();
    if account_locks > max_account_locks {
        tracing::warn!(
            "TX TOO MANY ACCOUNT LOCKS: account_locks={} max={}",
            account_locks,
            max_account_locks
        );
        return Ok(None);
    }

    tx_buf.clear();
    bincode::serialize_into(&mut *tx_buf, tx)?;
    if tx_buf.len() >= MAX_TX_BYTES {
        tracing::warn!("TX TOO LARGE!");
        return Ok(None);
    }

    let signature = tx
        .signatures
        .first()
        .map(|sig| sig.to_string())
        .ok_or_else(|| anyhow!("交易签名为空"))?;
    b64_buf.clear();
    general_purpose::STANDARD.encode_string(tx_buf, b64_buf);
    let mut tx_base64 = String::with_capacity(b64_buf.capacity());
    std::mem::swap(&mut tx_base64, b64_buf);

    Ok(Some(SignedSwapResult {
        signatures: signature,
        signed_tx_base64s: Arc::new(vec![tx_base64]),
    }))
}

fn max_account_locks() -> usize {
    std::env::var("JITO_MAX_ACCOUNT_LOCKS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_ACCOUNT_LOCKS)
}

fn versioned_account_key_count(message: &VersionedMessage) -> usize {
    match message {
        VersionedMessage::Legacy(message) => message.account_keys.len(),
        VersionedMessage::V0(message) => {
            message.account_keys.len()
                + message
                    .address_table_lookups
                    .iter()
                    .map(|lookup| lookup.writable_indexes.len() + lookup.readonly_indexes.len())
                    .sum::<usize>()
        }
    }
}

/// ========================
/// 私有：指令转换与组装（减少分配）
/// ========================
#[inline]
fn parse_pubkey(s: &str) -> Result<Pubkey> {
    if let Some(pk) = pubkey_cache().get(s) {
        return Ok(*pk);
    }

    let pk = s.parse::<Pubkey>()?;
    pubkey_cache().entry(s.to_string()).or_insert(pk);
    Ok(pk)
}

/// 将你的 AccountMeta 转为 Solana AccountMeta
#[inline]
fn to_sol_account_meta(a: &AccountMeta) -> Result<SolAccountMeta> {
    Ok(SolAccountMeta {
        pubkey: parse_pubkey(&a.pubkey)?,
        is_signer: a.is_signer,
        is_writable: a.is_writable,
    })
}

/// 将你的 Instruction 转为 Solana Instruction
fn to_sol_instruction(ix: &Instruction) -> Result<SolInstruction> {
    let program_id = parse_pubkey(&ix.program_id)?;

    // 预分配 accounts vec，避免扩容
    let mut accounts = Vec::with_capacity(ix.accounts.len() + 1);
    for a in &ix.accounts {
        if a.pubkey == JITO_TIP_PROGRAM_ID {
            continue;
        }
        accounts.push(to_sol_account_meta(a)?);
    }

    // base64 -> Vec<u8>
    let data = general_purpose::STANDARD.decode(&ix.data)?;

    Ok(SolInstruction {
        program_id,
        accounts,
        data,
    })
}

fn is_compute_budget_instruction(ix: &Instruction) -> bool {
    ix.program_id == "ComputeBudget111111111111111111111111111111"
}

fn attach_jito_dont_front_account(
    ix: &mut SolInstruction,
    jito_tip_lamports: Option<u64>,
) -> Result<()> {
    if jito_tip_lamports.unwrap_or(0) == 0 || env_bool("JITO_DISABLE_DONT_FRONT") {
        return Ok(());
    }

    let pubkey = parse_pubkey(JITO_DONT_FRONT_PUBKEY)?;
    if !ix.accounts.iter().any(|meta| meta.pubkey == pubkey) {
        ix.accounts
            .push(SolAccountMeta::new_readonly(pubkey, false));
    }
    Ok(())
}

fn env_bool(key: &str) -> bool {
    std::env::var(key).ok().is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn env_false(key: &str) -> bool {
    std::env::var(key).ok().is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
    })
}

fn env_u32(key: &str) -> Option<u32> {
    std::env::var(key)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
}

fn env_u64(key: &str) -> Option<u64> {
    std::env::var(key)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
}

fn builtin_static_routes_enabled() -> bool {
    !env_bool("TITAN_DISABLE_BUILTIN_ROUTES")
}

fn cross_forced_compute_unit_limit() -> Option<u32> {
    env_u32("CROSS_CU_LIMIT")
        .or_else(|| env_u32("CROSS_COMPUTE_UNIT_LIMIT"))
        .map(|value| value.clamp(200_000, 1_400_000))
}

fn cross_static_compute_unit_limit(
    compute_limit_sum: u32,
    compute_limit_count: u32,
    has_titan_instruction: bool,
    max_jupiter_account_count: u32,
    jupiter_instruction_count: u32,
) -> u32 {
    if let Some(limit) = cross_forced_compute_unit_limit() {
        return limit;
    }

    let saturated_jupiter_limit = compute_limit_sum >= cross_jupiter_saturated_compute_unit_limit();
    let mut estimated_cu = if compute_limit_sum > 0 && !saturated_jupiter_limit {
        compute_limit_sum
    } else {
        cross_jupiter_compute_unit_estimate(max_jupiter_account_count, jupiter_instruction_count)
    };

    if has_titan_instruction && (compute_limit_count <= 1 || saturated_jupiter_limit) {
        estimated_cu = estimated_cu.saturating_add(cross_titan_compute_unit_estimate());
    }

    if estimated_cu == 0 {
        return DEFAULT_CROSS_COMPUTE_UNIT_LIMIT;
    }

    cross_compute_unit_limit_from_estimate(estimated_cu)
}

fn cross_dynamic_cu_enabled() -> bool {
    false
}

fn cross_probe_compute_unit_limit() -> u32 {
    env_u32("CROSS_CU_PROBE_LIMIT")
        .unwrap_or(PROBE_CROSS_COMPUTE_UNIT_LIMIT)
        .clamp(200_000, 1_400_000)
}

fn cross_compute_unit_limit_from_actual(actual_cu: u32) -> u32 {
    let buffer_bps = env_u32("CROSS_CU_BUFFER_BPS").unwrap_or(DEFAULT_CROSS_CU_BUFFER_BPS);
    let buffer_units = env_u32("CROSS_CU_BUFFER_UNITS").unwrap_or(DEFAULT_CROSS_CU_BUFFER_UNITS);
    let min_limit = env_u32("CROSS_CU_MIN_LIMIT").unwrap_or(DEFAULT_CROSS_CU_MIN_LIMIT);

    let buffered = (actual_cu as u64)
        .saturating_mul(10_000u64.saturating_add(buffer_bps as u64))
        .saturating_add(9_999)
        / 10_000
        + buffer_units as u64;

    buffered.clamp(min_limit as u64, 1_400_000) as u32
}

fn cross_compute_unit_limit_from_estimate(estimated_cu: u32) -> u32 {
    let buffer_bps =
        env_u32("CROSS_CU_ESTIMATE_BUFFER_BPS").unwrap_or(DEFAULT_CROSS_CU_ESTIMATE_BUFFER_BPS);
    let buffer_units =
        env_u32("CROSS_CU_ESTIMATE_BUFFER_UNITS").unwrap_or(DEFAULT_CROSS_CU_ESTIMATE_BUFFER_UNITS);
    let min_limit = env_u32("CROSS_CU_MIN_LIMIT").unwrap_or(DEFAULT_CROSS_CU_MIN_LIMIT);

    let buffered = (estimated_cu as u64)
        .saturating_mul(10_000u64.saturating_add(buffer_bps as u64))
        .saturating_add(9_999)
        / 10_000
        + buffer_units as u64;

    buffered.clamp(min_limit as u64, 1_400_000) as u32
}

fn cross_titan_compute_unit_estimate() -> u32 {
    env_u32("CROSS_TITAN_CU_UNITS").unwrap_or(DEFAULT_CROSS_TITAN_CU_UNITS)
}

fn cross_jupiter_saturated_compute_unit_limit() -> u32 {
    env_u32("CROSS_JUPITER_SATURATED_CU_LIMIT").unwrap_or(DEFAULT_CROSS_JUPITER_SATURATED_CU_LIMIT)
}

fn cross_jupiter_compute_unit_estimate(
    max_jupiter_account_count: u32,
    jupiter_instruction_count: u32,
) -> u32 {
    if max_jupiter_account_count == 0 {
        return 0;
    }

    let base =
        env_u32("CROSS_JUPITER_BASE_CU_UNITS").unwrap_or(DEFAULT_CROSS_JUPITER_BASE_CU_UNITS);
    let per_account =
        env_u32("CROSS_JUPITER_ACCOUNT_CU_UNITS").unwrap_or(DEFAULT_CROSS_JUPITER_ACCOUNT_CU_UNITS);
    let extra_instruction = env_u32("CROSS_JUPITER_EXTRA_INSTRUCTION_CU_UNITS")
        .unwrap_or(DEFAULT_CROSS_JUPITER_EXTRA_INSTRUCTION_CU_UNITS);
    let extra_instruction_count = jupiter_instruction_count.saturating_sub(1);

    base.saturating_add(max_jupiter_account_count.saturating_mul(per_account))
        .saturating_add(extra_instruction_count.saturating_mul(extra_instruction))
}

fn cross_loaded_accounts_data_size_limit() -> Option<u32> {
    if env_bool("CROSS_DISABLE_LOADED_ACCOUNTS_DATA_SIZE_LIMIT") {
        return None;
    }

    let value = env_u32("CROSS_LOADED_ACCOUNTS_DATA_SIZE_LIMIT")
        .unwrap_or(DEFAULT_LOADED_ACCOUNTS_DATA_SIZE_LIMIT);
    if value == 0 {
        None
    } else {
        Some(value)
    }
}

fn cross_builtin_compute_unit_price() -> Option<u64> {
    None
}

fn parse_compute_unit_limit(ix: &Instruction) -> Option<u32> {
    if !is_compute_budget_instruction(ix) {
        return None;
    }
    let decoded = general_purpose::STANDARD.decode(&ix.data).ok()?;
    if decoded.len() == 5 && decoded[0] == 0x02 {
        return Some(u32::from_le_bytes([
            decoded[1], decoded[2], decoded[3], decoded[4],
        ]));
    }
    None
}

fn parse_compute_unit_price(ix: &Instruction) -> Option<u64> {
    if !is_compute_budget_instruction(ix) {
        return None;
    }
    let decoded = general_purpose::STANDARD.decode(&ix.data).ok()?;
    if decoded.len() == 9 && decoded[0] == 0x03 {
        return Some(u64::from_le_bytes([
            decoded[1], decoded[2], decoded[3], decoded[4], decoded[5], decoded[6], decoded[7],
            decoded[8],
        ]));
    }
    None
}

fn parse_loaded_accounts_data_size_limit(ix: &Instruction) -> Option<u32> {
    if !is_compute_budget_instruction(ix) {
        return None;
    }
    let decoded = general_purpose::STANDARD.decode(&ix.data).ok()?;
    if decoded.len() == 5 && decoded[0] == 0x04 {
        return Some(u32::from_le_bytes([
            decoded[1], decoded[2], decoded[3], decoded[4],
        ]));
    }
    None
}

// 按百分比降低 ComputeUnit 上限（SetComputeUnitLimit 指令）
fn reduce_cu_instruction_by_percent(ix: &Instruction, percent: f64) -> Instruction {
    if !percent.is_finite() || percent <= 0.0 || percent > 100.0 {
        warn!("reduce_cu: invalid percent {}", percent);
        return ix.clone();
    }

    let decoded = match general_purpose::STANDARD.decode(&ix.data) {
        Ok(v) => v,
        Err(_) => {
            warn!("reduce_cu: base64 decode failed");
            return ix.clone();
        }
    };

    if decoded.len() != 5 || decoded[0] != 0x02 {
        warn!("reduce_cu: not SetComputeUnitLimit");
        return ix.clone();
    }

    let cu = u32::from_le_bytes([decoded[1], decoded[2], decoded[3], decoded[4]]);
    let new_cu = ((cu as f64) * (1.0 - percent / 100.0)).floor() as u32;

    let mut out = [0u8; 5];
    out[0] = 0x02;
    out[1..5].copy_from_slice(&new_cu.max(1).to_le_bytes());

    Instruction {
        program_id: ix.program_id.clone(),
        accounts: ix.accounts.clone(),
        data: general_purpose::STANDARD.encode(out),
    }
}

/// 构造最终指令顺序：
/// compute_budget -> setup -> token_ledger? -> swap -> cleanup? -> other
///
/// 如果你需要把 other_instructions 当作“swap 前置”，
/// 只需把 “other push” 提到 swap 之前即可。
fn build_instructions_min_alloc(
    resp: &SwapInstructionsResponse,
    jito_tip_lamports: Option<u64>,
    swap_req: &SwapRequest,
) -> Result<Vec<SolInstruction>> {
    let total = resp.compute_budget_instructions.len()
        + resp.setup_instructions.len()
        + 1
        + resp
            .token_ledger_instruction
            .as_ref()
            .map(|_| 1)
            .unwrap_or(0)
        + resp.cleanup_instruction.as_ref().map(|_| 1).unwrap_or(0)
        + resp.other_instructions.len()
        + if jito_tip_lamports.unwrap_or(0) > 0 {
            1
        } else {
            0
        };
    // + 2; // 闪电贷借款和还款指令;

    let mut out = Vec::with_capacity(total);

    if let Some(lamports) = jito_tip_lamports {
        if lamports > 0 {
            out.push(transfer(&get_pubkey(), random_pubkey(), lamports));
        }
    }

    for ix in &resp.setup_instructions {
        out.push(to_sol_instruction(ix)?);
    }

    if let Some(ix) = &resp.token_ledger_instruction {
        out.push(to_sol_instruction(ix)?);
    }

    // 计算借款指令的索引
    let borrow_instruction_index = (if jito_tip_lamports.unwrap_or(0) > 0 {
        1
    } else {
        0
    }) + resp.setup_instructions.len();

    let user_wallet = get_pubkey();
    // 从 swap_req.quote_response 中获取 in_amount 作为借款金额
    let borrow_amount = swap_req
        .quote_response
        .as_ref()
        .and_then(|q| q.in_amount.parse::<u64>().ok())
        .unwrap_or(100000000); // 如果解析失败，使用默认值

    let flash_borrow_ix = build_flash_borrow(&user_wallet, TokenType::USDC, borrow_amount);
    out.push(flash_borrow_ix);

    out.push(to_sol_instruction(&resp.swap_instruction)?);

    if let Some(ix) = &resp.cleanup_instruction {
        out.push(to_sol_instruction(ix)?);
    }

    for ix in &resp.other_instructions {
        out.push(to_sol_instruction(ix)?);
    }

    // 添加闪电贷还款指令
    let flash_repay_ix = build_flash_repay(
        &user_wallet,
        TokenType::USDC,
        borrow_amount,
        borrow_instruction_index as u8,
    );
    out.push(flash_repay_ix);

    // if let Some(ix) = resp.compute_budget_instructions.first() {
    //     let new_ix = reduce_cu_instruction_by_percent(ix, 16.0);
    //     out.push(to_sol_instruction(&new_ix)?);
    // }

    let cu_limit_ix = ComputeBudgetInstruction::set_compute_unit_limit(650000);
    out.push(cu_limit_ix);

    Ok(out)
}

/// ========================
/// 私有：ALT 缓存（多线程安全由 DashMap 保证）
/// ========================
fn parse_alt_pubkeys(alts: &[String]) -> Result<Vec<Pubkey>> {
    let mut out = Vec::with_capacity(alts.len());
    for s in alts {
        out.push(parse_pubkey(s)?);
    }
    Ok(out)
}

fn merge_alt_pubkeys(a: &[String], b: &[String]) -> Result<Vec<Pubkey>> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let mut seen = HashSet::new();
    for s in a.iter().chain(b.iter()) {
        let pk = parse_pubkey(s)?;
        if seen.insert(pk) {
            out.push(pk);
        }
    }
    Ok(out)
}

fn fetch_alts_with_cache(
    rpc: &RpcClient,
    cache: &AltCache,
    keys: &[Pubkey],
    current_slot: u64,
) -> Result<Vec<AddressLookupTableAccount>> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::with_capacity(keys.len());
    let mut missing = Vec::new();

    // 先尝试缓存命中
    for k in keys {
        if let Some(entry) = cache.map.get(k) {
            let (alt, fetched_slot) = entry.value();
            if current_slot.saturating_sub(*fetched_slot) <= cache.max_staleness_slots {
                // compile v0 需要 owned，所以这里 clone
                out.push(alt.clone());
                continue;
            }
        }
        missing.push(*k);
    }

    // 全命中
    if missing.is_empty() {
        return Ok(out);
    }

    // 缺失项批量拉取
    let accounts: Vec<Option<Account>> = rpc.get_multiple_accounts(&missing)?;
    for (i, acc_opt) in accounts.into_iter().enumerate() {
        let Some(acc) = acc_opt else { continue };

        // 反序列化 ALT
        // 若你 solana-sdk 版本这里不兼容，把编译报错贴出来即可调整
        let table = AddressLookupTable::deserialize(&acc.data)
            .map_err(|_| anyhow::anyhow!("ALT 反序列化失败"))?;
        let alt = AddressLookupTableAccount {
            key: missing[i],
            addresses: table.addresses.to_vec(),
        };

        // 写回缓存
        cache.map.insert(missing[i], (alt.clone(), current_slot));
        out.push(alt);
    }

    Ok(out)
}

/// ========================
/// 私有：构建 v0 交易
/// ========================
fn build_v0_tx(
    payer: &dyn Signer,
    instructions: Vec<SolInstruction>,
    blockhash: Hash,
    alts: Vec<AddressLookupTableAccount>,
    _swap_req: &SwapRequest,
) -> Result<VersionedTransaction> {
    let msg_v0: MessageV0 =
        MessageV0::try_compile(&payer.pubkey(), &instructions, &alts, blockhash)?;
    Ok(VersionedTransaction::try_new(
        VersionedMessage::V0(msg_v0),
        &[payer],
    )?)
}

#[allow(dead_code)]
pub fn build_swap_instructions_example() -> SwapInstructionsResponse {
    use serde_json::{json, Value};

    let v: Value = json!({
        "otherInstructions": [],
        "computeBudgetInstructions": [
            {
                "programId": "ComputeBudget111111111111111111111111111111",
                "accounts": [],
                "data": "AjwPAwA="
            },
            {
                "programId": "ComputeBudget111111111111111111111111111111",
                "accounts": [],
                "data": "Ay2cBwAAAAAA"
            }
        ],
        "setupInstructions": [],
        "swapInstruction": {
            "programId": "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4",
            "accounts": [
                { "pubkey": "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", "isSigner": false, "isWritable": false },
                { "pubkey": "BWaQQwcdUVwZzEsiTRrzJ48F6woAB6rkBNzvBqMtC5cG", "isSigner": true,  "isWritable": false },
                { "pubkey": "3XonrCSua6xXbappxNFdCVG6eJhpjYeMB9guUh2HxAT3", "isSigner": false, "isWritable": true  },
                { "pubkey": "3XonrCSua6xXbappxNFdCVG6eJhpjYeMB9guUh2HxAT3", "isSigner": false, "isWritable": true  },
                { "pubkey": "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4", "isSigner": false, "isWritable": false },
                { "pubkey": "So11111111111111111111111111111111111111112", "isSigner": false, "isWritable": false },
                { "pubkey": "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4", "isSigner": false, "isWritable": false },
                { "pubkey": "D8cy77BBepLMngZx6ZukaTff5hCt1HrWyKk3Hnd9oitf", "isSigner": false, "isWritable": false },
                { "pubkey": "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4", "isSigner": false, "isWritable": false },
                { "pubkey": "9H6tua7jkLhdm3w8BvgpTn5LZNU7g4ZynDmCiNN3q6Rp", "isSigner": false, "isWritable": false },
                { "pubkey": "BWaQQwcdUVwZzEsiTRrzJ48F6woAB6rkBNzvBqMtC5cG", "isSigner": false, "isWritable": false },
                { "pubkey": "DB3sUCP2H4icbeKmK6yb6nUxU5ogbcRHtGuq7W2RoRwW", "isSigner": false, "isWritable": true  },
                { "pubkey": "8BrVfsvzb1DZqCactbYWoKSv24AfsLBuXJqzpzYCwznF", "isSigner": false, "isWritable": true  },
                { "pubkey": "HsQcHFFNUVTp3MWrXYbuZchBNd4Pwk8636bKzLvpfYNR", "isSigner": false, "isWritable": true  },
                { "pubkey": "3XonrCSua6xXbappxNFdCVG6eJhpjYeMB9guUh2HxAT3", "isSigner": false, "isWritable": true  },
                { "pubkey": "Gmp4GTsx6mMWVeKieontec5o6VS187yhaSn8znoAGJXh", "isSigner": false, "isWritable": true  },
                { "pubkey": "SysvarC1ock11111111111111111111111111111111", "isSigner": false, "isWritable": false },
                { "pubkey": "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", "isSigner": false, "isWritable": false },
                { "pubkey": "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", "isSigner": false, "isWritable": false },
                { "pubkey": "Sysvar1nstructions1111111111111111111111111", "isSigner": false, "isWritable": false },
                { "pubkey": "So11111111111111111111111111111111111111112", "isSigner": false, "isWritable": false },
                { "pubkey": "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", "isSigner": false, "isWritable": false },
                { "pubkey": "C9MyiRfc4bBse3QBZWQuCk5X8xa82BiGxFWccaRsE9P9", "isSigner": false, "isWritable": false },
                { "pubkey": "J1to1yufRnoWn81KYg1XkTWzmKjnYSnmE2VY8DGUJ9Qv", "isSigner": false, "isWritable": false },
                { "pubkey": "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4", "isSigner": false, "isWritable": false },
                { "pubkey": "AQU1FRd7papthgdrwPTTq5JacJh8YtwEXaBfKU3bTz45", "isSigner": false, "isWritable": false },
                { "pubkey": "Sysvar1nstructions1111111111111111111111111", "isSigner": false, "isWritable": false },
                { "pubkey": "BWaQQwcdUVwZzEsiTRrzJ48F6woAB6rkBNzvBqMtC5cG", "isSigner": false, "isWritable": false },
                { "pubkey": "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", "isSigner": false, "isWritable": false },
                { "pubkey": "3XonrCSua6xXbappxNFdCVG6eJhpjYeMB9guUh2HxAT3", "isSigner": false, "isWritable": true  },
                { "pubkey": "So11111111111111111111111111111111111111112", "isSigner": false, "isWritable": false },
                { "pubkey": "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", "isSigner": false, "isWritable": false },
                { "pubkey": "Gmp4GTsx6mMWVeKieontec5o6VS187yhaSn8znoAGJXh", "isSigner": false, "isWritable": true  },
                { "pubkey": "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", "isSigner": false, "isWritable": false },
                { "pubkey": "5AVyF6qJBi8GxVjh6nh4Ew1DiJZugPxz9m58a8v2osk2", "isSigner": false, "isWritable": false },
                { "pubkey": "CNC5TaeNQEoSPfQKZ7GgfM4R8WYAJRKRSHFCHkf2H7ko", "isSigner": false, "isWritable": true  },
                { "pubkey": "5bJj3swyVG1NaN7WLg9ByBoxzWfvwmA14zBsdm8SH7ea", "isSigner": false, "isWritable": false },
                { "pubkey": "8mZVRgrrDjbhGdb6TSfHbhwoB4FoGDfo6D231PM7GDfW", "isSigner": false, "isWritable": false },
                { "pubkey": "AwtZZUJsRGLje9c5wE9q7zMNjA9ZkEuxTk8awBza14kr", "isSigner": false, "isWritable": true  },
                { "pubkey": "ErA4DHLxtaiXfibQcV8UMYhjXYNgX3WGeU2iBEcuUZBt", "isSigner": false, "isWritable": true  },
                { "pubkey": "GtwzYxBQcPFNFQcYbdELuaKzb4DGJpGVU2ehLhzbffCw", "isSigner": false, "isWritable": true  },
                { "pubkey": "7ULN1YSsJ3tnC98PVko7qTS5iGzX73QY74vgMeHjwvkW", "isSigner": false, "isWritable": true  }
            ],
            "data": "5RfLl3rjrSoCAAAAdtJ6qV6m8s73AWQAAWBkAQBA9tMEAAAAALAN1AQAAAAAAAAA"
        },
        "cleanupInstruction": null,
        "addressLookupTableAddresses": [
            "FqeeFKhvn4d19iJA7G4qU9tcfjHNUkEo2rKsht5Btztm",
            "3dcxboYWsTe551HL8B3hvtqsPD4hbgpZTd1TkjWHWiof"
        ]
    });

    serde_json::from_value::<SwapInstructionsResponse>(v)
        .expect("Value -> SwapInstructionsResponse 反序列化失败")
}
