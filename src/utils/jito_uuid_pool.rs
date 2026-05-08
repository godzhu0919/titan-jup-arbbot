use serde_json::Value;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use anyhow::Result;
use tracing::trace;

use super::jito_http::JitoHttpClient;
use crate::types::Dispatch;

/// Jito UUID 池管理器
///
/// 每个 UUID 对应一个独立的 JitoHttpClient，通过轮询分配请求
pub struct JitoUuidPool {
    clients: Vec<Arc<JitoHttpClient>>,
    next: AtomicUsize,
}

impl JitoUuidPool {
    /// 创建 UUID 池
    ///
    /// - `endpoints`: Jito HTTP 域名数组
    /// - `uuids`: UUID 数组
    /// - `pool_max_idle`: 每个 host 最大空闲连接数
    /// - `timeout_secs`: 请求超时时间（秒）
    /// - `default_path`: 默认请求路径
    /// - `dispatch_mode`: 分发策略
    pub fn new(
        endpoints: Vec<String>,
        uuids: &[&str],
        pool_max_idle: usize,
        timeout_secs: u64,
        default_path: &str,
        dispatch_mode: Dispatch,
    ) -> Result<Self> {
        let mut clients = Vec::with_capacity(uuids.len());

        for uuid in uuids {
            let client = JitoHttpClient::new(
                endpoints.clone(),
                pool_max_idle,
                timeout_secs,
                default_path,
                Some(uuid.to_string()),
                dispatch_mode,
            )?;
            clients.push(Arc::new(client));
        }

        Ok(Self {
            clients,
            next: AtomicUsize::new(0),
        })
    }

    /// 轮询获取一个 client
    pub fn get_client(&self) -> Arc<JitoHttpClient> {
        let idx = self.next.fetch_add(1, Ordering::Relaxed) % self.clients.len();
        trace!("选择 UUID #{} 发送 bundle", idx);
        Arc::clone(&self.clients[idx])
    }

    /// 发送 bundle（自动选择 UUID）
    pub async fn send_bundles(&self, txs: Arc<Vec<String>>) -> Result<Value> {
        self.get_client().send_bundles(txs).await
    }

    /// 查询 bundle inflight 状态（自动选择 UUID）
    pub async fn get_inflight_bundle_statuses(&self, bundle_ids: &[String]) -> Result<Value> {
        self.get_client()
            .get_inflight_bundle_statuses(bundle_ids)
            .await
    }
}
