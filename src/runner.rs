#![allow(unused_imports)]

use anyhow::{anyhow, Result};
use base64::{engine::general_purpose, Engine as _};
use futures_util::stream::{FuturesUnordered, StreamExt};
use std::collections::{BTreeSet, HashMap};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration as StdDuration, Instant};
use tokio::sync::mpsc::{self, error::TrySendError, Sender};
use tokio::time::{sleep as tokio_sleep, Duration as TokioDuration};

use crate::jupiter::client::JupiterClient;
use crate::jupiter::quote::{InstructionVersion, QuoteQuery, QuoteResponse};
use crate::jupiter::swap::{JitoTipLamports, PrioritizationFeeLamports, SwapRequest};
use crate::jupiter::swap_instructions::Instruction;
use crate::okx::{
    normalize_okx_instruction_data, OkxClient, OkxQuote, OkxQuoteRequest, OkxSwapInstructionRequest,
};
use crate::state::{
    JITO_MAINNET_HTTP_ENDPOINTS, JITO_UUIDS, QUIKNODE_JITO_URL, SOL_BASE_FEE_LAMPORTS,
};
use crate::titan::{TitanBuilder, TitanQuote};
use crate::utils::tx_builder::{
    build_swap_tx_from_instruction_sets, build_swap_tx_from_response, build_swap_tx_from_responses,
    build_tip_transfer_tx, sign_swap_transaction, simulate_signed_transactions_base64,
    PreparedInstructionSet,
};
use tracing::{debug, error, info, trace, warn};

use crate::swap_config::{
    AmountConfig, ApiConfig, CrossAggregatorMode, DynamicJitoConfig, OkxConfig, SwapConfig,
};
use crate::types::{Dispatch, JitoMode, SwapBuildMode};
use crate::utils::helpers::{random_amount_checked, random_fee_with_ratio};
use crate::utils::jito_http::JitoHttpClient;
use crate::utils::jito_uuid_pool::JitoUuidPool;
use crate::utils::jup_route_data::{encode_route_data, RouteArgs, RoutePlanStep, Swap};
use crate::utils::sol_price::get_sol_price;
use crate::utils::sol_tools::{amount_to_units, get_address, units_to_amount, SignedSwapResult};
use crate::utils::swap_cache_redis::RedisSwapCache;

