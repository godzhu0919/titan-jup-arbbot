use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tracing::debug;

/// =======================
/// 常量定义
/// =======================
/// 默认 SOL 价格（USD × 100）
const DEFAULT_SOL_PRICE_CENTS: u64 = 15000;

/// SOL 价格（USD × 100）
///
/// 语义：
/// - 0 = 尚未初始化
/// - >0 = 已有价格（真实 or 默认）
pub static SOL_PRICE_CENTS: AtomicU64 = AtomicU64::new(0);
static PRICE_UPDATER_STARTED: AtomicBool = AtomicBool::new(false);

/// =======================
/// OKX 响应结构
/// =======================

#[derive(Deserialize)]
struct Resp {
    code: String,
    data: Vec<OkxTicker>,
}

#[derive(Deserialize)]
struct OkxTicker {
    last: String,
}

/// =======================
/// 对外 API
/// =======================
/// 异步更新 SOL 价格
///
/// 规则：
/// - 请求成功 → 更新价格
/// - 请求失败 & 从未成功过 → 写入默认值
/// - 请求失败 & 已有值 → 不做任何事
// 每次更新时在拉取到的价格上叠加 offset，直接写入缓存。
// offset: 价格偏移量（USD），会加到每次拉取的价格上。
pub async fn update_sol_price_with_offset(offset: f64) {
    let url = "https://www.okx.com/api/v5/market/ticker?instId=SOL-USDC";

    if let Ok(resp) = reqwest::get(url).await {
        if let Ok(json) = resp.json::<Resp>().await {
            if json.code == "0" {
                if let Some(first) = json.data.first() {
                    if let Ok(last) = first.last.parse::<f64>() {
                        let adjusted = last + offset;
                        if adjusted.is_finite() && adjusted > 0.0 {
                            let price_cents = (adjusted * 100.0) as u64;
                            if price_cents > 0 {
                                debug!("当前sol价格: {}", price_cents);
                                SOL_PRICE_CENTS.store(price_cents, Ordering::Relaxed);
                                return;
                            }
                        }
                    }
                }
            }
        }
    }

    let fallback = (DEFAULT_SOL_PRICE_CENTS as f64 / 100.0) + offset;
    let fallback_cents = if fallback.is_finite() && fallback > 0.0 {
        let cents = (fallback * 100.0) as u64;
        if cents == 0 {
            DEFAULT_SOL_PRICE_CENTS
        } else {
            cents
        }
    } else {
        DEFAULT_SOL_PRICE_CENTS
    };

    // 仅在“从未初始化”时写入默认值
    let _ =
        SOL_PRICE_CENTS.compare_exchange(0, fallback_cents, Ordering::Relaxed, Ordering::Relaxed);
}

/// 启动后台定时更新（首次调用会立即拉取）
/// 启动后台定时更新，并对每次更新结果叠加 offset。
/// interval_secs: 更新间隔（秒）。
/// offset: 价格偏移量（USD），会加到每次拉取的价格上。
pub fn start_sol_price_updater(interval_secs: u64, offset: f64) {
    if PRICE_UPDATER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let interval = Duration::from_secs(interval_secs);
    tokio::spawn(async move {
        update_sol_price_with_offset(offset).await;
        loop {
            tokio::time::sleep(interval).await;
            update_sol_price_with_offset(offset).await;
        }
    });
}

/// 获取当前 SOL 价格（USD）
#[inline(always)]
pub fn get_sol_price() -> f64 {
    let cents = SOL_PRICE_CENTS.load(Ordering::Relaxed);

    if cents == 0 {
        DEFAULT_SOL_PRICE_CENTS as f64 / 100.0
    } else {
        cents as f64 / 100.0
    }
}

/// （可选）获取原始 cents，用于盈亏/手续费计算
#[allow(dead_code)]
pub fn get_sol_price_cents() -> u64 {
    let cents = SOL_PRICE_CENTS.load(Ordering::Relaxed);
    if cents == 0 {
        DEFAULT_SOL_PRICE_CENTS
    } else {
        cents
    }
}
