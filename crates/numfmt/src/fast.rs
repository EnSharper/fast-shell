//! よくある形の数値 (符号 + 18 桁までの整数部 + 18 桁までの小数部 + 単位) の高速な変換。
//!
//! GNU の `long double` の計算と同じ結果になる場合だけを扱い、それ以外は `None` を返して
//! [`crate::convert`] の経路 (`F80` で GNU と同じ順序の計算を行う) に任せる。
//! エラーや警告になる入力もすべて `None` にする。
//!
//! 計算の方法は 2 つある。
//!
//! 1. 値が 10^18 未満の整数の場合 ([`Fast::integer`]): 単位の大きさでの割り算と丸めを 64 ビットの
//!    整数の割り算 1 回で行う。GNU は 1000 で割るたびに 64 ビットの仮数に丸めるが、結果は
//!    正確な商を丸めたものと同じになる (理由は [`Fast::integer`] のコメントを参照)。
//! 2. それ以外 ([`Fast::real`]): [`Pos`] (0 でない正規化数だけを表す、仮数と指数の組) で GNU と
//!    同じ順序の演算を行う。`F80` と違って種類 (0・無限大・NaN) の分岐が無い。また、`F80` の
//!    コピーは符号の後ろの詰め物の 7 バイトを重なる 2 回の 4 バイトの読み書きで写すので、続けて
//!    写すとストアフォワーディングに失敗して遅い。`Pos` はレジスタに載るのでこれが起きない。

use crate::args::{Options, Round, Scale};

/// 整数の経路と、表示する桁の並びの上限 (10^18)。
const LIMIT: u64 = 1_000_000_000_000_000_000;

const POW10: [u64; 19] = {
    let mut t = [1u64; 19];
    let mut i = 1;
    while i < t.len() {
        t[i] = t[i - 1] * 10;
        i += 1;
    }
    t
};

/// 0 でない正の正規化数 (`mant × 2^exp`、`mant >= 2^63`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pos {
    mant: u64,
    exp: i32,
}

impl Pos {
    /// `m × 2^e` (`m != 0`) を最近接偶数に丸める。
    #[inline(always)]
    const fn round(m: u128, e: i32) -> Pos {
        let lz = m.leading_zeros();
        let m = m << lz;
        let exp = e - lz as i32 + 64;
        let hi = (m >> 64) as u64;
        let lo = m as u64;
        let half = 1 << 63;
        let up = lo > half || (lo == half && hi & 1 == 1);
        let (mant, carry) = hi.overflowing_add(up as u64);
        if carry {
            Pos {
                mant: 1 << 63,
                exp: exp + 1,
            }
        } else {
            Pos { mant, exp }
        }
    }

    /// 0 でない整数 (正確)。
    #[inline(always)]
    fn from_u64(v: u64) -> Pos {
        let lz = v.leading_zeros();
        Pos {
            mant: v << lz,
            exp: -(lz as i32),
        }
    }

    #[inline(always)]
    fn mul(self, other: Pos) -> Pos {
        Pos::round(
            u128::from(self.mant) * u128::from(other.mant),
            self.exp + other.exp,
        )
    }

    #[inline(always)]
    fn div(self, other: Pos) -> Pos {
        // 商がちょうど 64 ビットになるように割られる数をずらす
        let s = if self.mant >= other.mant { 63 } else { 64 };
        let num = u128::from(self.mant) << s;
        let den = u128::from(other.mant);
        let q = (num / den) as u64;
        let r = (num - u128::from(q) * den) as u64;
        // 余り × 2 と割る数の比較 (`r > other.mant - r` は桁あふれしない形)
        let rest = other.mant - r;
        let up = r > rest || (r == rest && q & 1 == 1);
        let exp = self.exp - other.exp - s;
        match q.checked_add(u64::from(up)) {
            Some(mant) => Pos { mant, exp },
            None => Pos {
                mant: 1 << 63,
                exp: exp + 1,
            },
        }
    }

    /// `int + self` (`self < 1`、`0 < int < 2^60`)。
    #[inline(always)]
    fn add_int(self, int: u64) -> Pos {
        // 67 ビットの小数部で揃える。和は 2^67 以上なので丸めで落とすビットは 4 ビット以上あり、
        // それより下の 0 でないビットは最下位のビットに集めてよい
        const FRAC: u32 = 67;
        debug_assert!(self.exp <= -64 && int > 0 && int < 1 << 60);
        let s = (self.exp.unsigned_abs() - 64).min(127);
        let f = u128::from(self.mant) << (FRAC - 64);
        let sticky = f & ((1u128 << s) - 1) != 0;
        Pos::round(
            ((u128::from(int) << FRAC) + (f >> s)) | u128::from(sticky),
            -(FRAC as i32),
        )
    }

