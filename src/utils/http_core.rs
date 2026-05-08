use anyhow::{Context, Result};
use reqwest::{Client, Url};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

/// HTTP 客户端
#[derive(Clone)]
pub struct HttpClient {
    /// base_url 列表
    bases: Arc<Vec<Url>>,
    /// reqwest 客户端（连接池/长连接）
    client: Client,
    /// round-robin 计数器
    next: Arc<AtomicUsize>,
}

#[allow(dead_code)]
impl HttpClient {
    /// 创建客户端（单个 base_url）
    ///
    /// 入参：
    /// - base_url：接口基础地址
    /// - pool_max_idle_per_host：每个 host 最大空闲连接数
    /// - timeout_secs：请求超时时间（秒）
    ///
    /// 返回：
    /// - Ok(HttpClient)：创建成功
    /// - Err：创建失败
    pub fn new(base_url: &str, pool_max_idle_per_host: usize, timeout_secs: u64) -> Result<Self> {
        Self::new_many(&[base_url], pool_max_idle_per_host, timeout_secs)
    }

    /// 创建客户端（多个 base_url）
    ///
    /// 入参：
    /// - base_urls：base_url 数组（不能为空）
    /// - pool_max_idle_per_host：每个 host 最大空闲连接数
    /// - timeout_secs：请求超时时间（秒）
    ///
    /// 返回：
    /// - Ok(HttpClient)：创建成功
    /// - Err：创建失败
    pub fn new_many(
        base_urls: &[&str],
        pool_max_idle_per_host: usize,
        timeout_secs: u64,
    ) -> Result<Self> {
        anyhow::ensure!(!base_urls.is_empty(), "base_urls 不能为空");

        let bases: Vec<Url> = base_urls
            .iter()
            .map(|s| Url::parse(s).with_context(|| format!("解析 base_url 失败: {s}")))
            .collect::<Result<Vec<_>>>()?;

        let client = Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .connect_timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(pool_max_idle_per_host)
            .pool_idle_timeout(Duration::from_secs(60))
            .tcp_keepalive(Duration::from_secs(30))
            .user_agent("my-bot/0.1")
            .build()?;

        Ok(Self {
            bases: Arc::new(bases),
            client,
            next: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// 获取 reqwest 客户端
    ///
    /// 返回：
    /// - &Client：HTTP 客户端实例
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// 根据 path 生成请求 URL（对所有 base_url）
    ///
    /// 入参：
    /// - path：接口路径
    ///
    /// 返回：
    /// - Ok(Vec<Url>)：生成的 URL 列表（每个 base_url 一个）
    /// - Err：URL 拼接失败
    pub fn urls(&self, path: &str) -> Result<Vec<Url>> {
        self.bases
            .iter()
            .map(|base| {
                base.join(path)
                    .with_context(|| format!("join path 失败: base={base} path={path}"))
            })
            .collect()
    }

    /// 根据 path 生成完整请求 URL（负载均衡）
    ///
    /// 入参：
    /// - path：接口路径
    ///
    /// 返回：
    /// - Ok(Url)：拼接后的完整 URL
    /// - Err：URL 拼接失败
    fn url(&self, path: &str) -> Result<Url> {
        let base = self.pick_base();
        base.join(path)
            .with_context(|| format!("join path 失败: base={base} path={path}"))
    }

    /// 获取所有 base_url
    ///
    /// 返回：
    /// - &[Url]：base_url 列表
    pub fn bases(&self) -> &[Url] {
        &self.bases
    }

    /// 轮询选择一个 base_url
    ///
    /// 返回：
    /// - &Url：选中的 base_url
    fn pick_base(&self) -> &Url {
        let idx = self.next.fetch_add(1, Ordering::Relaxed);
        &self.bases[idx % self.bases.len()]
    }

    /// 获取 base_url 数量
    ///
    /// 返回：
    /// - usize：base_url 个数
    pub fn base_len(&self) -> usize {
        self.bases.len()
    }
}
