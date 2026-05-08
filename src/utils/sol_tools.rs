use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use anyhow::{bail, Context, Result};
use arc_swap::{ArcSwap, ArcSwapOption};
use once_cell::sync::{Lazy, OnceCell};

use solana_rpc_client::rpc_client::RpcClient;
use solana_sdk::{hash::Hash, pubkey::Pubkey, signature::Keypair, signer::Signer};

use crate::state::STATIC_BS58_SECRET;

/// 全局钱包（Arc 包裹的 Keypair）
pub static GLOBAL_WALLET: Lazy<Arc<Keypair>> = Lazy::new(|| {
    let keypair =
        keypair_from_base58(STATIC_BS58_SECRET).expect("初始化全局钱包失败，请检查 bs58 私钥");
    Arc::new(keypair)
});

static RPC_ENDPOINTS: OnceCell<Vec<(String, u32)>> = OnceCell::new();
static RPC_CLIENTS: OnceCell<ArcSwap<WeightedClients>> = OnceCell::new();
static RPC_INDEX: AtomicUsize = AtomicUsize::new(0);
static RPC_REFRESH_STARTED: AtomicBool = AtomicBool::new(false);
static RPC_TIMEOUT: OnceCell<Duration> = OnceCell::new();
static GLOBAL_BLOCKHASH: OnceCell<ArcSwapOption<BlockhashSnapshot>> = OnceCell::new();
static BLOCKHASH_REFRESH_STARTED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct BlockhashSnapshot {
    hash: Hash,
    slot: u64,
}

#[derive(Clone)]
struct WeightedClients {
    clients: Vec<Arc<RpcClient>>,
    prefix_weights: Vec<u32>,
    total_weight: u32,
}

impl WeightedClients {
    fn empty() -> Self {
        Self {
            clients: Vec::new(),
            prefix_weights: Vec::new(),
            total_weight: 0,
        }
    }
}

fn global_blockhash() -> &'static ArcSwapOption<BlockhashSnapshot> {
    GLOBAL_BLOCKHASH.get_or_init(|| ArcSwapOption::from(None))
}

pub fn get_address() -> Arc<String> {
    GLOBAL_WALLET.pubkey().to_string().into()
}

pub fn get_pubkey() -> Pubkey {
    GLOBAL_WALLET.pubkey()
}

/// 获取全局钱包引用
pub fn global_wallet_ref() -> &'static Keypair {
    &GLOBAL_WALLET
}

/// 获取全局钱包（返回 Arc 克隆）
#[allow(dead_code)]
pub fn global_wallet() -> Arc<Keypair> {
    Arc::clone(&GLOBAL_WALLET)
}

/// 初始化 RPC 客户端池（仅允许初始化一次）
pub fn init_rpc_clients(
    endpoints: Vec<(String, u32)>,
    refresh_interval_secs: u64,
    timeout_secs: u64,
) -> Result<()> {
    let endpoints: Vec<(String, u32)> = endpoints
        .into_iter()
        .map(|(url, weight)| (url.trim().to_string(), weight))
        .filter(|(url, weight)| !url.is_empty() && *weight > 0)
        .collect();
    if endpoints.is_empty() {
        bail!("rpc endpoints 列表为空");
    }
    if RPC_ENDPOINTS.set(endpoints.clone()).is_err() {
        bail!("rpc 客户端已初始化");
    }
    let _ = RPC_TIMEOUT.set(Duration::from_secs(timeout_secs.max(1)));
    let clients = build_available_clients(&endpoints);
    if clients.total_weight == 0 {
        bail!("没有可用的 rpc url");
    }
    let client_swap = ArcSwap::from_pointee(clients);
    if RPC_CLIENTS.set(client_swap).is_err() {
        bail!("rpc 客户端已初始化");
    }
    RPC_INDEX.store(0, Ordering::Relaxed);
    start_rpc_client_refresher(refresh_interval_secs);
    Ok(())
}

/// 获取一个 RPC 客户端（轮询）
pub fn get_rpc_client() -> Result<Arc<RpcClient>> {
    let clients = RPC_CLIENTS
        .get()
        .ok_or_else(|| anyhow::anyhow!("rpc 客户端未初始化"))?;
    let snapshot = clients.load();
    if snapshot.total_weight == 0 || snapshot.clients.is_empty() {
        bail!("rpc 客户端列表为空");
    }
    let ticket = (RPC_INDEX.fetch_add(1, Ordering::Relaxed) as u32) % snapshot.total_weight;
    let mut idx = 0;
    for (i, end) in snapshot.prefix_weights.iter().enumerate() {
        if ticket < *end {
            idx = i;
            break;
        }
    }
    Ok(Arc::clone(&snapshot.clients[idx]))
}