    #[inline(always)]
    fn ge(self, other: Pos) -> bool {
        (self.exp, self.mant) >= (other.exp, other.mant)
    }

    /// 整数に丸める (GNU の `simple_round`)。2^60 以上なら `None`。
    #[inline(always)]
    fn to_int(self, mode: Mode) -> Option<u64> {
        if self.exp > -4 {
            return None;
        }
        let s = self.exp.unsigned_abs();
        if s > 64 {
            // 0.5 未満
            return Some(match mode {
                Mode::Up => 1,
                Mode::Down => 0,
                // 0.5 を足した結果が 1 に丸められるのは 0.5 の直前の値だけ
                Mode::Nearest => u64::from(s == 65 && self.mant == u64::MAX),
            });
        }
        // 小数部が 64 ビットの固定小数点
        let fixed = u128::from(self.mant) << (64 - s);
        Some(match mode {
            Mode::Up => (fixed >> 64) as u64 + u64::from(fixed as u64 != 0),
            Mode::Down => (fixed >> 64) as u64,
            Mode::Nearest => {
                // GNU は 0.5 を足して (ここで仮数が 64 ビットに丸められる) から切り捨てる
                let sum = Pos::round(fixed + (1 << 63), -64);
                match sum.exp.unsigned_abs() {
                    64.. => 0,
                    s => sum.mant >> s,
                }
            }
        })
    }
}

/// 絶対値の丸め方 (`--round` と符号から決まる)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Up,
    Down,
    /// 0.5 を足して切り捨てる。
    Nearest,
}

/// 単位の大きさのべき乗。
#[derive(Clone, Copy, Debug)]
struct Units {
    /// `base^p` (10^18 を超えるものは `u64::MAX`。1 以上を掛けると必ず [`LIMIT`] 以上になる)。
    int: [u64; 11],
    /// GNU の `powerld (base, p)`。1000^9 と 1024^p は正確で、1000^10 は 1000^9 に 1000 を
    /// 掛けて 1 回丸めたものなので、正確な値を 1 回丸めた値と同じ。
    real: [Pos; 11],
}

impl Units {
    const fn new(base: u64) -> Units {
        let mut int = [u64::MAX; 11];
        let mut real = [Pos {
            mant: 1 << 63,
            exp: -63,
        }; 11];
        let mut v: u128 = 1;
        let mut p = 0;
        while p < 11 {
            if v <= LIMIT as u128 {
                int[p] = v as u64;
            }
            real[p] = Pos::round(v, 0);
            v *= base as u128;
            p += 1;
        }
        Units { int, real }
    }
}

static SI: Units = Units::new(1000);
static IEC: Units = Units::new(1024);

/// 読み取った数値 `±(int + frac / 10^frac_len) × unit^power`。
#[derive(Clone, Copy, Debug)]
pub struct Parsed {
    neg: bool,
    int: u64,
    frac: u64,
    frac_len: usize,
    iec: bool,
    power: usize,
    /// 単位が付いているか (付いていれば入力の精度は 0 になる)。
    has_unit: bool,
}

/// 変換した数値の文字列。
#[derive(Clone, Copy, Debug)]
pub struct Text {
    /// `END` の手前に詰めて入れる ([`fsh_common::out::Out::write_range`] が後ろの余白ごと写す)。
    buf: [u8; Text::CAP],
    start: usize,
}

impl Text {
    /// 符号・18 桁・小数点と 0・単位 2 文字の最大 24 バイトと、後ろの余白。
    const CAP: usize = 64;
    const END: usize = 30;

    pub const fn new() -> Text {
        Text {
            buf: [0; Text::CAP],
            start: Text::END,
        }
    }

    /// 改行などの 1 バイトを後ろに付けたバッファと、その範囲。
    #[inline(always)]
    pub fn terminated(&mut self, delim: u8) -> (&[u8], usize, usize) {
        self.buf[Text::END] = delim;
        (&self.buf, self.start, Text::END + 1)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buf[self.start..Text::END]
    }
}

/// 高速な変換器。
#[derive(Debug)]
pub struct Fast {
    scale_from: Scale,
    scale_to: Scale,
    round: Round,
    from_unit: u64,
    to_unit: u64,
    user_precision: Option<usize>,
}

