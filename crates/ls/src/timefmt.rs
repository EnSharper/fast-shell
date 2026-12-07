//! `-l` の時刻の書式化 (ls.c の `align_nstrftime`)。
//!
//! よく使う書式 (既定の `%b %e  %Y`・`%b %e %H:%M` と `--time-style` の `full-iso`・`long-iso`・
//! `iso`) の変換 (`%b`・`%e`・`%Y`・`%m`・`%d`・`%H`・`%M`・`%S`・`%N`・`%z`・`%%`) だけからなる書式は
//! ここで直接書き、それ以外は `fsh_common::strftime::nstrftime` に任せる (結果は同じ)。

use fsh_common::datetime::tm::{Tm, Tz};
use fsh_common::strftime::{nstrftime, Time};

/// GNU の `TIME_STAMP_LEN_MAXIMUM`。
const TIME_STAMP_LEN_MAXIMUM: usize = 1000;

const ABMON: [&[u8; 3]; 12] = [
    b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec",
];

/// 直接書ける書式の要素。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    Lit(u8),
    Mon,
    DayPad,
    Year,
    Month,
    Day,
    Hour,
    Min,
    Sec,
    Nsec,
    Zone,
}

/// 書式を要素に分ける。直接書けない変換があれば `None`。
fn compile(fmt: &[u8]) -> Option<Vec<Piece>> {
    let mut v = Vec::with_capacity(fmt.len());
    let mut i = 0;
    while i < fmt.len() {
        let c = fmt[i];
        if c != b'%' {
            v.push(Piece::Lit(c));
            i += 1;
            continue;
        }
        let p = match fmt.get(i + 1)? {
            b'%' => Piece::Lit(b'%'),
            b'b' => Piece::Mon,
            b'e' => Piece::DayPad,
            b'Y' => Piece::Year,
            b'm' => Piece::Month,
            b'd' => Piece::Day,
            b'H' => Piece::Hour,
            b'M' => Piece::Min,
            b'S' => Piece::Sec,
            b'N' => Piece::Nsec,
            b'z' => Piece::Zone,
            _ => return None,
        };
        v.push(p);
        i += 2;
    }
    Some(v)
}

/// 時刻の書式 (古い時刻と最近の時刻)。
pub struct TimeFormat {
    formats: [Vec<u8>; 2],
    fast: [Option<Vec<Piece>>; 2],
    tz: Tz,
}

impl TimeFormat {
    pub fn new(formats: [Vec<u8>; 2], tz: Tz) -> TimeFormat {
        let fast = [compile(&formats[0]), compile(&formats[1])];
        TimeFormat { formats, fast, tz }
    }

    /// `tm` (ナノ秒 `ns`) を書式化して `out` に加える (`align_nstrftime`)。書式化に失敗 (長すぎる)
    /// すれば `None` (GNU の戻り値 0 と、書いたものが空でない場合に当たる)。
    pub fn format(&self, out: &mut Vec<u8>, tm: &Tm, ns: i32, recent: bool) -> Option<usize> {
        let r = usize::from(recent);
        if let Some(pieces) = &self.fast[r] {
            if fast_ok(tm) {
                let start = out.len();
                for &p in pieces {
                    write_piece(out, p, tm, ns);
                }
                let n = out.len() - start;
                if n <= TIME_STAMP_LEN_MAXIMUM {
                    return Some(n);
                }
                out.truncate(start);
                return None;
            }
        }
        let time = Time {
            tm,
            ns,
            tz: Some(&self.tz),
        };
        let s = nstrftime(TIME_STAMP_LEN_MAXIMUM + 1, &self.formats[r], &time)?;
        out.extend_from_slice(&s);
        Some(s.len())
    }
}

/// 直接書ける値の範囲か (`%Y` が 4 桁、`%z` が分単位で符号が明らか)。
fn fast_ok(tm: &Tm) -> bool {
    (-1900..=8099).contains(&tm.year)
        && tm.gmtoff % 60 == 0
        && !(tm.gmtoff == 0 && tm.zone.first() == Some(&b'-'))
        && (0..12).contains(&tm.mon)
}

fn two(out: &mut Vec<u8>, v: i32, pad: u8) {
    let v = v.clamp(0, 99) as u8;
    out.push(if v >= 10 { b'0' + v / 10 } else { pad });
    out.push(b'0' + v % 10);
}

fn write_piece(out: &mut Vec<u8>, p: Piece, tm: &Tm, ns: i32) {
    match p {
        Piece::Lit(c) => out.push(c),
        Piece::Mon => out.extend_from_slice(ABMON[tm.mon as usize]),
        Piece::DayPad => two(out, tm.mday, b' '),
        Piece::Year => {
            let y = (tm.year + 1900) as u32;
            out.extend_from_slice(&[
                b'0' + (y / 1000) as u8,
                b'0' + (y / 100 % 10) as u8,
                b'0' + (y / 10 % 10) as u8,
                b'0' + (y % 10) as u8,
            ]);
        }
        Piece::Month => two(out, tm.mon + 1, b'0'),
        Piece::Day => two(out, tm.mday, b'0'),
        Piece::Hour => two(out, tm.hour, b'0'),
        Piece::Min => two(out, tm.min, b'0'),
        Piece::Sec => two(out, tm.sec, b'0'),
        Piece::Nsec => {
            let mut n = ns.clamp(0, 999_999_999) as u32;
            let mut d = [0u8; 9];
            for slot in d.iter_mut().rev() {
                *slot = b'0' + (n % 10) as u8;
                n /= 10;
            }
            out.extend_from_slice(&d);
        }
        Piece::Zone => {
            let off = tm.gmtoff;
            out.push(if off < 0 { b'-' } else { b'+' });
            let a = off.unsigned_abs();
            let hh = (a / 3600) as i32;
            let mm = (a / 60 % 60) as i32;
            if hh >= 100 {
                out.extend_from_slice(hh.to_string().as_bytes());
            } else {
                two(out, hh, b'0');
            }
            two(out, mm, b'0');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tm() -> Tm {
        Tm {
            sec: 5,
            min: 4,
            hour: 3,
            mday: 7,
            mon: 11,
            year: 126,
            gmtoff: 9 * 3600,
            zone: b"JST".to_vec(),
            ..Tm::default()
        }
    }

    #[test]
    fn fast_matches_strftime() {
        let tz = Tz::new(Some(b"UTC0"));
        for f in [
            &b"%b %e  %Y"[..],
            b"%b %e %H:%M",
            b"%Y-%m-%d %H:%M:%S.%N %z",
            b"%Y-%m-%d ",
            b"%m-%d %H:%M",
            b"%%x",
        ] {
            let fmt = TimeFormat::new([f.to_vec(), f.to_vec()], tz.clone());
            assert!(fmt.fast[0].is_some());
            let mut a = Vec::new();
            fmt.format(&mut a, &tm(), 123, false);
            let time = Time {
                tm: &tm(),
                ns: 123,
                tz: Some(&tz),
            };
            let b = nstrftime(1001, f, &time).unwrap();
            assert_eq!(a, b, "{}", String::from_utf8_lossy(f));
        }
    }
}
