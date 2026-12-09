//! 시각. 벽시계 ms·초와 날짜 문자열.

/// 유닉스 ms(벽시계). 시계가 1970 이전이면 0.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 유닉스 초(벽시계).
pub fn now_secs() -> u64 {
    now_ms() / 1000
}

/// 유닉스 ms → `YYYY-MM-DD`(UTC). 의존성 없이 계산한다.
pub fn date_from_ms(ms: u64) -> String {
    let days = (ms / 86_400_000) as i64;
    // Howard Hinnant의 civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date_from_ms(0), "1970-01-01");
        assert_eq!(date_from_ms(1_762_600_000_000), "2025-11-08");
        assert_eq!(date_from_ms(1_797_000_000_000), "2026-12-11");
        assert_eq!(date_from_ms(1_783_620_000_000), "2026-07-09");
    }

    #[test]
    fn secs_follow_ms() {
        let a = now_secs();
        let b = now_ms() / 1000;
        assert!(b >= a && b - a <= 1);
    }
}