#[derive(Clone, Copy)]
enum FeeAdd {
    Const(u64),
    FromSol(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LegSource {
    Okx,
    Titan,
    Jupiter,
    Metis,
}

#[derive(Debug, Clone)]
struct ArbOpportunity {
    token_a: String,
    token_b: String,
    amount_in: u64,
    mid_amount: u64,
    final_amount: u64,
    profit: i64,
    profit_bps: f64,
    first_leg: LegSource,
    second_leg: LegSource,
}

#[derive(Debug, Clone)]
enum CrossLegQuote {
    Okx,
    Titan(TitanQuote),
    Jupiter(QuoteResponse),
}

#[derive(Debug, Clone)]
struct CrossAggregatorPlan {
    opportunity: ArbOpportunity,
    first_leg_quote: CrossLegQuote,
    second_leg_quote: CrossLegQuote,
}

struct JitoRequest {
    txs: Arc<Vec<String>>,
    label: String,
    signatures: String,
    num: u64,
    output_value: u64,
    fee: u64,
    jito_fee: u64,
}

struct JitoDispatcher {
    senders: Vec<Sender<Arc<JitoRequest>>>,
    next: AtomicUsize,
}

impl JitoDispatcher {
    fn new(uuid_pool: Arc<JitoUuidPool>, worker_count: usize, queue_per_worker: usize) -> Self {
        let mut senders = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let (tx, mut rx) = mpsc::channel::<Arc<JitoRequest>>(queue_per_worker);
            let pool = Arc::clone(&uuid_pool);
            tokio::spawn(async move {
                while let Some(request) = rx.recv().await {
                    let txs = Arc::clone(&request.txs);
                    match pool.send_bundles(txs).await {
                        Ok(resp) => {
                            let bundle_id = extract_bundle_id(&resp);
                            let bundle_id_text = bundle_id
                                .clone()
                                .unwrap_or_else(|| format_bundle_response(&resp));
                            info!(target: "bundle", "{}", bundle_id_text);

                            if env_bool("BUNDLE_TRACK_STATUS", false) {
                                if let Some(bundle_id) = bundle_id {
                                    tokio::spawn(track_bundle_status(
                                        Arc::clone(&pool),
                                        Arc::clone(&request),
                                        bundle_id,
                                    ));
                                }
                            }
                        }
                        Err(err) => error!(
                            target: "bundle_error",
                            "[BUNDLE_SEND_FAILED] signatures={} err={:?}",
                            request.signatures,
                            err
                        ),
                    }
                }
            });
            senders.push(tx);
        }
        Self {
            senders,
            next: AtomicUsize::new(0),
        }
    }

    fn try_send(&self, payload: Arc<JitoRequest>) -> Result<(), TrySendError<Arc<JitoRequest>>> {
        let len = self.senders.len();
        if len == 0 {
            return Err(TrySendError::Closed(payload));
        }
        let start = self.next.fetch_add(1, Ordering::Relaxed);
        for i in 0..len {
            let idx = (start + i) % len;
            match self.senders[idx].try_send(Arc::clone(&payload)) {
                Ok(_) => return Ok(()),
                Err(TrySendError::Full(_)) => continue,
                Err(err) => return Err(err),
            }
        }
        Err(TrySendError::Full(payload))
    }
}

fn format_bundle_response(resp: &serde_json::Value) -> String {
    resp.as_str()
        .map(ToString::to_string)
        .unwrap_or_else(|| resp.to_string())
}

fn extract_bundle_id(resp: &serde_json::Value) -> Option<String> {
    resp.as_str().map(ToString::to_string).or_else(|| {
        resp.get("bundle_id")
            .and_then(|value| value.as_str())
            .map(ToString::to_string)
    })
}

fn bundle_status_label(status: &serde_json::Value) -> String {
    status
        .get("value")
        .and_then(|value| value.as_array())
        .and_then(|values| values.first())
        .and_then(|entry| entry.get("status"))
        .and_then(|value| value.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| status.to_string())
}

fn bundle_status_is_terminal(label: &str) -> bool {
    matches!(label, "Landed" | "Failed" | "Invalid")
}

async fn track_bundle_status(
    pool: Arc<JitoUuidPool>,
    request: Arc<JitoRequest>,
    bundle_id: String,
) {
    let mut last_label = String::new();
    for attempt in 1..=12 {
        tokio_sleep(TokioDuration::from_millis(500)).await;
        match pool
            .get_inflight_bundle_statuses(std::slice::from_ref(&bundle_id))
            .await
        {
            Ok(status) => {
                let label = bundle_status_label(&status);
                if label != last_label || attempt == 12 || bundle_status_is_terminal(&label) {
                    info!(
                        target: "bundle_status",
                        "[BUNDLE_STATUS] label={} bundle_id={} status={} signatures={} attempt={} raw={}",
                        request.label,
                        bundle_id,
                        label,
                        request.signatures,
                        attempt,
                        status
                    );
                    last_label = label.clone();
                }
                if bundle_status_is_terminal(&label) {
                    if matches!(label.as_str(), "Invalid" | "Failed")
                        && env_bool("BUNDLE_SIMULATE_INVALID", false)
                    {
                        simulate_invalid_bundle(Arc::clone(&request), bundle_id.clone(), attempt)
                            .await;
                    }
                    break;
                }
            }
            Err(err) => {
                info!(
                    target: "bundle_status",
                    "[BUNDLE_STATUS] label={} bundle_id={} signatures={} attempt={} err={:?}",
                    request.label, bundle_id, request.signatures, attempt, err
                );
                break;
            }
        }
    }
}

async fn simulate_invalid_bundle(
    request: Arc<JitoRequest>,
    bundle_id: String,
    status_attempt: u64,
) {
    let txs = Arc::clone(&request.txs);
    let sim_result =
        tokio::task::spawn_blocking(move || simulate_signed_transactions_base64(txs.as_ref()))
            .await;

    match sim_result {
        Ok(Ok(results)) => {
            let units_consumed: Vec<u64> = results
                .iter()
                .filter_map(|value| value.units_consumed)
                .collect();
            info!(
                target: "bundle_status",
                "[BUNDLE_INVALID_SIM_OK] label={} bundle_id={} signatures={} status_attempt={} tx_count={} units_consumed={:?}",
                request.label,
                bundle_id,
                request.signatures,
                status_attempt,
                request.txs.len(),
                units_consumed
            );
        }
        Ok(Err(err)) => error!(
            target: "bundle_status",
            "[BUNDLE_INVALID_SIM_FAILED] label={} bundle_id={} signatures={} status_attempt={} tx_count={} error={:#}",
            request.label,
            bundle_id,
            request.signatures,
            status_attempt,
            request.txs.len(),
            err
        ),
        Err(err) => error!(
            target: "bundle_status",
            "[BUNDLE_INVALID_SIM_FAILED] label={} bundle_id={} signatures={} status_attempt={} tx_count={} join_error={:?}",
            request.label,
            bundle_id,
            request.signatures,
            status_attempt,
            request.txs.len(),
            err
        ),
    }
}

/// 将基础手续费（SOL）转换为 USDC 最小单位（6 decimals）
pub fn basic_fee_sol_to_usdc_units(basic_fee_sol: f64) -> u64 {
    let sol_price_usdc = get_sol_price(); // 来自 AtomicU64
    let basic_fee_usdc = basic_fee_sol * sol_price_usdc;
    amount_to_units(basic_fee_usdc, 6)
}

static TITAN_MANUAL_ROUTE_FAILURES: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();

fn titan_manual_route_key(token_a: &str, token_b: &str) -> String {
    format!("{token_a}->{token_b}")
}

fn titan_manual_failure_cooldown() -> StdDuration {
    let ms = std::env::var("TITAN_MANUAL_FAILURE_COOLDOWN_MS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(30_000);
    StdDuration::from_millis(ms)
}

fn titan_manual_route_cooldown_remaining(token_a: &str, token_b: &str) -> Option<StdDuration> {
    let cooldown = titan_manual_failure_cooldown();
    if cooldown.is_zero() {
        return None;
    }

    let key = titan_manual_route_key(token_a, token_b);
    let mut guard = TITAN_MANUAL_ROUTE_FAILURES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .ok()?;

    let Some(last_failure) = guard.get(&key).copied() else {
        return None;
    };
    let elapsed = last_failure.elapsed();
    if elapsed < cooldown {
        return Some(cooldown - elapsed);
    }

    guard.remove(&key);
    None
}

fn mark_titan_manual_route_failure(token_a: &str, token_b: &str, reason: &str) {
    let cooldown = titan_manual_failure_cooldown();
    if cooldown.is_zero() {
        return;
    }

    let key = titan_manual_route_key(token_a, token_b);
    if let Ok(mut guard) = TITAN_MANUAL_ROUTE_FAILURES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
    {
        guard.insert(key, Instant::now());
    }

    warn!(
        "[TITAN_ROUTE] manual_route_cooldown token_a={} token_b={} reason={} cooldown_ms={}",
        token_a,
        token_b,
        reason,
        cooldown.as_millis()
    );
}

/// 将 USDC 转换为 SOL
///
/// `usdc`: USDC 数量
#[inline]
pub fn usdc_to_sol(usdc: u64) -> u64 {
    let sol_price_usdc = get_sol_price(); // 来自 AtomicU64
    let sol = units_to_amount(usdc, 6) / sol_price_usdc;
    amount_to_units(sol, 9)
}

pub async fn swap_or_swap_instructions(
    client: &JupiterClient,
    swap_req: &SwapRequest,
    tx_buf: &mut Vec<u8>,
    b64_buf: &mut String,
    jito_tip_lamports: Option<u64>,
    b: SwapBuildMode,
    cache: &mut RedisSwapCache,
) -> Option<SignedSwapResult> {
    let swap_ix_start = Instant::now();
    let key = cache.generate_key_from_swap_request(swap_req);

    let signed = match b {
        SwapBuildMode::Instructions => {
            let mut swap_ix_resp: crate::jupiter::swap_instructions::SwapInstructionsResponse;

            if !key.is_empty() {
                match cache.get_json(&key).await {
                    Ok(Some(data)) => {
                        match serde_json::from_value::<
                            crate::jupiter::swap_instructions::SwapInstructionsResponse,
                        >(data)
                        {
                            Ok(resp) => {
                                swap_ix_resp = resp;
                            }
                            Err(err) => {
                                warn!(error = ?err, error_chain = %format!("{:#}", err), "缓存数据解析失败，从 API 获取");
                                swap_ix_resp = match client.swap_instructions(swap_req).await {
                                    Ok(resp) => {
                                        match serde_json::to_value(&resp) {
                                            Ok(payload) => {
                                                if let Err(err) =
                                                    cache.set_json(&key, &payload).await
                                                {
                                                    warn!(error = ?err, error_chain = %format!("{:#}", err), "写入缓存失败");
                                                }
                                            }
                                            Err(err) => {
                                                warn!(error = ?err, error_chain = %format!("{:#}", err), "序列化 swap_instructions 响应失败，跳过缓存写入")
                                            }
                                        }
                                        resp
                                    }
                                    Err(err) => {
                                        warn!(error = ?err, error_chain = %format!("{:#}", err), "swap_instructions 请求失败");
                                        return None;
                                    }
                                };
                            }
                        }
                    }
                    Ok(None) => {
                        swap_ix_resp = match client.swap_instructions(swap_req).await {
                            Ok(resp) => {
                                match serde_json::to_value(&resp) {
                                    Ok(payload) => {
                                        if let Err(err) = cache.set_json(&key, &payload).await {
                                            warn!(error = ?err, error_chain = %format!("{:#}", err), "写入缓存失败");
                                        }
                                    }
                                    Err(err) => {
                                        warn!(error = ?err, error_chain = %format!("{:#}", err), "序列化 swap_instructions 响应失败，跳过缓存写入")
                                    }
                                }
                                resp
                            }
                            Err(err) => {
                                warn!(error = ?err, error_chain = %format!("{:#}", err), "swap_instructions 请求失败");
                                return None;
                            }
                        };
                    }
                    Err(err) => {
                        warn!(error = ?err, error_chain = %format!("{:#}", err), "缓存读取失败，从 API 获取");
                        swap_ix_resp = match client.swap_instructions(swap_req).await {
                            Ok(resp) => {
                                match serde_json::to_value(&resp) {
                                    Ok(payload) => {
                                        if let Err(err) = cache.set_json(&key, &payload).await {
                                            warn!(error = ?err, error_chain = %format!("{:#}", err), "写入缓存失败");
                                        }
                                    }
                                    Err(err) => {
                                        warn!(error = ?err, error_chain = %format!("{:#}", err), "序列化 swap_instructions 响应失败，跳过缓存写入")
                                    }
                                }
                                resp
                            }
                            Err(err) => {
                                warn!(error = ?err, error_chain = %format!("{:#}", err), "swap_instructions 请求失败");
                                return None;
                            }
                        };
                    }
                }
            } else {
                swap_ix_resp = match client.swap_instructions(swap_req).await {
                    Ok(resp) => resp,
                    Err(err) => {
                        warn!(error = ?err, error_chain = %format!("{:#}", err), "swap_instructions 请求失败");
                        return None;
                    }
                };
            }

            if let Some(q) = &swap_req.quote_response {
                if let (Ok(new_in), Ok(new_out)) =
                    (q.in_amount.parse::<u64>(), q.out_amount.parse::<u64>())
                {
                    if let Some(patched_b64) = patch_jupiter_route_amounts_b64(
                        &swap_ix_resp.swap_instruction.data,
                        new_in,
                        new_out,
                        q.slippage_bps,
                    ) {
                        swap_ix_resp.swap_instruction.data = patched_b64;
                    }
                }
            }

            let mut swap_ix_resp_copy = swap_ix_resp;
            match build_swap_tx_from_response(
                &mut swap_ix_resp_copy,
                tx_buf,
                b64_buf,
                jito_tip_lamports,
                swap_req,
            ) {
                Ok(Some(result)) => result,
                Ok(None) => {
                    warn!("交易字节数太大222");
                    return None;
                }
                Err(err) => {
                    warn!(error = ?err, error_chain = %format!("{:#}", err), "构建交易失败，跳过本轮");
                    return None;
                }
            }
        }

        SwapBuildMode::Swap => {
            let swap_resp = match client.swap(swap_req).await {
                Ok(resp) => resp,
                Err(err) => {
                    warn!(error = ?err, error_chain = %format!("{:#}", err), "swap 请求失败");
                    return None;
                }
            };

            match sign_swap_transaction(&swap_resp.swap_transaction, tx_buf, b64_buf) {
                Ok(Some(result)) => result,
                Ok(None) => {
                    warn!("交易字节数太大");
                    return None;
                }
                Err(err) => {
                    warn!(error = ?err, error_chain = %format!("{:#}", err), "签名交易失败");
                    return None;
                }
            }
        }
    };

    let swap_ix_elapsed = swap_ix_start.elapsed();
    trace!(
        elapsed_us = swap_ix_elapsed.as_micros(),
        elapsed_ms = swap_ix_elapsed.as_millis(),
        "swap-instructions 耗时"
    );

    Some(signed)
}

fn route_labels(quote_resp: &QuoteResponse) -> Vec<String> {
    quote_resp
        .route_plan
        .iter()
        .map(|route| {
            route
                .swap_info
                .label
                .as_deref()
                .unwrap_or("<unknown>")
                .to_string()
        })
        .collect()
}

async fn quote_roundtrip(
    client: &JupiterClient,
    quote_query1: &QuoteQuery,
    quote_query2: &QuoteQuery,
    token_x: &str,
    amount: u64,
) -> Result<(QuoteResponse, QuoteResponse)> {
    let mut q1 = quote_query1.clone();
    let mut q2 = quote_query2.clone();
    q1.output_mint = token_x.to_string();
    q1.amount = amount;
    q2.input_mint = token_x.to_string();

    let quote1 = client.quote(&q1).await?;
    let out_amount: u64 = quote1.out_amount.parse()?;
    if out_amount == 0 {
        return Err(anyhow!("forward quote out_amount 为 0"));
    }

    q2.amount = out_amount;
    let quote2 = client.quote(&q2).await?;
    Ok((quote1, quote2))
}

fn aggregator_leg_source(base_url: &str) -> LegSource {
    let lower = base_url.to_ascii_lowercase();
    if lower.contains("jup") || lower.contains("jupiter") {
        LegSource::Jupiter
    } else {
        LegSource::Metis
    }
}

fn leg_source_name(source: LegSource) -> &'static str {
    match source {
        LegSource::Okx => "OKX",
        LegSource::Titan => "Titan",
        LegSource::Jupiter => "Jupiter",
        LegSource::Metis => "Metis",
    }
}

fn parse_percent_string(value: &str) -> Option<f64> {
    let value = value.trim().trim_end_matches('%');
    if value.is_empty() {
        return Some(0.0);
    }
    value.parse::<f64>().ok()
}

fn jup_quote_out_amount(quote: &QuoteResponse) -> Option<u64> {
    quote.out_amount.parse::<u64>().ok()
}

fn jup_quote_price_impact(quote: &QuoteResponse) -> Option<f64> {
    parse_percent_string(&quote.price_impact_pct)
}

fn okx_quote_out_amount(quote: &OkxQuote) -> Option<u64> {
    quote.to_token_amount.parse::<u64>().ok()
}

fn okx_quote_price_impact(quote: &OkxQuote) -> Option<f64> {
    parse_percent_string(&quote.price_impact_percent)
}

fn okx_route_labels(quote: &OkxQuote) -> Vec<String> {
    let mut labels = BTreeSet::new();
    for router in &quote.dex_router_list {
        collect_okx_dex_names(router, &mut labels);
    }
    labels.into_iter().collect()
}

fn collect_okx_dex_names(value: &serde_json::Value, labels: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(name) = map.get("dexName").and_then(|value| value.as_str()) {
                labels.insert(name.to_string());
            }
            if let Some(nested) = map.get("dexProtocol") {
                collect_okx_dex_names(nested, labels);
            }
            if let Some(nested) = map.get("subRouterList") {
                collect_okx_dex_names(nested, labels);
            }
            for nested in map.values() {
                collect_okx_dex_names(nested, labels);
            }
        }
        serde_json::Value::Array(values) => {
            for nested in values {
                collect_okx_dex_names(nested, labels);
            }
        }
        _ => {}
    }
}

fn titan_quote_out_amount(quote: &TitanQuote) -> Option<u64> {
    Some(quote.out_amount)
}

fn titan_quote_price_impact(quote: &TitanQuote) -> Option<f64> {
    parse_percent_string(&quote.price_impact_pct)
}

