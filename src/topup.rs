//! 按量充值换算:金额校验、基础额度、阶梯赠送。
//!
//! 这里只接受后端配置和用户提交的金额(分)。token 数量永远由服务端计算,
//! 前端只展示报价并提交金额。

use serde::Serialize;

use crate::config::TopupConfig;

pub const PRESET_AMOUNTS_CENTS: &[i64] = &[500, 1_000, 2_000, 5_000, 10_000];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TopupQuote {
    pub amount_cents: i64,
    pub base_tokens: i64,
    pub bonus_bps: u32,
    pub bonus_tokens: i64,
    pub total_tokens: i64,
}

/// 校验金额并按“基础额度 + 满足条件的最高一档赠送”计算到账额度。
pub fn quote(cfg: &TopupConfig, amount_cents: i64) -> Result<TopupQuote, String> {
    if !cfg.enabled {
        return Err("按量充值当前未开放".into());
    }
    if cfg.tokens_per_yuan <= 0 {
        return Err("按量充值汇率未配置".into());
    }
    if cfg.min_cents <= 0 || cfg.max_cents < cfg.min_cents {
        return Err("按量充值金额范围配置无效".into());
    }
    if amount_cents < cfg.min_cents {
        return Err(format!(
            "单次充值不能少于 ¥{:.2}",
            cfg.min_cents as f64 / 100.0
        ));
    }
    if amount_cents > cfg.max_cents {
        return Err(format!(
            "单次充值不能超过 ¥{:.2}",
            cfg.max_cents as f64 / 100.0
        ));
    }
    let base = (amount_cents as i128)
        .checked_mul(cfg.tokens_per_yuan as i128)
        .and_then(|v| v.checked_div(100))
        .ok_or_else(|| "充值额度计算溢出".to_string())?;
    if base <= 0 || base > i64::MAX as i128 {
        return Err("充值额度超出可表示范围".into());
    }
    let bonus_bps = cfg
        .bonus_tiers
        .iter()
        .filter(|t| t.min_cents > 0 && amount_cents >= t.min_cents)
        .map(|t| t.bonus_bps)
        .max()
        .unwrap_or(0);
    let bonus = base
        .checked_mul(bonus_bps as i128)
        .and_then(|v| v.checked_div(10_000))
        .ok_or_else(|| "赠送额度计算溢出".to_string())?;
    let total = base
        .checked_add(bonus)
        .ok_or_else(|| "充值额度计算溢出".to_string())?;
    if total > i64::MAX as i128 {
        return Err("充值额度超出可表示范围".into());
    }
    Ok(TopupQuote {
        amount_cents,
        base_tokens: base as i64,
        bonus_bps,
        bonus_tokens: bonus as i64,
        total_tokens: total as i64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_topup_uses_base_rate() {
        let q = quote(&TopupConfig::default(), 500).unwrap();
        assert_eq!(q.base_tokens, 5_000_000);
        assert_eq!(q.bonus_bps, 0);
        assert_eq!(q.total_tokens, 5_000_000);
    }

    #[test]
    fn larger_topup_gets_highest_matching_bonus() {
        let cfg = TopupConfig::default();
        assert_eq!(quote(&cfg, 1_000).unwrap().total_tokens, 10_200_000);
        assert_eq!(quote(&cfg, 2_000).unwrap().total_tokens, 21_000_000);
        assert_eq!(quote(&cfg, 5_000).unwrap().total_tokens, 54_000_000);
        assert_eq!(quote(&cfg, 10_000).unwrap().total_tokens, 110_000_000);
    }

    #[test]
    fn arbitrary_amount_between_tiers_is_supported() {
        let q = quote(&TopupConfig::default(), 1_234).unwrap();
        assert_eq!(q.base_tokens, 12_340_000);
        assert_eq!(q.bonus_bps, 200);
        assert_eq!(q.total_tokens, 12_586_800);
    }

    #[test]
    fn amount_bounds_are_enforced() {
        let cfg = TopupConfig::default();
        assert!(quote(&cfg, 499).is_err());
        assert!(quote(&cfg, 1_000_001).is_err());
        assert!(quote(&cfg, 0).is_err());
    }

    #[test]
    fn disabled_topup_rejects_quote() {
        let cfg = TopupConfig {
            enabled: false,
            ..TopupConfig::default()
        };
        assert!(quote(&cfg, 1_000).unwrap_err().contains("未开放"));
    }
}
