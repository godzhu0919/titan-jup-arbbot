use crate::jupiter::swap::SwapRequest;
use anyhow::{Context, Result};
use redis::AsyncCommands;
use serde_json::Value;

/// Redis 缓存主体（async 版本）
pub struct RedisSwapCache {
    prefix: String,
    ttl_secs: u64,
    client: redis::Client,
    conn: redis::aio::MultiplexedConnection,
}

impl RedisSwapCache {
    /// redis_url: e.g. "redis://127.0.0.1:6379"
    /// prefix:    e.g. "jup:swapix"
    /// ttl_secs:  e.g. 30 / 60, 0 表示永不过期
    pub async fn new(redis_url: &str, prefix: &str, ttl_secs: usize) -> Result<Self> {
        let client = redis::Client::open(redis_url)
            .with_context(|| format!("open redis client failed: {}", redis_url))?;

        let conn = client
            .get_multiplexed_async_connection()
            .await
            .context("create async redis connection failed")?;

        Ok(Self {
            prefix: prefix.to_string(),
            ttl_secs: ttl_secs as u64,
            client,
            conn,
        })
    }

    async fn reconnect(&mut self) -> Result<()> {
        self.conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .context("recreate async redis connection failed")?;
        Ok(())
    }

    /// 生成 Redis 键
    fn redis_key(&self, key: &str) -> String {
        format!("{}:{}", self.prefix, key)
    }

    /// GET：获取缓存的 JSON 数据，命中返回 Some(payload)，未命中返回 None
    pub async fn get_json(&mut self, key: &str) -> Result<Option<Value>> {
        let rk = self.redis_key(key);

        let s: Option<String> = match self.conn.get(&rk).await {
            Ok(v) => v,
            Err(_) => {
                self.reconnect().await?;
                self.conn
                    .get(&rk)
                    .await
                    .context("redis GET failed after reconnect")?
            }
        };

        if let Some(s) = s {
            let obj: Value = serde_json::from_str(&s).context("decode cached json failed")?;
            Ok(Some(obj))
        } else {
            Ok(None)
        }
    }

    /// SET：写入 JSON，TTL 过期
    pub async fn set_json(&mut self, key: &str, payload: &Value) -> Result<()> {
        let rk = self.redis_key(key);
        let s = serde_json::to_string(payload).context("encode cached json failed")?;

        let first_try: redis::RedisResult<()> = if self.ttl_secs == 0 {
            self.conn.set(&rk, &s).await
        } else {
            self.conn.set_ex(&rk, &s, self.ttl_secs).await
        };

        match first_try {
            Ok(()) => Ok(()),
            Err(first_err) => {
                self.reconnect().await?;

                let retry: redis::RedisResult<()> = if self.ttl_secs == 0 {
                    self.conn.set(&rk, &s).await
                } else {
                    self.conn.set_ex(&rk, &s, self.ttl_secs).await
                };

                retry.with_context(|| {
                    format!("redis SET/SETEX failed after reconnect; first_err={first_err}")
                })?;
                Ok(())
            }
        }
    }

    /// 删除某个 key
    pub async fn del(&mut self, key: &str) -> Result<()> {
        let rk = self.redis_key(key);

        let first_try: redis::RedisResult<u64> = self.conn.del(&rk).await;
        if first_try.is_err() {
            self.reconnect().await?;
            let _: u64 = self
                .conn
                .del(&rk)
                .await
                .context("redis DEL failed after reconnect")?;
        }

        Ok(())
    }

    /// 从 SwapRequest 生成缓存 key
    pub fn generate_key_from_swap_request(&self, swap_req: &SwapRequest) -> String {
        let mut key_parts = Vec::new();

        if let Some(quote_response) = &swap_req.quote_response {
            key_parts.push(format!(
                "amount-{}-out-{}-thr-{}-slip-{}",
                quote_response.in_amount,
                quote_response.out_amount,
                quote_response.other_amount_threshold,
                quote_response.slippage_bps
            ));

            for route_plan in &quote_response.route_plan {
                let swap_info = &route_plan.swap_info;

                let amm_key = &swap_info.amm_key;
                let amm_key_prefix = &amm_key[..amm_key.len().min(5)];
                let amm_key_suffix = &amm_key[amm_key.len().saturating_sub(5)..];

                let input_mint = &swap_info.input_mint;
                let input_mint_prefix = &input_mint[..input_mint.len().min(5)];
                let input_mint_suffix = &input_mint[input_mint.len().saturating_sub(5)..];

                let output_mint = &swap_info.output_mint;
                let output_mint_prefix = &output_mint[..output_mint.len().min(5)];
                let output_mint_suffix = &output_mint[output_mint.len().saturating_sub(5)..];

                let swap_info_part = format!(
                    "{}{}-{}{}-{}{}",
                    amm_key_prefix,
                    amm_key_suffix,
                    input_mint_prefix,
                    input_mint_suffix,
                    output_mint_prefix,
                    output_mint_suffix
                );
                key_parts.push(swap_info_part);
            }
        }

        if key_parts.is_empty() {
            "default_key".to_string()
        } else {
            key_parts.join("_")
        }
    }
}