impl Fast {
    /// このオプションを扱えなければ `None`。
    pub fn new(o: &Options) -> Option<Fast> {
        let user_precision = match o.user_precision {
            Some(p) => Some(usize::try_from(p).ok().filter(|&p| p <= 17)?),
            None => None,
        };
        if o.zero_padding_width != 0 {
            return None;
        }
        Some(Fast {
            scale_from: o.scale_from,
            scale_to: o.scale_to,
            round: o.round,
            from_unit: o.from_unit,
            to_unit: o.to_unit,
            user_precision,
        })
    }

    /// `buf[pos..]` の先頭の数値を読む。数値の直後は `end` のバイトでなければならない。
    #[inline(always)]
    pub fn parse(&self, buf: &[u8], pos: usize, end: u8) -> Option<(Parsed, usize)> {
        let neg = *buf.get(pos)? == b'-';
        let start = pos + usize::from(neg);
        let (int, mut i) = digits(buf, start)?;
        let mut n = Parsed {
            neg,
            int,
            frac: 0,
            frac_len: 0,
            iec: false,
            power: 0,
            has_unit: false,
        };
        if *buf.get(i)? == b'.' {
            let (frac, e) = digits(buf, i + 1)?;
            n.frac = frac;
            n.frac_len = e - (i + 1);
            i = e;
        }
        let c = *buf.get(i)?;
        if c == end {
            return (self.scale_from != Scale::IecI).then_some((n, i));
        }
        if self.scale_from == Scale::None {
            return None;
        }
        n.power = match unit_power(c) {
            0 => return None,
            p => usize::from(p),
        };
        n.has_unit = true;
        i += 1;
        n.iec = matches!(self.scale_from, Scale::Iec | Scale::IecI);
        if matches!(self.scale_from, Scale::Auto | Scale::IecI) {
            if *buf.get(i)? == b'i' {
                n.iec = true;
                i += 1;
            } else if self.scale_from == Scale::IecI {
                return None;
            }
        }
        (*buf.get(i)? == end).then_some((n, i))
    }

    /// 変換して `text` に入れる。扱えなければ `None` (`text` の内容は使えない)。
    // `Text` を戻り値にすると、1 行ごとに 64 バイトのコピーが何度も起きて遅い
    #[inline(always)]
    pub fn convert(&self, n: &Parsed, text: &mut Text) -> Option<()> {
        let units = if n.iec { &IEC } else { &SI };
        let precision = match self.user_precision {
            Some(p) => p,
            None if n.has_unit => 0,
            None => n.frac_len,
        };
        let mode = match (self.round, n.neg) {
            (Round::Ceiling, false) | (Round::Floor, true) | (Round::FromZero, _) => Mode::Up,
            (Round::Ceiling, true) | (Round::Floor, false) | (Round::ToZero, _) => Mode::Down,
            (Round::Nearest, _) => Mode::Nearest,
        };
        if n.frac == 0 && self.to_unit == 1 {
            let v = n
                .int
                .checked_mul(units.int[n.power])
                .and_then(|v| v.checked_mul(self.from_unit))
                .filter(|&v| v < LIMIT);
            if let Some(v) = v {
                if self.scale_to == Scale::None {
                    // 整数の丸めは何も変えないので、小数部に 0 を並べるだけ
                    return layout(n.neg, v, 0, precision, b"", text);
                }
                if self.integer(n.neg, v, mode, text).is_some() {
                    return Some(());
                }
            }
        }
        self.real(n, units, precision, mode, text)
    }