/// 启动后台刷新任务（每 interval_secs 秒更新一次最新 blockhash）
pub fn start_blockhash_refresher(interval_secs: u64) -> Result<()> {
    if BLOCKHASH_REFRESH_STARTED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let _ = global_blockhash();
    if let Ok(rpc) = get_rpc_client() {
        let commitment = rpc.commitment();
        if let Ok((hash, slot)) = rpc.get_latest_blockhash_with_commitment(commitment) {
            global_blockhash().store(Some(Arc::new(BlockhashSnapshot { hash, slot })));
        }
    }
    let interval = Duration::from_secs(interval_secs);
    let retry_delay = Duration::from_secs(1);
    tokio::spawn(async move {
        loop {
            let mut fetched_ok = false;
            if let Ok(rpc) = get_rpc_client() {
                let rpc_clone = Arc::clone(&rpc);
                let fetched = tokio::task::spawn_blocking(move || {
                    let commitment = rpc_clone.commitment();
                    rpc_clone.get_latest_blockhash_with_commitment(commitment)
                })
                .await;
                if let Ok(Ok((hash, slot))) = fetched {
                    global_blockhash().store(Some(Arc::new(BlockhashSnapshot { hash, slot })));
                    fetched_ok = true;
                }
            }
            if fetched_ok {
                tokio::time::sleep(interval).await;
            } else {
                tokio::time::sleep(retry_delay).await;
            }
        }
    });
    Ok(())
}

fn start_rpc_client_refresher(refresh_interval_secs: u64) {
    if RPC_REFRESH_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let interval = Duration::from_secs(refresh_interval_secs.max(1));
    tokio::spawn(async move {
        loop {
            let Some(endpoints) = RPC_ENDPOINTS.get() else {
                tokio::time::sleep(interval).await;
                continue;
            };
            let endpoints = endpoints.clone();
            let updated =
                tokio::task::spawn_blocking(move || build_available_clients(&endpoints)).await;
            if let (Some(store), Ok(clients)) = (RPC_CLIENTS.get(), updated) {
                store.store(Arc::new(clients));
            }
            tokio::time::sleep(interval).await;
        }
    });
}

fn build_available_clients(endpoints: &[(String, u32)]) -> WeightedClients {
    let mut clients = Vec::with_capacity(endpoints.len());
    let mut weights = Vec::with_capacity(endpoints.len());
    let timeout = RPC_TIMEOUT
        .get()
        .copied()
        .unwrap_or_else(|| Duration::from_secs(10));
    for (url, weight) in endpoints {
        let client = RpcClient::new_with_timeout(url.clone(), timeout);
        if client.get_health().is_ok() {
            clients.push(Arc::new(client));
            weights.push(*weight);
        }
    }
    if clients.is_empty() {
        return WeightedClients::empty();
    }
    let mut prefix_weights = Vec::with_capacity(weights.len());
    let mut total_weight: u32 = 0;
    for weight in weights {
        total_weight = total_weight.saturating_add(weight);
        prefix_weights.push(total_weight);
    }
    WeightedClients {
        clients,
        prefix_weights,
        total_weight,
    }
}

/// 获取全局缓存的 blockhash
#[allow(dead_code)]
pub fn get_cached_blockhash() -> Result<Hash> {
    let value = global_blockhash()
        .load_full()
        .ok_or_else(|| anyhow::anyhow!("全局 blockhash 尚未初始化"))?;
    Ok(value.hash)
}

/// 获取全局缓存的 blockhash 和对应 slot
pub fn get_cached_blockhash_with_slot() -> Result<(Hash, u64)> {
    let value = global_blockhash()
        .load_full()
        .ok_or_else(|| anyhow::anyhow!("全局 blockhash 尚未初始化"))?;
    Ok((value.hash, value.slot))
}

/// 将主单位转换为最小单位（按指定精度）
pub fn amount_to_units(amount: f64, decimals: u32) -> u64 {
    if !amount.is_finite() || amount <= 0.0 {
        return 0;
    }
    (amount * 10f64.powi(decimals as i32)).round() as u64
}

/// 将最小单位转换为主单位（按指定精度）
pub fn units_to_amount(units: u64, decimals: u32) -> f64 {
    units as f64 / 10f64.powi(decimals as i32)
}

/// 已签名交易信息
#[derive(Debug)]
pub struct SignedSwapResult {
    /// 交易签名
    pub signatures: String,
    /// 已签名交易（base64）
    #[allow(dead_code)]
    pub signed_tx_base64s: Arc<Vec<String>>,
}

/// 将 base58 私钥字符串转换为 Keypair
/// - 支持 64 字节（完整 keypair）或 32 字节（secret key）格式
pub fn keypair_from_base58(secret: &str) -> Result<Keypair> {
    let bytes = solana_sdk::bs58::decode(secret)
        .into_vec()
        .context("base58 解码失败")?;

    match bytes.len() {
        64 => Keypair::from_bytes(bytes.as_slice()).context("keypair 解析失败（64 字节）"),
        32 => {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            Ok(Keypair::from_bytes(&arr).context("keypair 解析失败（32 字节）")?)
        }
        _ => bail!("私钥长度非法，期望 32 或 64 字节"),
    }
}
