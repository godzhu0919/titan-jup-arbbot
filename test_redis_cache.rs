use metis_arbitrage::utils::swap_cache_redis::RedisSwapCache;
use serde_json::json;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Redis 连接信息（包含密码）
    let redis_url = "redis://:123456@127.0.0.1:6379";  // 包含密码的 Redis 地址
    let prefix = "jup:swapix";
    let ttl_secs = 60; // 缓存过期时间为 60 秒

    // 创建 Redis 缓存实例
    let mut cache = RedisSwapCache::new(redis_url, prefix, ttl_secs).await?;

    // 定义缓存 key 和 JSON 数据
    let key = "swap_instruction_key";
    let json_data = json!({
        "swap_instructions": "some data",
        "timestamp": 1627648000
    });

    // 测试缓存设置
    cache.set_json(key, &json_data).await?;
    println!("Data has been cached.");

    // 测试缓存获取
    if let Some(cached_json) = cache.get_json(key).await? {
        println!("Cache hit: {:?}", cached_json);
    } else {
        println!("Cache miss");
    }

    // 测试缓存删除
    cache.del(key).await?;
    println!("Data has been deleted from cache.");

    // 测试缓存获取（删除后应该是缓存未命中）
    if let Some(cached_json) = cache.get_json(key).await? {
        println!("Cache hit: {:?}", cached_json);
    } else {
        println!("Cache miss (after deletion)");
    }

    Ok(())
}
