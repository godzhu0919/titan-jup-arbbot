use serde_json::Value;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use anyhow::{bail, Context, Result};
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::de::DeserializeOwned;
use serde::Serialize;

#[allow(unused_imports)]
use tracing::{debug, error, info, trace, warn};

use super::types::{Dispatch, JsonRpcResponse, SendBundleRequest};
use crate::utils::http_core::HttpClient;

/// Jito HTTP 客户端（带连接池 + 长连接）
pub struct JitoHttpClient {
    http: HttpClient,
    rr: AtomicUsize,
    default_path: String,
    auth_header: Option<String>,
    dispatch_mode: Dispatch,
}

#[allow(dead_code)]
impl JitoHttpClient {
    /// 创建 Jito HTTP 客户端
    ///
    /// - `endpoints`: Jito HTTP 域名数组
    /// - `pool_max_idle_per_host`: 每个 host 最大空闲连接数
    /// - `timeout_secs`: 请求超时时间（秒）
    /// - `default_path`: 默认请求路径
    /// - `auth_header`: x-jito-auth header
    /// - `dispatch_mode`: 分发策略
    pub fn new(
        endpoints: Vec<String>,
        pool_max_idle_per_host: usize,
        timeout_secs: u64,
        default_path: &str,
        auth_header: Option<String>,
        dispatch_mode: Dispatch,
    ) -> Result<Self> {
        let base_urls: Vec<&str> = endpoints.iter().map(|s| s.as_str()).collect();
        let http = HttpClient::new_many(&base_urls, pool_max_idle_per_host, timeout_secs)?;

        if http.base_len() == 0 {
            bail!("Jito HTTP endpoints 为空");
        }

        Ok(Self {
            http,
            rr: AtomicUsize::new(0),
            default_path: default_path.to_string(),
            auth_header,
            dispatch_mode,
        })
    }

    /// POST 请求（body 参数为 T）
    async fn post<T, R>(&self, url: &str, body: &T, auth: Option<&str>) -> Result<R>
    where
        T: Serialize + ?Sized,
        R: DeserializeOwned,
    {
        trace!("{:?} {:?}", url, auth);

        let mut req = self.http.client().post(url).json(body);
        if let Some(auth) = auth {
            req = req.header("x-jito-auth", auth);
        }
        let resp = req
            .send()
            .await
            .context("发送 Jito JSON-RPC POST 请求失败")?;

        let status = resp.status();
        let text = resp.text().await.context("读取 Jito 响应体失败")?;

        let parsed: R = serde_json::from_str(&text).map_err(|e| {
            anyhow::anyhow!(
                "响应不是合法 JSON（HTTP {}）：{}\n   原始响应：{}",
                status,
                e,
                text
            )
        })?;

        if !status.is_success() {
            bail!("HTTP 非 2xx（{}），原始响应：{}", status, text);
        }
        Ok(parsed)
    }

    /// 发送 Jito bundle（轮询或全发）
    #[allow(dead_code)]
    pub async fn send_bundles(&self, txs_base64: Arc<Vec<String>>) -> Result<Value> {
        let body = SendBundleRequest::default().with_txs(txs_base64);

        trace!("{:#?}", body);

        let urls = self.http.urls(&self.default_path)?;
        let total = urls.len();
        if total == 0 {
            bail!("Jito HTTP endpoints 为空");
        }

        let auth = self.auth_header.as_deref();
        let mut last_err: Option<anyhow::Error> = None;
        let mut first_ok: Option<Value> = None;

        match self.dispatch_mode {
            Dispatch::All => {
                let mut pending = FuturesUnordered::new();
                for url in urls.iter() {
                    pending.push(self.post::<SendBundleRequest, JsonRpcResponse>(
                        url.as_str(),
                        &body,
                        auth,
                    ));
                }

                while let Some(result) = pending.next().await {
                    match result {
                        Ok(parsed) => {
                            if let Some(err) = &parsed.error {
                                last_err = Some(anyhow::anyhow!(
                                    "JSON-RPC error: code={} message={} data={:?}",
                                    err.code,
                                    err.message,
                                    err.data
                                ));
                            } else if let Some(result) = parsed.result {
                                return Ok(result);
                            } else {
                                last_err = Some(anyhow::anyhow!("JSON-RPC 返回 result 为空"));
                            }
                        }
                        Err(err) => {
                            last_err = Some(err);
                        }
                    }
                }
            }
            Dispatch::Balance => {
                let idx = self.rr.fetch_add(1, Ordering::Relaxed) % total;
                let url = urls[idx].as_str();
                match self
                    .post::<SendBundleRequest, JsonRpcResponse>(url, &body, auth)
                    .await
                {
                    Ok(parsed) => {
                        if let Some(err) = &parsed.error {
                            last_err = Some(anyhow::anyhow!(
                                "JSON-RPC error: code={} message={} data={:?}",
                                err.code,
                                err.message,
                                err.data
                            ));
                        } else if first_ok.is_none() {
                            first_ok = parsed.result;
                        }
                    }
                    Err(err) => {
                        last_err = Some(err);
                    }
                }
            }
        }

        if let Some(ok) = first_ok {
            return Ok(ok);
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Jito 请求失败")))
    }

    /// 查询 Jito inflight bundle 状态。
    pub async fn get_inflight_bundle_statuses(&self, bundle_ids: &[String]) -> Result<Value> {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getInflightBundleStatuses",
            "params": [bundle_ids],
        });

        let urls = self.http.urls(&self.default_path)?;
        let total = urls.len();
        if total == 0 {
            bail!("Jito HTTP endpoints 为空");
        }

        let auth = self.auth_header.as_deref();
        let mut last_err: Option<anyhow::Error> = None;
        let mut first_ok: Option<Value> = None;

        match self.dispatch_mode {
            Dispatch::All => {
                for url in urls.iter() {
                    match self
                        .post::<Value, JsonRpcResponse>(url.as_str(), &body, auth)
                        .await
                    {
                        Ok(parsed) => {
                            if let Some(err) = &parsed.error {
                                last_err = Some(anyhow::anyhow!(
                                    "JSON-RPC error: code={} message={} data={:?}",
                                    err.code,
                                    err.message,
                                    err.data
                                ));
                                continue;
                            }
                            if let Some(result) = parsed.result {
                                return Ok(result);
                            }
                            last_err = Some(anyhow::anyhow!("JSON-RPC 返回 result 为空"));
                        }
                        Err(err) => {
                            last_err = Some(err);
                        }
                    }
                }
            }
            Dispatch::Balance => {
                let idx = self.rr.fetch_add(1, Ordering::Relaxed) % total;
                let url = urls[idx].as_str();
                match self.post::<Value, JsonRpcResponse>(url, &body, auth).await {
                    Ok(parsed) => {
                        if let Some(err) = &parsed.error {
                            last_err = Some(anyhow::anyhow!(
                                "JSON-RPC error: code={} message={} data={:?}",
                                err.code,
                                err.message,
                                err.data
                            ));
                        } else if first_ok.is_none() {
                            first_ok = parsed.result;
                        }
                    }
                    Err(err) => {
                        last_err = Some(err);
                    }
                }
            }
        }

        if let Some(ok) = first_ok {
            return Ok(ok);
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Jito bundle status 请求失败")))
    }
}