    /// 10^18 未満の整数 `v` を `--to` の単位に変換する。
    ///
    /// GNU の計算 (1000 での割り算を `p` 回、必要なら 10 倍、丸め) を、正確な商の丸めで置き換える。
    ///
    /// - 途中の計算は多くても 7 回 (`p <= 5`、10 倍、`nearest` の 0.5 の足し算) で、1 回ごとの
    ///   相対誤差は 2^-64 以下なので、誤差の合計は 2^-61 より小さい。
    /// - 比べる相手 (1000・10 との大小、丸めの境目の整数と半整数) と正確な値が等しくなければ、
    ///   その相対的な差は 1/v > 2^-60 以上ある (`v × 10^a` と境目 × 1000^p はどちらも
    ///   10^a の倍数。半整数との比較では 2 倍した両辺が 2 × 10^a の倍数)。`nearest` では 0.5 を足して
    ///   から比べるので差は 2/3 以上に縮むが、(2/3) × 10^-18 > 1.5 × 2^-61 は誤差の合計
    ///   7 × 2^-64 < 2^-61 より大きい。このため大小は変わらない。
    /// - 正確な値が境目と等しい場合、10 倍しなければ途中の値はすべて正確。10 倍する場合は
    ///   最後の 1000 での割り算まで正確で、境目は 0.5 刻みの 20000 個しか無く (`--format=%.1f` では
    ///   1000 未満まで 10 倍する)、10 倍すると境目にちょうど戻ることをテスト (`tenths_round_trip`)
    ///   で確かめている。
    ///
    /// 1024 での割り算は正確で、`v × 10 < 2^64` なので 10 倍も正確。
    /// 100 倍以上する場合 (`--format=%.2f` など) は境目に戻るとは限らないので扱わない。
    #[inline(always)]
    fn integer(&self, neg: bool, v: u64, mode: Mode, text: &mut Text) -> Option<()> {
        let iec = self.scale_to != Scale::Si;
        let (units, power) = if iec {
            (&IEC, (63 - (v | 1).leading_zeros() as usize) / 10)
        } else {
            // 単位は入力ごとに変わるので、分岐せずに数える
            let p = SI.int[1..6].iter().map(|&u| usize::from(v >= u)).sum();
            (&SI, p)
        };
        if power == 0 {
            return layout(neg, v, 0, self.user_precision.unwrap_or(0), b"", text);
        }
        let unit = units.int[power];
        let adjust = match self.user_precision {
            Some(p) if p > 1 => return None,
            Some(p) => p,
            None => usize::from(v < 10 * unit),
        };
        let scaled = v * POW10[adjust];
        let (q, r) = if iec {
            (scaled >> (10 * power), scaled & (unit - 1))
        } else {
            (scaled / unit, scaled % unit)
        };
        let up = match mode {
            Mode::Up => r != 0,
            Mode::Down => false,
            Mode::Nearest => 2 * r >= unit,
        };
        self.finish(neg, q + u64::from(up), adjust, power, text)
    }

    /// GNU と同じ順序の `long double` の演算で変換する。
    #[inline(always)]
    fn real(
        &self,
        n: &Parsed,
        units: &Units,
        precision: usize,
        mode: Mode,
        text: &mut Text,
    ) -> Option<()> {
        let none = self.scale_to == Scale::None;
        if n.int == 0 && n.frac == 0 {
            let prec = if none {
                precision
            } else {
                self.user_precision.unwrap_or(0)
            };
            return layout(false, 0, 0, prec, b"", text);
        }
        // simple_strtod_float
        let mut val = if n.frac == 0 {
            Pos::from_u64(n.int)
        } else {
            let frac = Pos::from_u64(n.frac).div(Pos::from_u64(POW10[n.frac_len]));
            if n.int == 0 {
                frac
            } else {
                frac.add_int(n.int)
            }
        };
        if n.power != 0 {
            val = val.mul(units.real[n.power]);
        }
        if self.from_unit != 1 || self.to_unit != 1 {
            val = val
                .mul(Pos::from_u64(self.from_unit))
                .div(Pos::from_u64(self.to_unit));
        }
        if none {
            // 10^18 未満の結果なら `value too large to be printed` にはならない
            if precision != 0 {
                val = val.mul(Pos::from_u64(*POW10.get(precision)?));
            }
            let r = val.to_int(mode)?;
            return layout(n.neg, r, precision, precision, b"", text);
        }
        // 2^100 未満なら単位は Q まで、10 進で 31 桁までなので、エラーにはならない
        if val.exp > 100 - 64 {
            return None;
        }
        // expld
        let iec = self.scale_to != Scale::Si;
        let mut power = 0;
        if iec {
            let e = val.exp + 63;
            if e >= 10 {
                power = e as usize / 10;
                val.exp -= 10 * power as i32;
            }
        } else {
            while val.ge(SI.real[1]) {
                val = val.div(SI.real[1]);
                power += 1;
            }
        }
        let adjust = match self.user_precision {
            Some(p) => p.min(3 * power),
            None => usize::from(!val.ge(Pos::from_u64(10))),
        };
        if adjust != 0 {
            val = val.mul(Pos::from_u64(POW10[adjust]));
        }
        self.finish(n.neg, val.to_int(mode)?, adjust, power, text)
    }

