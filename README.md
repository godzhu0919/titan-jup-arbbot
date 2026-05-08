# Metis Arbitrage

Solana 上的套利执行器。通过配置文件定义 swap 组合、RPC 节点与日志策略，启动后并发运行多个 swap 任务。

## 功能概览

- 从 `config.toml` 读取全部配置（支持命令行指定配置文件）
- 支持多组 swap 配置并发运行
- 日志可写文件/控制台，支持按级别过滤
- RPC 端点支持权重与健康刷新

## 环境要求

- Rust 1.75+（建议使用最新版稳定版）
- 可访问 Solana RPC

## 快速开始

```bash
cargo build --release
./target/release/metis_arbitrage
```

默认读取项目根目录的 `config.toml`。

## 命令行参数

```bash
metis_arbitrage [--config PATH] [--log-level LEVEL]
```

- `--config, -c`：指定配置文件路径
- `--log-level, -l`：覆盖配置中的 `logging.level`（如 `trace|debug|info|warn|error`）

示例：

```bash
./target/release/metis_arbitrage --config ./config.toml --log-level debug
```

> 说明：命令行仅覆盖 swap 相关字段与日志级别，API 配置不从命令行读取。

## 配置文件

默认配置文件为项目根目录的 `config.toml`（swap + api + logging + rpc + jito）。
`config.toml` 可通过 `--config` 指定其它路径。

配置结构（摘录）：

```toml
[[swap]]
tag = "arb-usdc-wsol"
token_a = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
token_x = ["So11111111111111111111111111111111111111112"]
single_hop = false
instruction_version = "V2"
restrict_intermediate_tokens = true

[swap.amount_config]
min = 100.0
max = 999.0
output_decimals = 6

[dynamic_jito_tip]
jito_enable = false
min_ratio = 0.50
max_ratio = 0.90
jito_tip_sol = 0.000001
worker_count = 8
queue_per_worker = 2

[api]
base_url = "http://127.0.0.1:9601"
pool_max_idle_per_host = 16
timeout_secs = 10

[logging]
log_dir = "logs"
file_name = "app.log"
level = "info"
write_to_file = false
write_to_stdout = true

[rpc]
refresh_interval_secs = 60
timeout_secs = 10

[[rpc.endpoints]]
url = "http://127.0.0.1:8899"
weight = 3
```

### 关键字段说明

- `swap`: 可配置多组 swap，程序会并发执行
- `swap.token_a`: 输入 token mint
- `swap.token_x`: 输出 token mint（支持单个或数组）
- `basic_fee_sol`: 基础手续费固定为 `SOL_BASE_FEE_LAMPORTS`（不从配置读取）
- `swap.amount_config`: 输入金额区间及精度
- `swap.instruction_version`: /quote 指令版本（V1/V2）
- `swap.restrict_intermediate_tokens`: 是否限制中间路由代币
- `dynamic_jito_tip`: 全局动态 Jito tip 与 dispatcher 参数
- `api`: 服务端 API 连接信息
- `logging`: 日志输出设置
- `rpc`: RPC 节点列表与超时/刷新设置

## 运行与日志

- 默认日志级别为 `info`
- `write_to_file=true` 会按天滚动写入 `log_dir`
- 同时写文件与控制台时，文件会关闭 ANSI 颜色

## 常见问题

### 1) 配置文件无法读取

确认路径是否正确，若使用 `--config` 请给出完整路径或相对路径。默认读取 `config.toml`。

### 2) 解析失败

确保数值字段为小数格式（例如 `1.0`），不要写成整数 `1`。

## 开发

```bash
cargo check
cargo clippy
```

## 免责声明

本项目仅用于技术研究与学习，使用者需自行承担风险。