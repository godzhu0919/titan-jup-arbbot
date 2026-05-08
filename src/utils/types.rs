use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: Option<String>,
    pub id: Option<u64>,
    pub result: Option<Value>,
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct SendBundleRequest {
    pub jsonrpc: String,
    pub id: u64,
    pub method: String,
    pub params: SendBundleParams,
}

#[derive(Debug, Serialize)]
pub struct SendBundleConfig {
    pub encoding: String,
}

#[derive(Debug, Serialize)]
pub struct SendBundleParams(pub Arc<Vec<String>>, pub SendBundleConfig);

impl Default for SendBundleRequest {
    fn default() -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id: 1,
            method: "sendBundle".to_string(),
            params: SendBundleParams(
                Arc::new(Vec::new()),
                SendBundleConfig {
                    encoding: "base64".to_string(),
                },
            ),
        }
    }
}

#[allow(dead_code)]
impl SendBundleRequest {
    /// 设置交易列表
    pub fn with_txs(mut self, txs: Arc<Vec<String>>) -> Self {
        self.params.0 = txs;
        self
    }

    /// 设置 encoding
    pub fn with_encoding(mut self, encoding: impl Into<String>) -> Self {
        self.params.1.encoding = encoding.into();
        self
    }

    /// 设置 jsonrpc id
    pub fn with_id(mut self, id: u64) -> Self {
        self.id = id;
        self
    }
}

/// 发送策略
/// 请求分发方式
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub enum Dispatch {
    /// 全发：对所有 base_url 发送请求
    All,
    /// 负载均衡：选择一个 base_url 发送请求
    Balance,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwapBuildMode {
    /// 使用 swap_instructions，自行组装交易
    Instructions,
    /// 使用 swap，直接签名聚合器返回的交易
    Swap,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JitoMode {
    /// 使用自封装jito
    Enabled,

    /// 使用传参封装jito
    Disabled,
}
