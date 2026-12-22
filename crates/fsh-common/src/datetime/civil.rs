//! 暦の計算 (先発グレゴリオ暦)。Windows の [`super::localtime_os`] で使う。

use super::tm::{Tm, Zone};

/// 地方時の通算秒 (1970-01-01 00:00:00 からの秒) から `Tm` を作る。
pub(super) fn tm_from_local_secs(local_secs: i64, gmtoff: i64, isdst: i32, zone: Zone) -> Tm {
    let days = local_secs.div_euclid(86_400);
    let rem = local_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let yday = days - days_from_civil(y, 1, 1);
    Tm {
        sec: (rem % 60) as i32,
        min: (rem / 60 % 60) as i32,
        hour: (rem / 3600) as i32,
        mday: d as i32,
        mon: (m - 1) as i32,
        year: (y - 1900) as i32,
        // 1970-01-01 は木曜日
        wday: (days + 4).rem_euclid(7) as i32,
        yday: yday as i32,
        isdst,
        gmtoff,
        zone,
    }
}

/// 年月日から 1970-01-01 からの日数を求める (先発グレゴリオ暦)。
pub(super) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 1970-01-01 からの日数から年月日を求める。
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for days in [-800_000, -1, 0, 1, 59, 365, 11_016, 20_000, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
    }

    #[test]
    fn tm_fields() {
        // 2024-02-29 12:34:56 (木曜)
        let t = days_from_civil(2024, 2, 29) * 86_400 + 12 * 3600 + 34 * 60 + 56;
        let tm = tm_from_local_secs(t, 0, 0, b"UTC"[..].into());
        assert_eq!(
            (tm.year, tm.mon, tm.mday, tm.hour, tm.min, tm.sec, tm.wday, tm.yday),
            (124, 1, 29, 12, 34, 56, 4, 59)
        );
    }
}
