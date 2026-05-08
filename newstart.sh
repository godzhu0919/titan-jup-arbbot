方案 1：启动单个实例测试
  # 先编译
  cargo build --release

  # 启动一个 tmux 会话测试
  tmux new -s arb1 -d "./target/release/metis_arbitrage -c ./usdc_swap.toml"

  # 查看日志
  tmux attach -t arb1

  方案 2：启动多个并发实例（充分利用 8 UUID）

  现在你有 8 个 UUID，可以启动多个实例并发扫描：

  # 先清理旧会话
  
  for i in {1..8}; do
    tmux kill-session -t arb$i 2>/dev/null
  done

  # 编译
  cargo build --release

  # 启动 8 个实例（对应 8 个 UUID）
  for i in {1..4}; do
    tmux new -ds arb$i "./target/release/metis_arbitrage -c ./usdc_swap.toml"
    echo "启动 arb$i"
  done

  # 查看所有会话
  tmux ls

  # 进入某个会话查看日志
  tmux attach -t arb1

  方案 3：启动 4 个实例（保守方案）

  如果担心资源占用，可以先启动 4 个：

  for i in {1..4}; do
    tmux kill-session -t arb$i 2>/dev/null
    tmux new -ds arb$i "./target/release/metis_arbitrage -c ./usdc_swap.toml"
  done

  查看运行状态
  # 列出所有会话
  tmux ls

  # 进入会话查看日志（Ctrl+B 然后 D 退出）
  tmux attach -t arb1

  # 查看所有会话的输出（快速检查）
  for i in {1..4}; do
    echo "=== arb$i ==="
    tmux capture-pane -t arb$i -p | tail -5
  done

  关键点：
  - 每个实例都会自动轮询使用 8 个 UUID
  - 多实例可以提高套利机会捕获率
  - 日志中会看到 选择 UUID #X 发送 bundle 确认 UUID 轮询工作正常

  建议先启动 1 个测试，确认没问题后再启动多个。