    /// 丸めた後の処理。値は `r / 10^adjust` を 1 回丸めたもの。
    #[inline(always)]
    fn finish(
        &self,
        neg: bool,
        mut r: u64,
        adjust: usize,
        mut power: usize,
        text: &mut Text,
    ) -> Option<()> {
        const UNIT_CHARS: &[u8; 11] = b"\0KMGTPEZYRQ";
        let base = if self.scale_to == Scale::Si {
            1000
        } else {
            1024
        };
        // 丸めで単位の大きさに達した場合 (それより大きくはならない)
        let one = POW10[adjust];
        if r == one.checked_mul(base)? {
            r = one;
            power += 1;
        }
        let i = [*UNIT_CHARS.get(power)?, b'i'];
        let unit = match (power, self.scale_to) {
            (0, _) => &i[..0],
            (_, Scale::IecI) => &i[..],
            _ => &i[..1],
        };
        let prec = match self.user_precision {
            Some(p) => p,
            None if r != 0 && r < 10 * one && power > 0 => 1,
            None if adjust == 0 => 0,
            None => {
                // 小数点以下 1 桁に丸めた値を %.0Lf で表示する (最近接偶数丸め)
                let (q, d) = (r / 10, r % 10);
                let up = d > 5 || (d == 5 && q & 1 == 1);
                return layout_signed(neg && r != 0, q + u64::from(up), 0, 0, unit, text);
            }
        };
        layout(neg, r, adjust, prec, unit, text)
    }
}

/// `±r / 10^adjust` を小数点以下 `prec` 桁 (`prec >= adjust`) で書く。
///
/// GNU が表示するのは `r / 10^adjust` を仮数 64 ビットに丸めた値だが、桁の並びが 10^18 未満なら
/// 丸めの誤差は最後の桁の半分より小さいので、`%.{prec}Lf` の結果はこの桁の並びになる。
/// 丸めた結果が整数の 0 なら符号は付かない (`simple_round` が整数を経由するため)。
#[inline(always)]
fn layout(
    neg: bool,
    r: u64,
    adjust: usize,
    prec: usize,
    unit: &[u8],
    text: &mut Text,
) -> Option<()> {
    layout_signed(neg && r != 0, r, adjust, prec, unit, text)
}