fn build_cross_quote_query(
    input_mint: &str,
    output_mint: &str,
    amount: u64,
    instruction_version: Option<InstructionVersion>,
    slippage_bps: u16,
) -> QuoteQuery {
    let max_accounts = std::env::var("CROSS_JUP_MAX_ACCOUNTS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(36);
    QuoteQuery {
        input_mint: input_mint.to_string(),
        output_mint: output_mint.to_string(),
        amount,
        slippage_bps: Some(slippage_bps),
        for_jito_bundle: Some(env_bool("CROSS_JUP_FOR_JITO_BUNDLE", true)),
        only_direct_routes: Some(false),
        max_accounts: Some(max_accounts),
        instruction_version,
        dexes: env_non_empty_string("CROSS_JUP_DEXES"),
        exclude_dexes: env_non_empty_string("CROSS_JUP_EXCLUDE_DEXES"),
        restrict_intermediate_tokens: Some(false),
        support_dynamic_intermediate_tokens: Some(true),
        ..Default::default()
    }
}

fn env_non_empty_string(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn build_single_leg_swap_request(
    address: &str,
    quote_response: QuoteResponse,
    use_token_ledger: bool,
) -> SwapRequest {
    SwapRequest {
        user_public_key: address.to_string(),
        wrap_and_unwrap_sol: Some(false),
        use_shared_accounts: Some(false),
        skip_user_accounts_rpc_calls: Some(false),
        dynamic_compute_unit_limit: Some(true),
        use_token_ledger: if use_token_ledger { Some(true) } else { None },
        quote_response: Some(quote_response),
        ..Default::default()
    }
}

fn build_jupiter_instruction_set(
    resp: crate::jupiter::swap_instructions::SwapInstructionsResponse,
) -> PreparedInstructionSet {
    let mut instructions = Vec::with_capacity(
        resp.compute_budget_instructions.len()
            + resp.setup_instructions.len()
            + resp.other_instructions.len()
            + resp
                .token_ledger_instruction
                .as_ref()
                .map(|_| 1)
                .unwrap_or(0)
            + resp.cleanup_instruction.as_ref().map(|_| 1).unwrap_or(0)
            + 1,
    );
    instructions.extend(resp.compute_budget_instructions);
    instructions.extend(resp.setup_instructions);
    instructions.extend(resp.other_instructions);
    if let Some(token_ledger_instruction) = resp.token_ledger_instruction {
        instructions.push(token_ledger_instruction);
    }
    instructions.push(resp.swap_instruction);
    if let Some(cleanup_instruction) = resp.cleanup_instruction {
        instructions.push(cleanup_instruction);
    }

    PreparedInstructionSet {
        instructions,
        address_lookup_table_addresses: resp.address_lookup_table_addresses,
    }
}

async fn fetch_jupiter_instruction_set(
    client: &JupiterClient,
    address: &str,
    quote: QuoteResponse,
) -> Result<PreparedInstructionSet> {
    let request = build_single_leg_swap_request(address, quote, false);
    let response = client.swap_instructions(&request).await?;
    Ok(build_jupiter_instruction_set(response))
}

async fn fetch_jupiter_ledger_and_route_instruction_sets(
    client: &JupiterClient,
    address: &str,
    quote: QuoteResponse,
) -> Result<(PreparedInstructionSet, PreparedInstructionSet)> {
    let quote_input_mint = quote.input_mint.clone();
    let quote_output_mint = quote.output_mint.clone();
    let quote_amount = quote.in_amount.clone();
    let request = build_single_leg_swap_request(address, quote, true);
    let response = client.swap_instructions(&request).await?;

    let mut ledger_instructions = Vec::with_capacity(
        response.compute_budget_instructions.len()
            + response.setup_instructions.len()
            + response.other_instructions.len()
            + response
                .token_ledger_instruction
                .as_ref()
                .map(|_| 1)
                .unwrap_or(0),
    );
    ledger_instructions.extend(response.compute_budget_instructions);
    ledger_instructions.extend(response.setup_instructions);
    ledger_instructions.extend(response.other_instructions);
    let token_ledger_instruction = response.token_ledger_instruction.ok_or_else(|| {
        anyhow!(
            "Jupiter /swap-instructions missing tokenLedgerInstruction for useTokenLedger=true: {}->{} amount={}",
            quote_input_mint,
            quote_output_mint,
            quote_amount
        )
    })?;
    if token_ledger_instruction.accounts.len() >= 2 {
        info!(
            "[JUP_TOKEN_LEDGER] input_mint={} output_mint={} amount={} ledger_account={} token_account={}",
            quote_input_mint,
            quote_output_mint,
            quote_amount,
            token_ledger_instruction.accounts[0].pubkey,
            token_ledger_instruction.accounts[1].pubkey
        );
    } else {
        info!(
            "[JUP_TOKEN_LEDGER] input_mint={} output_mint={} amount={} accounts={}",
            quote_input_mint,
            quote_output_mint,
            quote_amount,
            token_ledger_instruction.accounts.len()
        );
    }
    ledger_instructions.push(token_ledger_instruction);

    let mut route_instructions = Vec::with_capacity(
        1 + response
            .cleanup_instruction
            .as_ref()
            .map(|_| 1)
            .unwrap_or(0),
    );
    route_instructions.push(response.swap_instruction);
    if let Some(cleanup_instruction) = response.cleanup_instruction {
        route_instructions.push(cleanup_instruction);
    }

    let address_lookup_table_addresses = response.address_lookup_table_addresses;
    Ok((
        PreparedInstructionSet {
            instructions: ledger_instructions,
            address_lookup_table_addresses: address_lookup_table_addresses.clone(),
        },
        PreparedInstructionSet {
            instructions: route_instructions,
            address_lookup_table_addresses,
        },
    ))
}

async fn fetch_okx_instruction_set(
    client: &OkxClient,
    okx_config: &OkxConfig,
    address: &str,
    from_token: &str,
    to_token: &str,
    amount: u64,
) -> Result<PreparedInstructionSet> {
    let response = client
        .swap_instruction(&OkxSwapInstructionRequest {
            chain_index: okx_config.okx_chain_index,
            from_token_address: from_token.to_string(),
            to_token_address: to_token.to_string(),
            amount,
            user_wallet_address: address.to_string(),
            slippage_percent: okx_config.okx_slippage_percent,
        })
        .await?;

    let raw_json = response.raw_json.clone();
    let normalized = normalize_okx_instruction_data(response).map_err(|err| {
        if let Some(raw_json) = raw_json {
            warn!(
                error = %err,
                raw_json = %raw_json,
                "[OKX_INSTRUCTION] parse failed"
            );
        }
        err
    })?;

    info!(
        "[OKX_INSTRUCTION] from={} to={} amount={} instructions={} alts={}",
        from_token,
        to_token,
        amount,
        normalized.instructions.len(),
        normalized.address_lookup_table_addresses.len()
    );

    Ok(PreparedInstructionSet {
        instructions: normalized.instructions,
        address_lookup_table_addresses: normalized.address_lookup_table_addresses,
    })
}

fn build_titan_instruction_sets(
    titan_builder: &TitanBuilder,
    address: &str,
    quote: &TitanQuote,
) -> Result<(PreparedInstructionSet, PreparedInstructionSet)> {
    let uses_manual_route = quote.instructions.is_empty();
    let instructions = titan_builder.build_instruction_set(address, quote)?;
    if instructions.is_empty() {
        anyhow::bail!("Titan instruction set 为空");
    }

    let address_lookup_table_addresses = if quote.address_lookup_table_addresses.is_empty() {
        titan_builder.address_lookup_table_addresses().to_vec()
    } else {
        quote.address_lookup_table_addresses.clone()
    };

    let split_at = instructions.len().saturating_sub(1);
    let include_setup = !uses_manual_route || env_bool_enabled("TITAN_CROSS_INCLUDE_ATA_SETUP");
    let setup_instructions = if include_setup {
        instructions[..split_at].to_vec()
    } else {
        Vec::new()
    };
    let swap_instructions = instructions[split_at..].to_vec();

    info!(
        "[TITAN_SWAP_ORDER] source={} include_setup={} setup_instructions={} swap_instructions={}",
        if uses_manual_route { "manual" } else { "quote" },
        include_setup,
        setup_instructions.len(),
        swap_instructions.len()
    );

    Ok((
        PreparedInstructionSet {
            instructions: setup_instructions,
            address_lookup_table_addresses: address_lookup_table_addresses.clone(),
        },
        PreparedInstructionSet {
            instructions: swap_instructions,
            address_lookup_table_addresses,
        },
    ))
}

fn build_titan_full_instruction_set(
    titan_builder: &TitanBuilder,
    address: &str,
    quote: &TitanQuote,
) -> Result<PreparedInstructionSet> {
    let uses_manual_route = quote.instructions.is_empty();
    let instructions = titan_builder.build_instruction_set(address, quote)?;
    if instructions.is_empty() {
        anyhow::bail!("Titan instruction set 为空");
    }

    let address_lookup_table_addresses = if quote.address_lookup_table_addresses.is_empty() {
        titan_builder.address_lookup_table_addresses().to_vec()
    } else {
        quote.address_lookup_table_addresses.clone()
    };

    info!(
        "[TITAN_SWAP_ORDER] source={} preserve_full=true instructions={}",
        if uses_manual_route { "manual" } else { "quote" },
        instructions.len()
    );

    Ok(PreparedInstructionSet {
        instructions,
        address_lookup_table_addresses,
    })
}

fn env_bool_enabled(key: &str) -> bool {
    std::env::var(key).ok().is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn env_bool(key: &str, default: bool) -> bool {
    std::env::var(key)
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(default)
}

fn env_u64(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(default)
}

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(default)
}

fn jito_dispatch_mode_from_env() -> Dispatch {
    match std::env::var("JITO_DISPATCH_MODE")
        .or_else(|_| std::env::var("JITO_DISPATCH"))
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("all") | Some("broadcast") | Some("fanout") => Dispatch::All,
        _ => Dispatch::Balance,
    }
}

fn build_cross_candidate(
    token_a: &str,
    token_b: &str,
    amount_in: u64,
    mid_amount: u64,
    final_amount: u64,
    first_leg: LegSource,
    second_leg: LegSource,
    first_leg_quote: CrossLegQuote,
    second_leg_quote: CrossLegQuote,
) -> Option<CrossAggregatorPlan> {
    let profit = final_amount as i64 - amount_in as i64;
    let profit_bps = if amount_in == 0 {
        0.0
    } else {
        profit as f64 * 10_000.0 / amount_in as f64
    };

    Some(CrossAggregatorPlan {
        opportunity: ArbOpportunity {
            token_a: token_a.to_string(),
            token_b: token_b.to_string(),
            amount_in,
            mid_amount,
            final_amount,
            profit,
            profit_bps,
            first_leg,
            second_leg,
        },
        first_leg_quote,
        second_leg_quote,
    })
}

fn pick_best_cross_candidate(candidates: Vec<CrossAggregatorPlan>) -> Option<CrossAggregatorPlan> {
    let best = candidates
        .into_iter()
        .max_by(|left, right| left.opportunity.profit.cmp(&right.opportunity.profit));

    if let Some(plan) = best.as_ref() {
        info!(
            "[CROSS_ARB_FOUND] token_a={} token_b={} amount_in={} mid_amount={} final_amount={} profit={} profit_bps={:.2} first_leg={} second_leg={}",
            plan.opportunity.token_a,
            plan.opportunity.token_b,
            plan.opportunity.amount_in,
            plan.opportunity.mid_amount,
            plan.opportunity.final_amount,
            plan.opportunity.profit,
            plan.opportunity.profit_bps,
            leg_source_name(plan.opportunity.first_leg),
            leg_source_name(plan.opportunity.second_leg)
        );
    }

    best
}

fn compute_cross_jito_fee(
    gross_profit_units: u64,
    is_native_sol: bool,
    basic_fee: u64,
    min_tip_lamports: u64,
    min_ratio: f64,
    max_ratio: f64,
) -> Option<CrossFeePlan> {
    if gross_profit_units == 0 {
        return None;
    }

    let basic_fee_units = cross_sol_fee_to_profit_units(basic_fee, is_native_sol);
    let available = gross_profit_units.checked_sub(basic_fee_units)?;
    if available == 0 {
        return None;
    }

    if is_native_sol {
        let (jito_fee, _) = random_fee_with_ratio(available, min_ratio, max_ratio);
        let final_jito_fee = jito_fee.max(min_tip_lamports);
        if available <= final_jito_fee {
            return None;
        }
        return Some(CrossFeePlan {
            jito_lamports: final_jito_fee,
            basic_fee_units,
            jito_fee_units: final_jito_fee,
            net_profit_units: available - final_jito_fee,
        });
    }

    let min_tip_units = cross_sol_fee_to_profit_units(min_tip_lamports, false);
    if available <= min_tip_units {
        return None;
    }

    let (tip_budget_usdc, _) = random_fee_with_ratio(available, min_ratio, max_ratio);
    let tip_budget_usdc = tip_budget_usdc
        .max(min_tip_units)
        .min(available.saturating_sub(1));
    let mut tip_lamports =
        cross_profit_units_to_sol_lamports_floor(tip_budget_usdc).max(min_tip_lamports);
    let mut jito_fee_units = cross_sol_fee_to_profit_units(tip_lamports, false);
    if jito_fee_units >= available {
        tip_lamports = min_tip_lamports;
        jito_fee_units = cross_sol_fee_to_profit_units(tip_lamports, false);
        if jito_fee_units >= available {
            return None;
        }
    }

    Some(CrossFeePlan {
        jito_lamports: tip_lamports,
        basic_fee_units,
        jito_fee_units,
        net_profit_units: available - jito_fee_units,
    })
}

const MIN_JITO_TIP_LAMPORTS: u64 = 1000;
const USDC_MINT: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const WSOL_MINT: &str = "So11111111111111111111111111111111111111112";
const USDT_MINT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";
const WSOL_STABLE_MIN_PROFIT_LAMPORTS: u64 = 10_000;

#[derive(Debug, Clone, Copy)]
struct CrossFeePlan {
    jito_lamports: u64,
    basic_fee_units: u64,
    jito_fee_units: u64,
    net_profit_units: u64,
}

fn safe_sol_price_usdc() -> f64 {
    let sol_price = get_sol_price();
    if sol_price < 10.0 || sol_price > 1000.0 {
        150.0
    } else {
        sol_price
    }
}

fn amount_to_units_ceil(amount: f64, decimals: u32) -> u64 {
    if !amount.is_finite() || amount <= 0.0 {
        return 0;
    }
    (amount * 10f64.powi(decimals as i32)).ceil() as u64
}

fn cross_sol_fee_to_profit_units(lamports: u64, is_native_sol: bool) -> u64 {
    if is_native_sol {
        return lamports;
    }

    amount_to_units_ceil(units_to_amount(lamports, 9) * safe_sol_price_usdc(), 6)
}

fn cross_profit_units_to_sol_lamports_floor(units: u64) -> u64 {
    let sol_amount = units_to_amount(units, 6) / safe_sol_price_usdc();
    if !sol_amount.is_finite() || sol_amount <= 0.0 {
        return 0;
    }
    (sol_amount * 1_000_000_000.0).floor() as u64
}

fn cross_net_profit_bps(net_profit_units: u64, amount_in: u64) -> f64 {
    if amount_in == 0 {
        0.0
    } else {
        net_profit_units as f64 * 10_000.0 / amount_in as f64
    }
}

fn cross_profit_units_if_meets_min(profit: i64, min_profit_units: u64) -> Option<u64> {
    let profit_units = u64::try_from(profit).ok()?;
    (profit_units >= min_profit_units).then_some(profit_units)
}

fn cross_min_profit_units(okx_config: &OkxConfig, token_a: &str, token_b: &str) -> u64 {
    if token_a == WSOL_MINT && (token_b == USDC_MINT || token_b == USDT_MINT) {
        okx_config
            .okx_min_profit_lamports
            .max(WSOL_STABLE_MIN_PROFIT_LAMPORTS)
    } else {
        okx_config.okx_min_profit_lamports
    }
}

async fn check_cross_aggregator_arb(
    titan_builder: &TitanBuilder,
    jupiter_client: &JupiterClient,
    okx_config: &OkxConfig,
    mode: CrossAggregatorMode,
    jupiter_source: LegSource,
    instruction_version: Option<InstructionVersion>,
    token_a: &str,
    token_b: &str,
    amount_in: u64,
) -> Option<CrossAggregatorPlan> {
    let min_profit_units = cross_min_profit_units(okx_config, token_a, token_b);
    if titan_builder.has_manual_route_for(token_a, token_b) {
        if let Some(remaining) = titan_manual_route_cooldown_remaining(token_a, token_b) {
            debug!(
                "[CROSS_ARB_SKIP] direction=Titan->{} token_a={} token_b={} amount_in={} reason=titan_manual_route_cooldown remaining_ms={}",
                leg_source_name(jupiter_source),
                token_a,
                token_b,
                amount_in,
                remaining.as_millis()
            );
            return None;
        }
    }

    let titan_ab = match titan_builder
        .quote_simulated(
            jupiter_client,
            token_a,
            token_b,
            amount_in,
            okx_config.cross_titan_slippage_bps,
            instruction_version,
        )
        .await
    {
        Ok(quote) => {
            info!(
                "[TITAN_ROUTE] {}->{} amount_in={} out_amount={} price_impact_pct={} route={} executable={}",
                token_a,
                token_b,
                amount_in,
                quote.out_amount,
                quote.price_impact_pct,
                quote.route_name,
                quote.executable
            );
            Some(quote)
        }
        Err(err) => {
            warn!(
                "[CROSS_ARB_SKIP] direction=Titan->{} token_a={} token_b={} amount_in={} reason={}",
                leg_source_name(jupiter_source),
                token_a,
                token_b,
                amount_in,
                err
            );
            None
        }
    };

    let mut candidates = Vec::new();

    if let Some(titan_forward) = titan_ab.clone() {
        if mode != CrossAggregatorMode::QuoteOnly && !titan_forward.executable {
            info!(
                "[CROSS_ARB_SKIP] direction=Titan->{} token_a={} token_b={} amount_in={} reason=titan_route_not_executable",
                leg_source_name(jupiter_source),
                token_a,
                token_b,
                amount_in
            );
        } else if let (Some(mid_amount), Some(titan_impact)) = (
            titan_quote_out_amount(&titan_forward),
            titan_quote_price_impact(&titan_forward),
        ) {
            let jup_ba_query = build_cross_quote_query(
                token_b,
                token_a,
                mid_amount,
                instruction_version,
                okx_config.cross_aggregator_slippage_bps,
            );
            match jupiter_client.quote(&jup_ba_query).await {
                Ok(jup_reverse) => {
                    info!(
                        "[JUP_ROUTE] source={} {}->{} amount_in={} out_amount={} price_impact_pct={} labels={:?}",
                        leg_source_name(jupiter_source),
                        token_b,
                        token_a,
                        mid_amount,
                        jup_reverse.out_amount,
                        jup_reverse.price_impact_pct,
                        route_labels(&jup_reverse)
                    );

                    if let (Some(final_amount), Some(jup_impact)) = (
                        jup_quote_out_amount(&jup_reverse),
                        jup_quote_price_impact(&jup_reverse),
                    ) {
                        let candidate = build_cross_candidate(
                            token_a,
                            token_b,
                            amount_in,
                            mid_amount,
                            final_amount,
                            LegSource::Titan,
                            jupiter_source,
                            CrossLegQuote::Titan(titan_forward.clone()),
                            CrossLegQuote::Jupiter(jup_reverse.clone()),
                        )?;
                        info!(
                            "[CROSS_ARB_CHECK] direction=Titan->{} amount_in={} mid_amount={} final_amount={} profit={} profit_bps={:.2} titan_price_impact={:.6} jup_price_impact={:.6}",
                            leg_source_name(jupiter_source),
                            amount_in,
                            mid_amount,
                            final_amount,
                            candidate.opportunity.profit,
                            candidate.opportunity.profit_bps,
                            titan_impact,
                            jup_impact
                        );
                        if cross_profit_units_if_meets_min(
                            candidate.opportunity.profit,
                            min_profit_units,
                        )
                        .is_some()
                        {
                            candidates.push(candidate);
                        } else {
                            info!(
                                "[CROSS_ARB_SKIP] direction=Titan->{} amount_in={} reason=profit_below_min profit={} min_profit={} profit_bps={:.2} titan_price_impact={:.6} jup_price_impact={:.6}",
                                leg_source_name(jupiter_source),
                                amount_in,
                                candidate.opportunity.profit,
                                min_profit_units,
                                candidate.opportunity.profit_bps,
                                titan_impact,
                                jup_impact
                            );
                        }
                    }
                }
                Err(err) => warn!(
                    "[CROSS_ARB_SKIP] direction=Titan->{} token_a={} token_b={} amount_in={} reason={}",
                    leg_source_name(jupiter_source),
                    token_a,
                    token_b,
                    amount_in,
                    err
                ),
            }
        }
    }

    if !env_bool_enabled("TITAN_CROSS_ENABLE_JUPITER_FIRST") {
        return pick_best_cross_candidate(candidates);
    }

    let jup_ab_query = build_cross_quote_query(
        token_a,
        token_b,
        amount_in,
        instruction_version,
        okx_config.cross_aggregator_slippage_bps,
    );
    match jupiter_client.quote(&jup_ab_query).await {
        Ok(jup_forward) => {
            info!(
                "[JUP_ROUTE] source={} {}->{} amount_in={} out_amount={} price_impact_pct={} labels={:?}",
                leg_source_name(jupiter_source),
                token_a,
                token_b,
                amount_in,
                jup_forward.out_amount,
                jup_forward.price_impact_pct,
                route_labels(&jup_forward)
            );

            if let (Some(mid_amount), Some(jup_impact)) = (
                jup_quote_out_amount(&jup_forward),
                jup_quote_price_impact(&jup_forward),
            ) {
                match titan_builder
                    .quote_simulated(
                        jupiter_client,
                        token_b,
                        token_a,
                        mid_amount,
                        okx_config.cross_titan_slippage_bps,
                        instruction_version,
                    )
                    .await
                {
                    Ok(titan_reverse) => {
                        info!(
                            "[TITAN_ROUTE] {}->{} amount_in={} out_amount={} price_impact_pct={} route={} executable={}",
                            token_b,
                            token_a,
                            mid_amount,
                            titan_reverse.out_amount,
                            titan_reverse.price_impact_pct,
                            titan_reverse.route_name,
                            titan_reverse.executable
                        );
                        if mode != CrossAggregatorMode::QuoteOnly && !titan_reverse.executable {
                            info!(
                                "[CROSS_ARB_SKIP] direction={}->Titan token_a={} token_b={} amount_in={} reason=titan_route_not_executable",
                                leg_source_name(jupiter_source),
                                token_a,
                                token_b,
                                amount_in
                            );
                        } else if let (Some(final_amount), Some(titan_impact)) = (
                            titan_quote_out_amount(&titan_reverse),
                            titan_quote_price_impact(&titan_reverse),
                        ) {
                            let candidate = build_cross_candidate(
                                token_a,
                                token_b,
                                amount_in,
                                mid_amount,
                                final_amount,
                                jupiter_source,
                                LegSource::Titan,
                                CrossLegQuote::Jupiter(jup_forward.clone()),
                                CrossLegQuote::Titan(titan_reverse.clone()),
                            )?;
                            info!(
                                "[CROSS_ARB_CHECK] direction={}->Titan amount_in={} mid_amount={} final_amount={} profit={} profit_bps={:.2} jup_price_impact={:.6} titan_price_impact={:.6}",
                                leg_source_name(jupiter_source),
                                amount_in,
                                mid_amount,
                                final_amount,
                                candidate.opportunity.profit,
                                candidate.opportunity.profit_bps,
                                jup_impact,
                                titan_impact
                            );
                            if cross_profit_units_if_meets_min(
                                candidate.opportunity.profit,
                                min_profit_units,
                            )
                            .is_some()
                            {
                                candidates.push(candidate);
                            } else {
                                info!(
                                    "[CROSS_ARB_SKIP] direction={}->Titan amount_in={} reason=profit_below_min profit={} min_profit={} profit_bps={:.2} jup_price_impact={:.6} titan_price_impact={:.6}",
                                    leg_source_name(jupiter_source),
                                    amount_in,
                                    candidate.opportunity.profit,
                                    min_profit_units,
                                    candidate.opportunity.profit_bps,
                                    jup_impact,
                                    titan_impact
                                );
                            }
                        }
                    }
                    Err(err) => {
                        warn!(
                            "[CROSS_ARB_SKIP] direction={}->Titan token_a={} token_b={} amount_in={} mid_amount={} reason={}",
                            leg_source_name(jupiter_source),
                            token_a,
                            token_b,
                            amount_in,
                            mid_amount,
                            err
                        );
                    }
                }
            }
        }
        Err(err) => warn!(
            "[CROSS_ARB_SKIP] direction={}->Titan token_a={} token_b={} amount_in={} reason={}",
            leg_source_name(jupiter_source),
            token_a,
            token_b,
            amount_in,
            err
        ),
    }

    pick_best_cross_candidate(candidates)
}

async fn execute_cross_aggregator_arb(
    plan: &CrossAggregatorPlan,
    jupiter_client: &JupiterClient,
    titan_builder: &TitanBuilder,
    okx_config: &OkxConfig,
    address: &str,
    jito_dispatcher: &JitoDispatcher,
    fee_plan: CrossFeePlan,
    mode: CrossAggregatorMode,
    instruction_version: Option<InstructionVersion>,
) -> Result<()> {
    let mut execution_opportunity = plan.opportunity.clone();
    let instruction_sets = match (&plan.first_leg_quote, &plan.second_leg_quote) {
        (CrossLegQuote::Titan(titan_quote), CrossLegQuote::Jupiter(jupiter_quote)) => {
            let (titan_quote, jupiter_quote) = if env_bool(
                "TITAN_CROSS_DISABLE_EXEC_REQUOTE",
                false,
            ) {
                (titan_quote.clone(), jupiter_quote.clone())
            } else {
                let fresh_titan_quote = titan_builder
                    .quote_simulated(
                        jupiter_client,
                        &plan.opportunity.token_a,
                        &plan.opportunity.token_b,
                        plan.opportunity.amount_in,
                        okx_config.cross_titan_slippage_bps,
                        instruction_version,
                    )
                    .await?;
                let fresh_mid_amount =
                    titan_quote_out_amount(&fresh_titan_quote).ok_or_else(|| {
                        anyhow!(
                            "Titan requote missing out amount for {}->{} amount={}",
                            plan.opportunity.token_a,
                            plan.opportunity.token_b,
                            plan.opportunity.amount_in
                        )
                    })?;
                if fresh_mid_amount == 0 {
                    info!(
                        "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=execute_requote_zero_mid",
                        plan.opportunity.token_a,
                        plan.opportunity.token_b,
                        plan.opportunity.amount_in
                    );
                    return Ok(());
                }

                let fresh_jupiter_query = build_cross_quote_query(
                    &plan.opportunity.token_b,
                    &plan.opportunity.token_a,
                    fresh_mid_amount,
                    instruction_version,
                    okx_config.cross_aggregator_slippage_bps,
                );
                let fresh_jupiter_quote = jupiter_client.quote(&fresh_jupiter_query).await?;
                let fresh_final_amount =
                    jup_quote_out_amount(&fresh_jupiter_quote).ok_or_else(|| {
                        anyhow!(
                            "Jupiter requote missing out amount for {}->{} amount={}",
                            plan.opportunity.token_b,
                            plan.opportunity.token_a,
                            fresh_mid_amount
                        )
                    })?;
                let fresh_profit = fresh_final_amount as i64 - plan.opportunity.amount_in as i64;
                let fresh_profit_bps = if plan.opportunity.amount_in == 0 {
                    0.0
                } else {
                    fresh_profit as f64 * 10_000.0 / plan.opportunity.amount_in as f64
                };

                info!(
                    "[CROSS_ARB_REQUOTE] direction=Titan->{} token_a={} token_b={} amount_in={} old_mid={} fresh_mid={} old_final={} fresh_final={} old_profit={} fresh_profit={} fresh_profit_bps={:.2}",
                    leg_source_name(plan.opportunity.second_leg),
                    plan.opportunity.token_a,
                    plan.opportunity.token_b,
                    plan.opportunity.amount_in,
                    plan.opportunity.mid_amount,
                    fresh_mid_amount,
                    plan.opportunity.final_amount,
                    fresh_final_amount,
                    plan.opportunity.profit,
                    fresh_profit,
                    fresh_profit_bps
                );

                let min_profit_units = cross_min_profit_units(
                    okx_config,
                    &plan.opportunity.token_a,
                    &plan.opportunity.token_b,
                );
                if cross_profit_units_if_meets_min(fresh_profit, min_profit_units).is_none() {
                    info!(
                        "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=execute_requote_profit_below_min fresh_mid={} fresh_final={} fresh_profit={} min_profit={} fresh_profit_bps={:.2}",
                        plan.opportunity.token_a,
                        plan.opportunity.token_b,
                        plan.opportunity.amount_in,
                        fresh_mid_amount,
                        fresh_final_amount,
                        fresh_profit,
                        min_profit_units,
                        fresh_profit_bps
                    );
                    return Ok(());
                }
                execution_opportunity.mid_amount = fresh_mid_amount;
                execution_opportunity.final_amount = fresh_final_amount;
                execution_opportunity.profit = fresh_profit;
                execution_opportunity.profit_bps = fresh_profit_bps;
                (fresh_titan_quote, fresh_jupiter_quote)
            };

            let (jupiter_ledger_set, jupiter_route_set) =
                fetch_jupiter_ledger_and_route_instruction_sets(
                    jupiter_client,
                    address,
                    jupiter_quote,
                )
                .await?;
            if titan_quote.instructions.is_empty() {
                let (titan_setup_set, titan_swap_set) =
                    build_titan_instruction_sets(titan_builder, address, &titan_quote)?;
                vec![
                    titan_setup_set,
                    jupiter_ledger_set,
                    titan_swap_set,
                    jupiter_route_set,
                ]
            } else {
                let titan_full_set =
                    build_titan_full_instruction_set(titan_builder, address, &titan_quote)?;
                vec![jupiter_ledger_set, titan_full_set, jupiter_route_set]
            }
        }
        (CrossLegQuote::Jupiter(jupiter_quote), CrossLegQuote::Titan(titan_quote)) => {
            let jupiter_first_set =
                fetch_jupiter_instruction_set(jupiter_client, address, jupiter_quote.clone())
                    .await?;
            let (titan_setup_set, titan_swap_set) =
                build_titan_instruction_sets(titan_builder, address, titan_quote)?;
            vec![jupiter_first_set, titan_setup_set, titan_swap_set]
        }
        (CrossLegQuote::Okx, _) | (_, CrossLegQuote::Okx) => anyhow::bail!("OKX leg 已禁用"),
        _ => anyhow::bail!(
            "不支持的 cross leg 顺序: {}->{}",
            leg_source_name(plan.opportunity.first_leg),
            leg_source_name(plan.opportunity.second_leg)
        ),
    };

    if mode == CrossAggregatorMode::InstructionOnly {
        info!(
            "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=mode_instruction_only",
            execution_opportunity.token_a,
            execution_opportunity.token_b,
            execution_opportunity.amount_in
        );
        return Ok(());
    }

    info!(
        "[BUNDLE_BUILD] token_a={} token_b={} first_leg={} second_leg={} jito_tip_lamports={}",
        execution_opportunity.token_a,
        execution_opportunity.token_b,
        leg_source_name(execution_opportunity.first_leg),
        leg_source_name(execution_opportunity.second_leg),
        fee_plan.jito_lamports
    );

    let mut tx_buf = Vec::with_capacity(2048);
    let mut b64_buf = String::with_capacity(2048);
    let swap_req = SwapRequest {
        user_public_key: address.to_string(),
        wrap_and_unwrap_sol: Some(false),
        use_shared_accounts: Some(false),
        skip_user_accounts_rpc_calls: Some(false),
        dynamic_compute_unit_limit: Some(true),
        ..Default::default()
    };
    let Some(signed) = build_swap_tx_from_instruction_sets(
        &instruction_sets,
        &mut tx_buf,
        &mut b64_buf,
        Some(fee_plan.jito_lamports),
        &swap_req,
    )?
    else {
        warn!(
            "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=tx_too_large",
            execution_opportunity.token_a,
            execution_opportunity.token_b,
            execution_opportunity.amount_in
        );
        return Ok(());
    };

    if mode == CrossAggregatorMode::SimulateOnly {
        let sim_results =
            match simulate_signed_transactions_base64(signed.signed_tx_base64s.as_ref()) {
                Ok(results) => results,
                Err(err) => {
                    if env_bool("CROSS_DUMP_SIM_ERROR_TX", false) {
                        for (idx, tx) in signed.signed_tx_base64s.iter().enumerate() {
                            warn!(
                                target: "bundle_debug",
                                "[CROSS_ARB_DEBUG_TX] idx={} base64={}",
                                idx,
                                tx
                            );
                        }
                    }
                    return Err(err);
                }
            };
        let units_consumed: Vec<u64> = sim_results
            .iter()
            .filter_map(|value| value.units_consumed)
            .collect();
        info!(
            "[SIM_TITAN] token_a={} token_b={} amount_in={} tx_count={} units_consumed={:?}",
            execution_opportunity.token_a,
            execution_opportunity.token_b,
            execution_opportunity.amount_in,
            signed.signed_tx_base64s.len(),
            units_consumed
        );
        info!(
            "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=mode_simulate_only",
            execution_opportunity.token_a,
            execution_opportunity.token_b,
            execution_opportunity.amount_in
        );
        return Ok(());
    }

    let manual_titan_first_leg = matches!(&plan.first_leg_quote, CrossLegQuote::Titan(quote) if quote.instructions.is_empty());
    if env_bool("TITAN_CROSS_ENABLE_PRE_SEND_SIM", false)
        && !env_bool("TITAN_CROSS_DISABLE_PRE_SEND_SIM", false)
    {
        match simulate_signed_transactions_base64(signed.signed_tx_base64s.as_ref()) {
            Ok(results) => {
                let units_consumed: Vec<u64> = results
                    .iter()
                    .filter_map(|value| value.units_consumed)
                    .collect();
                info!(
                    "[CROSS_ARB_PRE_SEND_SIM_OK] token_a={} token_b={} amount_in={} tx_count={} units_consumed={:?}",
                    execution_opportunity.token_a,
                    execution_opportunity.token_b,
                    execution_opportunity.amount_in,
                    signed.signed_tx_base64s.len(),
                    units_consumed
                );
            }
            Err(err) => {
                if env_bool("CROSS_DUMP_SIM_ERROR_TX", false) {
                    for (idx, tx) in signed.signed_tx_base64s.iter().enumerate() {
                        warn!(
                            target: "bundle_debug",
                            "[CROSS_ARB_DEBUG_TX] idx={} base64={}",
                            idx,
                            tx
                        );
                    }
                }
                if manual_titan_first_leg {
                    mark_titan_manual_route_failure(
                        &execution_opportunity.token_a,
                        &execution_opportunity.token_b,
                        "pre_send_sim_failed",
                    );
                }
                warn!(
                    target: "bundle_error",
                    "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=pre_send_sim_failed error={:#}",
                    execution_opportunity.token_a,
                    execution_opportunity.token_b,
                    execution_opportunity.amount_in,
                    err
                );
                return Ok(());
            }
        }
    }

    debug!(
        "[SEND_BUNDLE] token_a={} token_b={} amount_in={} profit={} profit_bps={:.2} signatures={}",
        execution_opportunity.token_a,
        execution_opportunity.token_b,
        execution_opportunity.amount_in,
        execution_opportunity.profit,
        execution_opportunity.profit_bps,
        signed.signatures
    );

    let request = Arc::new(JitoRequest {
        txs: Arc::clone(&signed.signed_tx_base64s),
        label: format!(
            "titan_cross:{}->{}:{}->{}",
            leg_source_name(execution_opportunity.first_leg),
            leg_source_name(execution_opportunity.second_leg),
            execution_opportunity.token_a,
            execution_opportunity.token_b
        ),
        signatures: signed.signatures.clone(),
        num: execution_opportunity.amount_in,
        output_value: execution_opportunity.final_amount,
        fee: fee_plan
            .basic_fee_units
            .saturating_add(fee_plan.jito_fee_units),
        jito_fee: fee_plan.jito_lamports,
    });

    if let Err(err) = jito_dispatcher.try_send(Arc::clone(&request)) {
        match err {
            TrySendError::Full(job) => error!(
                target: "bundle_error",
                "[BUNDLE_QUEUE_FULL] signatures={} num={} output_value={} fee={} jito_fee={}",
                job.signatures, job.num, job.output_value, job.fee, job.jito_fee
            ),
            TrySendError::Closed(job) => error!(
                target: "bundle_error",
                "[BUNDLE_QUEUE_CLOSED] signatures={} num={} output_value={} fee={} jito_fee={}",
                job.signatures, job.num, job.output_value, job.fee, job.jito_fee
            ),
        }
    }

    Ok(())
}

const ROUTE_DISCRIMINATOR: [u8; 8] = [229, 23, 203, 151, 122, 227, 173, 42];
const TAIL_LEN: usize = 8 + 8 + 2 + 1; // 19

fn patch_jupiter_route_amounts_b64(
    data_b64: &str,
    new_in_amount: u64,
    new_out_amount: u64,
    slippage_bps: u16,
) -> Option<String> {
    let mut data = general_purpose::STANDARD.decode(data_b64).ok()?;

    // 1) 基本长度检查
    if data.len() < 8 + TAIL_LEN {
        return None;
    }

    // 2) 必须是 route discriminator
    if data[0..8] != ROUTE_DISCRIMINATOR {
        return None;
    }

    // 3) 直接改尾巴：最后 19 字节 = in(8) + out(8) + slippage(2) + fee(1)
    let tail_start = data.len() - TAIL_LEN;

    // 4) 写入新值
    data[tail_start..tail_start + 8].copy_from_slice(&new_in_amount.to_le_bytes());
    data[tail_start + 8..tail_start + 16].copy_from_slice(&new_out_amount.to_le_bytes());
    data[tail_start + 16..tail_start + 18].copy_from_slice(&slippage_bps.to_le_bytes());

    Some(general_purpose::STANDARD.encode(&data))
}

/// 根据 swap 构建模式和 jito 模式，
/// 配置 swap 请求并返回是否需要单独使用 jito tip
pub fn apply_swap_and_jito_mode(
    swap_req: &mut SwapRequest,
    swap_build_mode: SwapBuildMode,
    jito_mode: JitoMode,
    quote_resp: QuoteResponse,
    jito_fee: u64,
) -> Option<u64> {
    // 1. 统一设置 quote_response（与你当前逻辑一致）
    swap_req.quote_response = Some(quote_resp);

    // 2. 根据组合处理
    match (swap_build_mode, jito_mode) {
        (SwapBuildMode::Instructions, JitoMode::Enabled) => {
            // instruction + jito
            Some(jito_fee)
        }
        (SwapBuildMode::Instructions, JitoMode::Disabled) => {
            // instruction，不用 jito
            swap_req.prioritization_fee_lamports = Some(
                PrioritizationFeeLamports::JitoTipLamports(JitoTipLamports {
                    jito_tip_lamports: jito_fee,
                }),
            );
            None
        }
        (SwapBuildMode::Swap, JitoMode::Enabled) => {
            // swap + jito（如果你支持这种组合）
            swap_req.prioritization_fee_lamports = Some(
                PrioritizationFeeLamports::JitoTipLamports(JitoTipLamports {
                    jito_tip_lamports: jito_fee,
                }),
            );
            warn!("如果使用这个，你需要两笔交易, 默认调整为, api返回jito交易");
            None
        }
        (SwapBuildMode::Swap, JitoMode::Disabled) => {
            // 纯 swap
            swap_req.prioritization_fee_lamports = Some(
                PrioritizationFeeLamports::JitoTipLamports(JitoTipLamports {
                    jito_tip_lamports: jito_fee,
                }),
            );
            None
        }
    }
}

/// 构建双向 quote 查询（A→?、?→A）以及基础 swap 请求
pub fn build_quote_and_swap_requests(
    token_a: &str,
    address: String,
    single_hop: bool,
    instruction_version: Option<InstructionVersion>,
    restrict_intermediate_tokens: Option<bool>,
    jupiter_slippage_bps: u16,
) -> (QuoteQuery, QuoteQuery, SwapRequest) {
    let _for_jito_bundle = Some(true);

    // A -> ?
    let quote_query1 = QuoteQuery {
        input_mint: token_a.to_string(),
        output_mint: String::new(),
        amount: 0,
        // for_jito_bundle,
        slippage_bps: Some(jupiter_slippage_bps),
        only_direct_routes: Some(single_hop),
        max_accounts: Some(32),
        instruction_version,
        restrict_intermediate_tokens,
        // support_dynamic_intermediate_tokens: Some(true),
        ..Default::default()
    };

    // ? -> A
    let quote_query2 = QuoteQuery {
        input_mint: String::new(),
        output_mint: token_a.to_string(),
        amount: 0,
        // for_jito_bundle,
        slippage_bps: Some(jupiter_slippage_bps),
        only_direct_routes: Some(single_hop),
        max_accounts: Some(32),
        instruction_version,
        restrict_intermediate_tokens,
        // support_dynamic_intermediate_tokens: Some(true),
        ..Default::default()
    };

    // swap 请求基础配置
    let swap_req = SwapRequest {
        user_public_key: address,
        wrap_and_unwrap_sol: Some(false),
        use_shared_accounts: Some(false),
        skip_user_accounts_rpc_calls: Some(false),
        quote_response: None,
        dynamic_compute_unit_limit: Some(true),
        prioritization_fee_lamports: None,
        ..Default::default()
    };

    (quote_query1, quote_query2, swap_req)
}

async fn prefilter_token_x_by_liquidity(
    client: &JupiterClient,
    quote_query1: &mut QuoteQuery,
    token_x_list: &[String],
    _min: f64,
    max: f64,
    output_decimals: u8,
    input_decimals: u8,
) -> Result<Vec<String>> {
    // 关键优化：用最大金额预检，确保大额交易时token有足够流动性
    let precheck_amount = match random_amount_checked(max, max, output_decimals, input_decimals) {
        Some(value) => value,
        None => return Err(anyhow!("预检金额转换失败")),
    };

    info!(
        "预过滤 {} 个token，使用最大金额 {} 进行流动性检查",
        token_x_list.len(),
        precheck_amount
    );

    // 并发预检所有token，大幅提速
    let mut tasks = Vec::with_capacity(token_x_list.len());
    for token_x in token_x_list.iter() {
        let mut query = quote_query1.clone();
        query.output_mint = token_x.clone();
        query.amount = precheck_amount;
        let client_clone = client.clone();

        tasks.push(tokio::spawn(async move {
            match client_clone.quote(&query).await {
                Ok(resp) => {
                    if let Ok(amount) = resp.out_amount.parse::<u64>() {
                        if amount > 0 {
                            return Some(query.output_mint);
                        }
                    }
                }
                Err(_) => {}
            }
            None
        }));
    }

    let mut filtered_token_x: Vec<String> = Vec::with_capacity(token_x_list.len());
    for task in tasks {
        if let Ok(Some(token)) = task.await {
            filtered_token_x.push(token);
        }
    }

    info!(
        "预过滤完成，保留 {} 个有流动性的token",
        filtered_token_x.len()
    );
    Ok(filtered_token_x)
}

/// 主函数运行
pub async fn run(
    swap: SwapConfig,
    api: ApiConfig,
    dynamic_jito_tip: DynamicJitoConfig,
    okx_config: OkxConfig,
) -> Result<()> {
    let SwapConfig {
        tag,
        token_a,
        token_x,
        single_hop,
        instruction_version,
        restrict_intermediate_tokens,
        jupiter_slippage_bps,
        amount_config,
        is_native_sol,
    } = swap;
    let mut token_x_list: Vec<String> = token_x.into_iter().filter(|s| s != &token_a).collect();
    if token_x_list.is_empty() {
        return Err(anyhow!("token_x 为空或仅包含 token_a"));
    }
    let tag_label = tag.as_deref().unwrap_or("swap");
    trace!(
        tag = %tag_label,
        token_a = %token_a,
        token_x_list = ?token_x_list,
        single_hop,
        jupiter_slippage_bps,
        is_native_sol,
        "加载 swap 配置"
    );

    let AmountConfig {
        min,
        max,
        output_decimals,
        input_decimals,
    } = amount_config;

    let DynamicJitoConfig {
        jito_enable,
        min_ratio,
        max_ratio,
        jito_tip_sol,
        worker_count,
        queue_per_worker,
    } = dynamic_jito_tip;

    if !is_native_sol && output_decimals > 6 {
        panic!(
            "不支持非 WSOL 且小数位数大于 6 的输出代币：decimals={}",
            output_decimals
        );
    }

    // 示例：使用 Metis API 获取报价并发起 swap / swap-instructions 请求（API 参数来自配置文件）
    let base_url = api.base_url.as_str();
    let jupiter_source = aggregator_leg_source(base_url);
    let pool_max_idle = api.pool_max_idle_per_host;
    let api_timeout_secs = api.timeout_secs;
    debug!(%base_url, pool_max_idle, "初始化 API 客户端");
    let client = JupiterClient::with_pool(base_url, pool_max_idle, api_timeout_secs)?;
    let titan_builder = if okx_config.okx_enabled && okx_config.cross_aggregator_enabled {
        let builder = TitanBuilder::from_env();
        if builder.has_route_source() {
            Some(builder)
        } else {
            warn!(
                "[TITAN_ROUTE] disabled reason=no_realtime_titan_route_source; set TITAN_WS_URL/TITAN_AUTH_BEARER or clear TITAN_DISABLE_BUILTIN_ROUTES"
            );
            None
        }
    } else {
        None
    };
    let uuid_pool = Arc::new(JitoUuidPool::new(
        JITO_MAINNET_HTTP_ENDPOINTS
            .iter()
            .map(|s| s.to_string())
            .collect(),
        JITO_UUIDS,
        env_usize("JITO_POOL_MAX_IDLE_PER_HOST", 8),
        env_u64("JITO_HTTP_TIMEOUT_SECS", 30),
        "/api/v1/bundles",
        jito_dispatch_mode_from_env(),
    )?);
    let jito_dispatcher =
        JitoDispatcher::new(Arc::clone(&uuid_pool), worker_count, queue_per_worker);

    let address = get_address();
    let basic_fee: u64 = SOL_BASE_FEE_LAMPORTS;
    let basic_fee_sol: f64 = units_to_amount(basic_fee, 9);
    let jito_lamports = amount_to_units(jito_tip_sol, 9);
    let min_jito_tip_lamports =
        env_u64("JITO_MIN_TIP_LAMPORTS", jito_lamports).max(MIN_JITO_TIP_LAMPORTS);
    let total_fee_lamports: u64 = basic_fee + jito_lamports;
    let total_handling_fee_sol: f64 = units_to_amount(total_fee_lamports, 9);

    let fee_add_strategy = match (is_native_sol, jito_enable) {
        (true, true) => FeeAdd::Const(basic_fee),
        (true, false) => FeeAdd::Const(total_fee_lamports),
        (false, true) => FeeAdd::FromSol(basic_fee_sol),
        (false, false) => FeeAdd::FromSol(total_handling_fee_sol),
    };

    trace!(
        "fee_calc | address={} | basic_fee_sol={} | jito_tip_sol={} | \
        basic_fee_lamports={} | jito_lamports={} | total_fee_lamports={} | total_fee_sol={}",
        address,
        basic_fee_sol,
        jito_tip_sol,
        basic_fee,
        jito_lamports,
        total_fee_lamports,
        total_handling_fee_sol,
    );

    let mut tx_buf: Vec<u8> = Vec::with_capacity(2048);
    let mut b64_buf: String = String::with_capacity(2048);
    let mut tip_tx_buf: Vec<u8> = Vec::with_capacity(256);
    let mut tip_b64_buf: String = String::with_capacity(512);

    let redis_url = "redis://:123456@127.0.0.1:6379";
    let redis_prefix = "jup:swapix";
    let redis_ttl_secs = 300;
    let mut cache = RedisSwapCache::new(redis_url, redis_prefix, redis_ttl_secs)
        .await
        .expect("Redis 缓存初始化失败");

    let instruction_version = Some(instruction_version);
    let restrict_intermediate_tokens = Some(restrict_intermediate_tokens);
    let (quote_query1, quote_query2, mut swap_req) = build_quote_and_swap_requests(
        &token_a,
        address.to_string(),
        single_hop,
        instruction_version,
        restrict_intermediate_tokens,
        jupiter_slippage_bps,
    );

    let quote_query1 = Arc::new(quote_query1);
    let quote_query2 = Arc::new(quote_query2);

    let cswap_build_mode = SwapBuildMode::Instructions;
    let jito_mode = JitoMode::Enabled;
    let jupiter_roundtrip_enabled = !okx_config.cross_aggregator_enabled;

    token_x_list = prefilter_token_x_by_liquidity(
        &client,
        &mut quote_query1.as_ref().clone(),
        &token_x_list,
        min,
        max,
        output_decimals,
        input_decimals,
    )
    .await?;
    if token_x_list.is_empty() {
        return Err(anyhow!("token_x 列表已耗尽（预检失败）"));
    }

    info!("并发扫描模式：同时检查 {} 个token", token_x_list.len());
    let mut scan_iterations: u64 = 0;
    let cross_scan_delay_ms = env_u64("CROSS_SCAN_DELAY_MS", 0);
    let cross_route_check_timeout_ms = env_u64("CROSS_ROUTE_CHECK_TIMEOUT_MS", 2_500);

    loop {
        scan_iterations = scan_iterations.wrapping_add(1);
        let current_amount = match random_amount_checked(min, max, output_decimals, input_decimals)
        {
            Some(value) => value,
            None => return Err(anyhow!("金额转换失败")),
        };
        if okx_config.cross_aggregator_enabled
            && (scan_iterations == 1 || scan_iterations % 100 == 0)
        {
            info!(
                "[CROSS_ARB_SCAN] iteration={} amount_in={} token_count={} standalone_jupiter={}",
                scan_iterations,
                current_amount,
                token_x_list.len(),
                jupiter_roundtrip_enabled
            );
        }
        // info!("使用随机金额进行套利: {} ({:.2} USDC) [范围: {:.2} - {:.2} USDC]", current_amount, current_amount as f64 / 1_000_000.0, min, max);

        // 优化：分批并发，避免瞬间28个请求造成排队
        const BATCH_SIZE: usize = 16;
        let mut all_results = Vec::with_capacity(token_x_list.len());

        if jupiter_roundtrip_enabled {
            for chunk in token_x_list.chunks(BATCH_SIZE) {
                let mut tasks = Vec::with_capacity(chunk.len());

                for token_x in chunk {
                    let q1 = quote_query1.as_ref().clone();
                    let q2 = quote_query2.as_ref().clone();

                    let client_clone = client.clone();
                    let token_clone = token_x.clone();

                    tasks.push(tokio::spawn(async move {
                        let (quote1, quote2) =
                            quote_roundtrip(&client_clone, &q1, &q2, &token_clone, current_amount)
                                .await
                                .ok()?;
                        Some((token_clone, quote1, quote2))
                    }));
                }

                for task in tasks {
                    if let Ok(Some(result)) = task.await {
                        all_results.push(result);
                    }
                }
            }
        } else {
            debug!(
                "[JUP_ROUNDTRIP_SKIP] amount_in={} reason=cross_aggregator_enabled",
                current_amount
            );
        }

        // 处理所有套利机会
        for (token_x_current, _scan_quote_resp1, quote_resp2) in all_results {
            let num = current_amount;

            let fee_add = match fee_add_strategy {
                FeeAdd::Const(value) => value,
                FeeAdd::FromSol(value) => basic_fee_sol_to_usdc_units(value),
            };
            let fee = num + fee_add;

            let mut output_value: u64 = match quote_resp2.out_amount.parse() {
                Ok(value) => value,
                Err(err) => {
                    warn!(error = %err, out_amount = %quote_resp2.out_amount, "quote2 out_amount 解析失败");
                    continue;
                }
            };

            if output_value <= fee {
                continue;
            }

            let (mut quote_resp1, quote_resp2) = match quote_roundtrip(
                &client,
                quote_query1.as_ref(),
                quote_query2.as_ref(),
                &token_x_current,
                num,
            )
            .await
            {
                Ok((fresh_quote1, fresh_quote2)) => {
                    let fresh_output_value: u64 = match fresh_quote2.out_amount.parse() {
                        Ok(value) => value,
                        Err(err) => {
                            warn!(
                                error = %err,
                                out_amount = %fresh_quote2.out_amount,
                                token = %token_x_current,
                                amount_in = num,
                                "[ARB_SKIP] reason=requote_out_amount_parse_failed"
                            );
                            continue;
                        }
                    };
                    if fresh_output_value <= fee {
                        info!(
                            "[ARB_SKIP] token={} amount_in={} reason=requote_not_profitable scan_out={} fresh_out={} fee={}",
                            token_x_current,
                            num,
                            output_value,
                            fresh_output_value,
                            fee
                        );
                        continue;
                    }
                    if fresh_output_value != output_value {
                        info!(
                            "[ARB_REQUOTE] token={} amount_in={} scan_out={} fresh_out={} delta={}",
                            token_x_current,
                            num,
                            output_value,
                            fresh_output_value,
                            fresh_output_value as i128 - output_value as i128
                        );
                    }
                    output_value = fresh_output_value;
                    (fresh_quote1, fresh_quote2)
                }
                Err(err) => {
                    warn!(
                        error = %err,
                        token = %token_x_current,
                        amount_in = num,
                        "[ARB_SKIP] reason=requote_failed"
                    );
                    continue;
                }
            };

            let profit_raw = output_value - fee;
            let profit_bps = profit_raw as f64 * 10_000.0 / num as f64;

            // 发现套利机会，立即处理
            let profit_pct = profit_bps / 100.0;
            info!(
                "✓ 套利机会 [{}] | 利润: {} ({:.4}%) | 输入: {:.2} USDC",
                &token_x_current[..8],
                profit_raw,
                profit_pct,
                num as f64 / 1_000_000.0
            );

            // 路由跳数检查
            let total_hops = quote_resp1.route_plan.len() + quote_resp2.route_plan.len();
            if total_hops > 10 {
                continue;
            }

            // 代币维度毛利润
            let profit_token_units = output_value - fee;

            // ── 先算 jito_fee，再设 threshold ──
            // jito_fee: 实际给验证者的 SOL lamports
            // tip_threshold_add: 加到 other_amount_threshold 的代币单位数
            //   SOL模式 = jito_fee（同维度）
            //   USDC模式 = tip_budget_usdc（USDC维度的tip预算，不经过反算）
            let (jito_fee, tip_threshold_add) = if jito_enable {
                if profit_token_units == 0 {
                    continue;
                }

                if is_native_sol {
                    // ── SOL 套利：利润和费用同维度，直接算 ──
                    let available = profit_token_units.saturating_sub(basic_fee);
                    if available == 0 {
                        continue;
                    }

                    let (jito_fee, pct) = random_fee_with_ratio(available, min_ratio, max_ratio);
                    let final_jito_fee = jito_fee.max(1000); // Jito 最低 1000 lamports

                    if profit_token_units <= final_jito_fee + basic_fee {
                        continue;
                    }

                    info!(
                        "Jito(SOL) | profit={} | jito={} | net={} | {:.1}%",
                        profit_token_units,
                        final_jito_fee,
                        profit_token_units - final_jito_fee - basic_fee,
                        pct * 100.0
                    );
                    (final_jito_fee, final_jito_fee)
                } else {
                    // ── 非SOL套利（如 USDC）：动态 tip ──
                    let sol_price = get_sol_price();
                    let safe_price = if sol_price < 10.0 || sol_price > 1000.0 {
                        warn!("SOL价格异常({:.2})，使用fallback $150", sol_price);
                        150.0
                    } else {
                        sol_price
                    };

                    let basic_fee_usdc_units =
                        amount_to_units(units_to_amount(basic_fee, 9) * safe_price, 6);
                    let available = profit_token_units.saturating_sub(basic_fee_usdc_units);
                    if available == 0 {
                        continue;
                    }

                    let (tip_budget_usdc, pct) =
                        random_fee_with_ratio(available, min_ratio, max_ratio);
                    if tip_budget_usdc == 0 {
                        continue;
                    }

                    let tip_sol = units_to_amount(tip_budget_usdc, 6) / safe_price;
                    let tip_lamports = amount_to_units(tip_sol, 9);
                    let final_jito_fee = tip_lamports.max(1000); // Jito 最低 1000 lamports

                    let net_usdc = available.saturating_sub(tip_budget_usdc);
                    if net_usdc == 0 {
                        continue;
                    }

                    info!(
                        "Jito(USDC) | profit={} u | tip={} u | jito={} lam | net≈{} u | {:.1}% | P={:.1}",
                        profit_token_units, tip_budget_usdc, final_jito_fee,
                        net_usdc, pct * 100.0, safe_price
                    );
                    // tip_budget_usdc 是 USDC 维度，直接加到 threshold
                    (final_jito_fee, tip_budget_usdc)
                }
            } else {
                (0u64, 0u64)
            };

            // threshold = 输入金额 + basic_fee等值 + tip预算(代币维度)
            // 链上 swap 输出必须 ≥ threshold，保证即使价格波动，
            // 实际到手的利润仍能覆盖 jito tip 成本
            let threshold = fee + tip_threshold_add;
            let threshold_s = threshold.to_string();

            quote_resp1.output_mint = quote_resp2.output_mint;
            quote_resp1.out_amount = threshold_s.clone();
            quote_resp1.other_amount_threshold = threshold_s;
            quote_resp1.price_impact_pct = "0".to_string();
            quote_resp1.slippage_bps = jupiter_slippage_bps;

            quote_resp1.route_plan.reserve(quote_resp2.route_plan.len());
            quote_resp1.route_plan.extend(quote_resp2.route_plan);
            let split_tip_bundle = false;

            let jito_tip_lamports = apply_swap_and_jito_mode(
                &mut swap_req,
                cswap_build_mode,
                jito_mode,
                quote_resp1,
                jito_fee,
            );

            trace!("构造 swap 请求 {:#?}", swap_req);
            let inline_jito_tip_lamports = if split_tip_bundle {
                None
            } else {
                jito_tip_lamports
            };

            let Some(mut signed) = swap_or_swap_instructions(
                &client,
                &swap_req,
                &mut tx_buf,
                &mut b64_buf,
                inline_jito_tip_lamports,
                SwapBuildMode::Instructions,
                &mut cache,
            )
            .await
            else {
                continue; // 或 continue（如果你在循环里）
            };

            if split_tip_bundle {
                let tip_lamports = jito_tip_lamports.unwrap_or(jito_fee);
                let tip_tx =
                    match build_tip_transfer_tx(&mut tip_tx_buf, &mut tip_b64_buf, tip_lamports) {
                        Ok(Some(result)) => result,
                        Ok(None) => {
                            warn!("独立 tip 交易过大，跳过本轮");
                            continue;
                        }
                        Err(err) => {
                            warn!(
                                error = ?err,
                                error_chain = %format!("{:#}", err),
                                "构建独立 tip 交易失败，跳过本轮"
                            );
                            continue;
                        }
                    };

                let mut bundle_txs = Vec::with_capacity(
                    signed.signed_tx_base64s.len() + tip_tx.signed_tx_base64s.len(),
                );
                bundle_txs.extend(tip_tx.signed_tx_base64s.iter().cloned());
                bundle_txs.extend(signed.signed_tx_base64s.iter().cloned());

                signed = SignedSwapResult {
                    signatures: format!("{},{}", tip_tx.signatures, signed.signatures),
                    signed_tx_base64s: Arc::new(bundle_txs),
                };

                info!("使用分离式 Jito bundle: TX1=tip, TX2=swap");
            }

            info!("✓ 签名完成: {}", signed.signatures);
            let request = Arc::new(JitoRequest {
                txs: Arc::clone(&signed.signed_tx_base64s),
                label: format!("jupiter_roundtrip:{}", token_x_current),
                signatures: signed.signatures.clone(),
                num,
                output_value,
                fee,
                jito_fee,
            });

            info!(
                "[SEND_BUNDLE] mode=jupiter_roundtrip token={} amount_in={} output_value={} fee={} jito_fee={} signatures={}",
                token_x_current,
                num,
                output_value,
                fee,
                jito_fee,
                signed.signatures
            );

            if let Err(err) = jito_dispatcher.try_send(Arc::clone(&request)) {
                match err {
                    TrySendError::Full(job) => warn!(
                        "jito dispatcher 满载，丢弃任务 num={} output_value={} fee={} jito_fee={}",
                        job.num, job.output_value, job.fee, job.jito_fee
                    ),
                    TrySendError::Closed(job) => error!(
                        "jito dispatcher 已关闭，无法发送 num={} output_value={} fee={} jito_fee={}",
                        job.num, job.output_value, job.fee, job.jito_fee
                    ),
                }
            }
        }

        if let Some(titan_builder) = titan_builder.as_ref() {
            for chunk in token_x_list.chunks(BATCH_SIZE) {
                let mut tasks = FuturesUnordered::new();

                for token_x in chunk {
                    let titan_builder = titan_builder.clone();
                    let jupiter_client = client.clone();
                    let okx_config = okx_config.clone();
                    let token_a = token_a.clone();
                    let token_b = token_x.clone();
                    let instruction_version = instruction_version;
                    let route_check_timeout =
                        TokioDuration::from_millis(cross_route_check_timeout_ms);
                    tasks.push(tokio::spawn(async move {
                        match tokio::time::timeout(
                            route_check_timeout,
                            check_cross_aggregator_arb(
                                &titan_builder,
                                &jupiter_client,
                                &okx_config,
                                okx_config.cross_aggregator_mode,
                                jupiter_source,
                                instruction_version,
                                &token_a,
                                &token_b,
                                current_amount,
                            ),
                        )
                        .await
                        {
                            Ok(result) => result,
                            Err(_) => {
                                debug!(
                                    "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=route_check_timeout timeout_ms={}",
                                    token_a,
                                    token_b,
                                    current_amount,
                                    route_check_timeout.as_millis()
                                );
                                None
                            }
                        }
                    }));
                }

                while let Some(task_result) = tasks.next().await {
                    let Ok(Some(plan)) = task_result else {
                        continue;
                    };

                    let min_profit_units = cross_min_profit_units(
                        &okx_config,
                        &plan.opportunity.token_a,
                        &plan.opportunity.token_b,
                    );
                    let gross_profit_units =
                        cross_profit_units_if_meets_min(plan.opportunity.profit, min_profit_units);
                    let fee_plan = if jito_enable {
                        let Some(gross_profit_units) = gross_profit_units else {
                            info!(
                                "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=profit_below_min profit={} min_profit={}",
                                plan.opportunity.token_a,
                                plan.opportunity.token_b,
                                plan.opportunity.amount_in,
                                plan.opportunity.profit,
                                min_profit_units
                            );
                            continue;
                        };
                        match compute_cross_jito_fee(
                            gross_profit_units,
                            is_native_sol,
                            basic_fee,
                            min_jito_tip_lamports,
                            min_ratio,
                            max_ratio,
                        ) {
                            Some(value) => value,
                            None => {
                                let fallback_tip = min_jito_tip_lamports;
                                let basic_fee_units =
                                    cross_sol_fee_to_profit_units(basic_fee, is_native_sol);
                                let jito_fee_units =
                                    cross_sol_fee_to_profit_units(fallback_tip, is_native_sol);
                                let net_profit_units = gross_profit_units
                                    .saturating_sub(basic_fee_units)
                                    .saturating_sub(jito_fee_units);
                                debug!(
                                    "[CROSS_ARB_TIP_FALLBACK] token_a={} token_b={} amount_in={} profit={} reason=use_static_jito_tip jito_fee={} net_profit={}",
                                    plan.opportunity.token_a,
                                    plan.opportunity.token_b,
                                    plan.opportunity.amount_in,
                                    plan.opportunity.profit,
                                    fallback_tip,
                                    net_profit_units
                                );
                                CrossFeePlan {
                                    jito_lamports: fallback_tip,
                                    basic_fee_units,
                                    jito_fee_units,
                                    net_profit_units,
                                }
                            }
                        }
                    } else {
                        let gross_profit_units = match gross_profit_units {
                            Some(value) => value,
                            None => {
                                info!(
                                    "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=profit_below_min profit={} min_profit={}",
                                    plan.opportunity.token_a,
                                    plan.opportunity.token_b,
                                    plan.opportunity.amount_in,
                                    plan.opportunity.profit,
                                    min_profit_units
                                );
                                continue;
                            }
                        };
                        let basic_fee_units =
                            cross_sol_fee_to_profit_units(basic_fee, is_native_sol);
                        CrossFeePlan {
                            jito_lamports: 0,
                            basic_fee_units,
                            jito_fee_units: 0,
                            net_profit_units: gross_profit_units.saturating_sub(basic_fee_units),
                        }
                    };

                    if okx_config.cross_aggregator_mode == CrossAggregatorMode::QuoteOnly {
                        info!(
                            "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=mode_quote_only",
                            plan.opportunity.token_a,
                            plan.opportunity.token_b,
                            plan.opportunity.amount_in
                        );
                        continue;
                    }

                    if let Err(err) = execute_cross_aggregator_arb(
                        &plan,
                        &client,
                        titan_builder,
                        &okx_config,
                        address.as_str(),
                        &jito_dispatcher,
                        fee_plan,
                        okx_config.cross_aggregator_mode,
                        instruction_version,
                    )
                    .await
                    {
                        warn!(
                            error = %err,
                            "[CROSS_ARB_SKIP] token_a={} token_b={} amount_in={} reason=execution_failed",
                            plan.opportunity.token_a,
                            plan.opportunity.token_b,
                            plan.opportunity.amount_in
                        );
                    }
                }
            }
        }

        if cross_scan_delay_ms == 0 {
            tokio::task::yield_now().await;
        } else {
            tokio_sleep(TokioDuration::from_millis(cross_scan_delay_ms)).await;
        }
    }
}
