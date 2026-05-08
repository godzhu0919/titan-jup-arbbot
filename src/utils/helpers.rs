use rand::Rng;

/// 随机生成金额（安全版）
///
/// min / max：人类可读金额（如 0.1 ~ 4.4）
/// decimals：需要的小数位（2 = 两位小数）
/// token_decimals：token 精度（SOL = 9）
pub fn random_amount_checked(min: f64, max: f64, decimals: u8, token_decimals: u8) -> Option<u64> {
    // ---------- 参数校验 ----------
    if !min.is_finite() || !max.is_finite() {
        return None;
    }
    if min < 0.0 || max < 0.0 || min > max {
        return None;
    }
    if decimals > token_decimals {
        return None;
    }

    let mut rng = rand::rng();

    // 小数刻度（例如 2 位小数 = 100）
    let scale = 10f64.powi(decimals as i32);

    // 防止 scale 异常
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }

    // 量化到整数刻度（向下取整，避免浮点误差）
    let min_i = (min * scale).floor();
    let max_i = (max * scale).floor();

    if min_i < 0.0 || max_i < 0.0 || min_i > max_i {
        return None;
    }

    let min_i = min_i as u64;
    let max_i = max_i as u64;

    // 随机刻度
    let n = rng.random_range(min_i..=max_i);

    // 转成最小单位（lamports）
    let factor = 10u64.checked_pow((token_decimals - decimals) as u32)?;
    n.checked_mul(factor)
}

/// 在给定比例区间内随机生成一个费率，并据此计算费用
///
/// # 参数
/// - `profit`: 可分配的总额（u64，单位与返回的 fee 相同）
/// - `min_pct`: 最小比例，范围 `0.0 ~ 1.0`（例如 `0.3` 表示 30%）
/// - `max_pct`: 最大比例，范围 `0.0 ~ 1.0`（例如 `0.6` 表示 60%）
///
/// # 返回值
/// - `(fee, ratio)`:
///   - `fee`: 按随机比例计算得到的费用（向下取整）
///   - `ratio`: 本次实际使用的比例（`0.0 ~ 1.0`）
///
/// # 行为说明
/// - 当 `profit == 0` 时，直接返回 `(0, 0.0)`
/// - 当 `min_pct > max_pct` 时，内部会自动交换二者
/// - 比例会被限制在 `[0.0, 1.0]` 的合法区间内
/// - 随机比例在区间内 **包含边界**
/// - 费用计算结果保证 **不会超过 profit**
///
/// # 注意
/// - 该函数使用 `f64` 进行比例计算，适用于策略/调度层逻辑
/// - 若需要 `no_std` 或纯整数实现，可将比例改为整数刻度（如 bps）
pub fn random_fee_with_ratio(profit: u64, min_pct: f64, max_pct: f64) -> (u64, f64) {
    if profit == 0 {
        return (0, 0.0);
    }

    let (min_pct, max_pct) = if min_pct <= max_pct {
        (min_pct, max_pct)
    } else {
        (max_pct, min_pct)
    };

    let min_pct = min_pct.clamp(0.0, 1.0);
    let max_pct = max_pct.clamp(0.0, 1.0);

    if min_pct == 0.0 && max_pct == 0.0 {
        return (0, 0.0);
    }

    let mut rng = rand::rng();
    let pct: f64 = rng.random_range(min_pct..=max_pct);

    let fee = (profit as f64 * pct).floor() as u64;

    (fee.min(profit), pct)
}