#[inline(always)]
fn layout_signed(
    neg: bool,
    r: u64,
    adjust: usize,
    prec: usize,
    unit: &[u8],
    text: &mut Text,
) -> Option<()> {
    let mut v = if prec == adjust {
        r
    } else {
        r.checked_mul(*POW10.get(prec - adjust)?)?
    };
    if v >= LIMIT || prec > 18 {
        return None;
    }
    let buf = &mut text.buf;
    let mut i = Text::END - unit.len();
    for (d, &u) in buf[i..].iter_mut().zip(unit) {
        *d = u;
    }
    if prec > 0 {
        for _ in 0..prec {
            i -= 1;
            buf[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        i -= 1;
        buf[i] = b'.';
    }
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    if neg {
        i -= 1;
        buf[i] = b'-';
    }
    text.start = i;
    Some(())
}

/// 単位の文字のべき乗 (単位でなければ 0)。
#[inline(always)]
fn unit_power(c: u8) -> u8 {
    const TABLE: [u8; 256] = {
        let mut t = [0u8; 256];
        let chars = b"KMGTPEZYRQ";
        let mut i = 0;
        while i < chars.len() {
            t[chars[i] as usize] = i as u8 + 1;
            i += 1;
        }
        t
    };
    TABLE[usize::from(c)]
}

/// `buf[start..]` の先頭の 1〜18 桁の数字の値と、その終わりの位置。
/// 数字が無いか、19 桁以上 (先頭の 0 を含む) なら `None`。
#[inline(always)]
fn digits(buf: &[u8], start: usize) -> Option<(u64, usize)> {
    let mut i = start;
    let mut v = 0u64;
    // 8 バイトずつ読む (桁数は入力ごとに変わるので、1 桁ずつ読むと分岐予測に失敗する)
    while let Some((chunk, _)) = buf.get(i..).and_then(|b| b.split_first_chunk::<8>()) {
        let t = u64::from_le_bytes(*chunk) ^ 0x3030_3030_3030_3030;
        // 数字でないバイトの上位 4 ビットを立てる (桁上がりは後ろのバイトにしか影響しない)
        let other = (t.wrapping_add(0x0606_0606_0606_0606) | t) & 0xf0f0_f0f0_f0f0_f0f0;
        let n = other.trailing_zeros() as usize / 8;
        if n == 0 {
            break;
        }
        i += n;
        if i - start > 18 {
            return None;
        }
        // 数字を上位のバイトに寄せ、足りない桁を 0 で埋める
        let t = t << (64 - 8 * n);
        let t = t.wrapping_mul(10).wrapping_add(t >> 8);
        let mask = 0x0000_00ff_0000_00ff;
        let hi = (t & mask).wrapping_mul(100 + (1_000_000 << 32));
        let lo = ((t >> 16) & mask).wrapping_mul(1 + (10_000 << 32));
        v = v * POW10[n] + (hi.wrapping_add(lo) >> 32);
        if n < 8 {
            return Some((v, i));
        }
    }
    while let Some(d) = buf.get(i).map(|b| b.wrapping_sub(b'0')).filter(|&d| d < 10) {
        if i - start >= 18 {
            return None;
        }
        v = v * 10 + u64::from(d);
        i += 1;
    }
    (i > start).then_some((v, i))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fsh_common::f80::{Kind, F80};

    fn f80(v: Pos) -> F80 {
        F80 {
            neg: false,
            kind: Kind::Finite {
                mant: v.mant,
                exp: v.exp,
            },
        }
    }

    /// 固定シードの擬似乱数 (xorshift64)。
    fn next(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    /// `Fast::integer` の前提: 0.5 刻みの境目 `k / 2` の 10 分の 1 は、1000 で割って 10 倍すると
    /// ちょうど元に戻る。
    #[test]
    fn tenths_round_trip() {
        let (ten, thousand) = (F80::from_u64(10), F80::from_u64(1000));
        for k in 1..=20_000u64 {
            let x = F80::from_u64(k * 50) / thousand;
            assert_eq!(x * ten, F80::from_u64(k) / F80::from_u64(2), "{k}");
        }
    }

    #[test]
    fn arithmetic_matches_f80() {
        let mut seed = 0x1234_5678_9abc_def1;
        for i in 0..200_000 {
            let r = next(&mut seed);
            // 境目に近い仮数も混ぜる
            let mant = |v: u64| match v % 4 {
                0 => 1 << 63 | v >> 58,
                1 => u64::MAX - (v >> 58),
                2 => (v >> 40 | 1 << 24) << 39,
                _ => v | 1 << 63,
            };
            let a = Pos {
                mant: mant(next(&mut seed)),
                exp: -((r % 140) as i32),
            };
            let b = Pos {
                mant: mant(next(&mut seed)),
                exp: -((r >> 32) as i32 & 63),
            };
            assert_eq!(f80(a.mul(b)), f80(a) * f80(b), "{a:?} {b:?}");
            assert_eq!(f80(a.div(b)), f80(a) / f80(b), "{a:?} {b:?}");
            assert_eq!(a.ge(b), !f80(a).lt(f80(b)), "{a:?} {b:?}");
            let small = Pos {
                exp: a.exp - 64,
                ..a
            };
            let int = (next(&mut seed) >> (4 + i % 59)) | 1;
            assert_eq!(
                f80(small.add_int(int)),
                F80::from_u64(int) + f80(small),
                "{small:?} {int}"
            );
        }
    }

    #[test]
    fn units_match_powerld() {
        for (units, base) in [(&SI, 1000), (&IEC, 1024)] {
            let mut v = F80::ONE;
            for p in 0..11 {
                assert_eq!(f80(units.real[p]), v, "{base}^{p}");
                if units.int[p] != u64::MAX {
                    assert_eq!(F80::from_u64(units.int[p]), v, "{base}^{p}");
                }
                v = v * F80::from_u64(base);
            }
        }
    }

    #[test]
    fn digit_runs() {
        for len in 0..=20usize {
            for pad in [0, 1, 7, 8, 20] {
                for stop in [b'\n', b'.', b'/', b':', b'K', 0xff, 0] {
                    let run: String = "12345678901234567890"[..len].to_owned();
                    let mut buf = run.clone().into_bytes();
                    buf.push(stop);
                    // 後ろに続く数字を読み込まない
                    buf.resize(len + 1 + pad, b'9');
                    let want = (1..=18)
                        .contains(&len)
                        .then(|| (run.parse::<u64>().unwrap(), len));
                    assert_eq!(digits(&buf, 0), want, "{len} {pad} {stop}");
                }
            }
            // 入力の終わりまで数字が続く場合
            let run = "9".repeat(len);
            let want = (1..=18)
                .contains(&len)
                .then(|| (run.parse::<u64>().unwrap(), len));
            assert_eq!(digits(run.as_bytes(), 0), want);
        }
    }
}
