# 命令行参数说明（详细版）

命令行中**只对你传入的参数生效**，未传入的字段仍从配置文件读取（API 配置不支持命令行覆盖）。

## 配置来源与优先级

1. `config.toml`（swap + api + logging + rpc + jito）
   - 默认路径：项目根目录 `config.toml`
   - 可通过 `--config` 指定其它路径
2. 命令行参数（覆盖）
   - 只覆盖你传入的字段
   - **swap 相关参数会作用于配置文件中的所有 swap**

## 基本用法

```bash
metis_arbitrage [--config PATH] [其它参数...]
```

示例：

```bash
./target/release/metis_arbitrage \
  --config ./config.toml \
  --log-level debug
```

## 参数总览（含详细说明）

### 通用

- `--config, -c <PATH>`
  - 类型：string（路径）
  - 默认：`./config.toml`
  - 指定配置文件路径。
  - **作用范围**：swap + api + logging + rpc + jito。
  - **示例**：`--config ./config.toml`

### swap（会覆盖所有 swap 组）

> 未传入的字段会继续从 `config.toml` 读取（或使用默认值）。

- `--swap-tag <TAG>`
  - 类型：string
  - 默认：`config.toml` 中的 `tag`（默认 `swap`）
  - 运行标签（日志里用于区分任务）。
  - **示例**：`--swap-tag arb-usdc-wsol`
- `--swap-token-a <MINT>`
  - 类型：string（mint）
  - 默认：`config.toml` 中的 `token_a`（必填字段，需在配置或 CLI 中提供）
  - 输入代币 mint 地址（Token A）。
  - **示例**：`--swap-token-a So11111111111111111111111111111111111111112`
- `--swap-token-x <MINT>`（可多次传入或逗号分隔）
  - 类型：string 列表（mint）
  - 默认：`config.toml` 中的 `token_x`（必填字段，需在配置或 CLI 中提供）
  - 输出代币 mint 列表（Token X），支持多次传参或逗号分隔字符串。
  - **示例**：`--swap-token-x mintA --swap-token-x mintB` 或 `--swap-token-x "mintA,mintB"`
- `--swap-single-hop <true|false>`
  - 类型：bool
  - 默认：`config.toml` 中的 `single_hop`（默认 `false`）
  - 是否限制为单跳路由（true 只允许直连池，false 允许多跳）。
  - **示例**：`--swap-single-hop true`
- `--swap-instruction-version <V1|V2>`
  - 类型：enum（V1|V2）
  - 默认：`config.toml` 中的 `instruction_version`（默认 `V2`）
  - /quote 指令版本（V1 或 V2）。
  - **示例**：`--swap-instruction-version V2`
- `--swap-restrict-intermediate-tokens <true|false>`
  - 类型：bool
  - 默认：`config.toml` 中的 `restrict_intermediate_tokens`（默认 `true`）
  - 是否限制中间路由代币（true 时会更保守）。
  - **示例**：`--swap-restrict-intermediate-tokens true`
- `--swap-amount-min <FLOAT>`
  - 类型：float
  - 默认：`config.toml` 中的 `amount_config.min`（必填字段，需在配置或 CLI 中提供）
  - 随机输入金额的最小值（人类可读单位）。
  - **示例**：`--swap-amount-min 0.01`
- `--swap-amount-max <FLOAT>`
  - 类型：float
  - 默认：`config.toml` 中的 `amount_config.max`（必填字段，需在配置或 CLI 中提供）
  - 随机输入金额的最大值（人类可读单位）。
  - **示例**：`--swap-amount-max 0.30`
- `--swap-output-decimals <INT>`
  - 类型：int（u8）
  - 默认：`config.toml` 中的 `amount_config.output_decimals`（必填字段，需在配置或 CLI 中提供）
  - 输出代币的小数位数（仅用于金额换算/显示）。
  - **示例**：`--swap-output-decimals 6`
- `--swap-jito-enable <true|false>`
  - 类型：bool
  - 默认：`config.toml` 中的 `dynamic_jito_tip.jito_enable`（默认 `false`）
  - 是否启用动态 Jito tip 策略。
  - **示例**：`--swap-jito-enable true`
- `--swap-jito-min-ratio <FLOAT>`
  - 类型：float
  - 默认：`config.toml` 中的 `dynamic_jito_tip.min_ratio`（默认 `0.50`）
  - 动态 Jito tip 占预期利润的最小比例（0.0~1.0）。
  - **示例**：`--swap-jito-min-ratio 0.5`
- `--swap-jito-max-ratio <FLOAT>`
  - 类型：float
  - 默认：`config.toml` 中的 `dynamic_jito_tip.max_ratio`（默认 `0.97`）
  - 动态 Jito tip 占预期利润的最大比例（0.0~1.0）。
  - **示例**：`--swap-jito-max-ratio 0.9`
- `--swap-jito-tip-sol <FLOAT>`
  - 类型：float
  - 默认：`config.toml` 中的 `dynamic_jito_tip.jito_tip_sol`（默认 `0.000001`）
  - 兜底 Jito tip（单位 SOL），当动态计算失败或关闭时使用。
  - **示例**：`--swap-jito-tip-sol 0.000001`

示例：

```bash
./target/release/metis_arbitrage \
  --swap-token-a So11111111111111111111111111111111111111112 \
  --swap-token-x "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v,Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB" \
  --swap-single-hop false \
  --swap-amount-min 0.01 \
  --swap-amount-max 0.30 \
  --swap-output-decimals 7
```

### logging

> logging 使用 `config.toml`。这里只保留 `--log-level` 覆盖入口。

- `--log-level, -l <LEVEL>`（trace/debug/info/warn/error）
  - 类型：enum（trace/debug/info/warn/error）
  - 默认：`config.toml` 中的 `logging.level`（默认 `info`）
  - 日志级别。
  - **示例**：`--log-level debug`

### api

> api 配置仅从 `config.toml` 读取（不支持命令行覆盖）。

### rpc

> rpc 使用 `config.toml`，无需命令行参数。

## 常见问题

### 1) 只想覆盖一个字段

只传这个字段即可，未传入的字段仍来自配置文件。

### 2) swap 相关参数只想改一组

当前命令行参数会对配置文件中的所有 swap 生效。若需要对多组 swap 做差异化配置，建议使用配置文件来管理。

### 3) token_x 传参

`--swap-token-x` 支持多次传入或用逗号分隔：

```bash
--swap-token-x mintA --swap-token-x mintB
# 或
--swap-token-x "mintA,mintB"
```

## 参考配置文件

- `config.toml`：swap + api + logging + rpc + jito
