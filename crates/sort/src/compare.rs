//! 行の比較 (GNU sort の `keycompare`・`compare` と、各種の比較関数)。
//!
//! 文字列の比較は常にバイト列の大小で行う。glibc の C.UTF-8 の照合順序はコードポイント順
//! (`strcoll` が `strcmp` と同じ) なので、C・POSIX・C.UTF-8 では GNU と同じ結果になる。

use std::cmp::Ordering;

use fsh_common::ctype::field_sep;
use fsh_common::f80::{self, Kind, F80};
use fsh_common::filevercmp::filevercmp;
use fsh_common::md5::Md5;

use crate::fastdec;
use crate::key::{key_bounds, Ignore, Key, Tab};

/// 比較の設定。
#[derive(Clone)]
pub struct Comparator {
    pub keys: Vec<Key>,
    pub tab: Tab,
    /// 最後の比較 (行全体のバイト比較) を逆順にする (`-r`)。
    pub reverse: bool,
    /// `-s`: 最後の比較をしない。
    pub stable: bool,
    /// `-u`: 最後の比較をしない (同じキーの行を 1 つにする)。
    pub unique: bool,
    /// `LC_COLLATE` が C・POSIX 以外 (GNU の `hard_LC_COLLATE`)。`-R` のハッシュの入力が変わる。
    pub hard_collate: bool,
    /// `-R` の MD5 の初期状態 (乱数の 16 バイトを処理した状態)。
    pub random_state: Option<Md5>,
}

/// `diff` の符号を `reversed` なら反転する (GNU の `diff_reversed`)。
#[inline]
fn diff_reversed(diff: Ordering, reversed: bool) -> Ordering {
    if reversed {
        diff.reverse()
    } else {
        diff
    }
}

/// C 文字列として読むときの `s[i]` (範囲外は NUL)。
#[inline]
fn at(s: &[u8], i: usize) -> u8 {
    s.get(i).copied().unwrap_or(0)
}

#[inline]
fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

fn skip_blanks(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&c| field_sep(c)).count();
    &s[n..]
}

/// gnulib の `fraccompare` (小数点は `.`)。
fn fraccompare(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    if at(a, 0) == b'.' && at(b, 0) == b'.' {
        loop {
            i += 1;
            j += 1;
            if at(a, i) != at(b, j) {
                break;
            }
            if !is_digit(at(a, i)) {
                return Ordering::Equal;
            }
        }
        let (ca, cb) = (at(a, i), at(b, j));
        if is_digit(ca) && is_digit(cb) {
            return ca.cmp(&cb);
        }
        if is_digit(ca) {
            return trailing_nonzero(a, i);
        }
        if is_digit(cb) {
            return trailing_nonzero(b, j).reverse();
        }
        return Ordering::Equal;
    }
    if at(a, 0) == b'.' {
        return trailing_nonzero(a, 1);
    }
    if at(b, 0) == b'.' {
        return trailing_nonzero(b, 1).reverse();
    }
    Ordering::Equal
}

/// `s[i..]` の 0 を読み飛ばした後に数字があれば `Greater`。
fn trailing_nonzero(s: &[u8], mut i: usize) -> Ordering {
    while at(s, i) == b'0' {
        i += 1;
    }
    if is_digit(at(s, i)) {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

/// gnulib の `strnumcmp` (小数点は `.`、桁区切りなし)。
pub fn strnumcmp(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0usize, 0usize);
    let mut ta = at(a, 0);
    let mut tb = at(b, 0);
    if ta == b'-' {
        loop {
            i += 1;
            ta = at(a, i);
            if ta != b'0' {
                break;
            }
        }
        if tb != b'-' {
            if ta == b'.' {
                loop {
                    i += 1;
                    ta = at(a, i);
                    if ta != b'0' {
                        break;
                    }
                }
            }
            if is_digit(ta) {
                return Ordering::Less;
            }
            while tb == b'0' {
                j += 1;
                tb = at(b, j);
            }
            if tb == b'.' {
                loop {
                    j += 1;
                    tb = at(b, j);
                    if tb != b'0' {
                        break;
                    }
                }
            }
            return if is_digit(tb) {
                Ordering::Less
            } else {
                Ordering::Equal
            };
        }
        loop {
            j += 1;
            tb = at(b, j);
            if tb != b'0' {
                break;
            }
        }
        while ta == tb && is_digit(ta) {
            i += 1;
            ta = at(a, i);
            j += 1;
            tb = at(b, j);
        }
        if (ta == b'.' && !is_digit(tb)) || (tb == b'.' && !is_digit(ta)) {
            return fraccompare(&b[j.min(b.len())..], &a[i.min(a.len())..]);
        }
        let tmp = tb.cmp(&ta);
        let log_a = count_digits(a, &mut i, ta);
        let log_b = count_digits(b, &mut j, tb);
        if log_a != log_b {
            return if log_a < log_b {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        }
        if log_a == 0 {
            return Ordering::Equal;
        }
        tmp
    } else if tb == b'-' {
        loop {
            j += 1;
            tb = at(b, j);
            if tb != b'0' {
                break;
            }
        }
        if tb == b'.' {
            loop {
                j += 1;
                tb = at(b, j);
                if tb != b'0' {
                    break;
                }
            }
        }
        if is_digit(tb) {
            return Ordering::Greater;
        }
        while ta == b'0' {
            i += 1;
            ta = at(a, i);
        }
        if ta == b'.' {
            loop {
                i += 1;
                ta = at(a, i);
                if ta != b'0' {
                    break;
                }
            }
        }
        if is_digit(ta) {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    } else {
        while ta == b'0' {
            i += 1;
            ta = at(a, i);
        }
        while tb == b'0' {
            j += 1;
            tb = at(b, j);
        }
        while ta == tb && is_digit(ta) {
            i += 1;
            ta = at(a, i);
            j += 1;
            tb = at(b, j);
        }
        if (ta == b'.' && !is_digit(tb)) || (tb == b'.' && !is_digit(ta)) {
            return fraccompare(&a[i.min(a.len())..], &b[j.min(b.len())..]);
        }
        let tmp = ta.cmp(&tb);
        let log_a = count_digits(a, &mut i, ta);
        let log_b = count_digits(b, &mut j, tb);
        if log_a != log_b {
            return if log_a < log_b {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        if log_a == 0 {
            return Ordering::Equal;
        }
        tmp
    }
}

/// 現在の文字 `c` (= `s[*i]`) から続く数字の個数を数え、`*i` を進める。
fn count_digits(s: &[u8], i: &mut usize, mut c: u8) -> usize {
    let mut n = 0;
    while is_digit(c) {
        n += 1;
        *i += 1;
        c = at(s, *i);
    }
    n
}

/// GNU の `numcompare` (`-n`)。
pub fn numcompare(a: &[u8], b: &[u8]) -> Ordering {
    strnumcmp(skip_blanks(a), skip_blanks(b))
}

/// 数値の文字列を読み (数字・小数点のみ)、最大の数字と終わりの位置を返す
/// (GNU の `traverse_raw_number`。桁区切りは無い)。
pub fn traverse_raw_number(s: &[u8], start: usize) -> (u8, usize) {
    let mut p = start;
    let mut max_digit = 0u8;
    while is_digit(at(s, p)) {
        max_digit = max_digit.max(at(s, p));
        p += 1;
    }
    if at(s, p) == b'.' {
        p += 1;
        while is_digit(at(s, p)) {
            max_digit = max_digit.max(at(s, p));
            p += 1;
        }
    }
    (max_digit, p)
}

/// 単位の文字の大きさ (GNU の `unit_order`)。
pub fn unit_order(c: u8) -> i32 {
    match c {
        b'K' | b'k' => 1,
        b'M' => 2,
        b'G' => 3,
        b'T' => 4,
        b'P' => 5,
        b'E' => 6,
        b'Z' => 7,
        b'Y' => 8,
        b'R' => 9,
        b'Q' => 10,
        _ => 0,
    }
}

/// GNU の `find_unit_order`。`s` は空白を読み飛ばした後の文字列。
pub fn find_unit_order(s: &[u8]) -> i32 {
    let minus = at(s, 0) == b'-';
    let (max_digit, p) = traverse_raw_number(s, usize::from(minus));
    if max_digit > b'0' {
        let order = unit_order(at(s, p));
        if minus {
            -order
        } else {
            order
        }
    } else {
        0
    }
}

/// GNU の `human_numcompare` (`-h`)。
pub fn human_numcompare(a: &[u8], b: &[u8]) -> Ordering {
    let a = skip_blanks(a);
    let b = skip_blanks(b);
    find_unit_order(a)
        .cmp(&find_unit_order(b))
        .then_with(|| strnumcmp(a, b))
}

/// `strtold` で読んだ値。`None` は数値として読めなかった。
pub fn parse_general(s: &[u8]) -> Option<F80> {
    if let Some(v) = fastdec::parse(s) {
        return Some(v);
    }
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    let r = f80::strtold(&s[..end]);
    (r.len != 0).then_some(r.value)
}

/// GNU の `general_numcompare` (`-g`) を、読み終えた値で行う。
pub fn general_cmp_values(a: Option<F80>, b: Option<F80>) -> Ordering {
    let (a, b) = match (a, b) {
        (None, None) => return Ordering::Equal,
        (None, Some(_)) => return Ordering::Less,
        (Some(_), None) => return Ordering::Greater,
        (Some(a), Some(b)) => (a, b),
    };
    if let Some(o) = a.partial_cmp(b) {
        return o;
    }
    match (a.is_nan(), b.is_nan()) {
        // 数値は NaN より後ろ
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        // NaN 同士は `%Lf` の表示 (`-nan` と `nan`) の strcmp で比べる
        _ => b.neg.cmp(&a.neg),
    }
}

/// GNU の `general_numcompare`。
pub fn general_numcompare(a: &[u8], b: &[u8]) -> Ordering {
    general_cmp_values(parse_general(a), parse_general(b))
}

/// 月の名前 (C ロケールの略称)。
const MONTHS: [&[u8; 3]; 12] = [
    b"JAN", b"FEB", b"MAR", b"APR", b"MAY", b"JUN", b"JUL", b"AUG", b"SEP", b"OCT", b"NOV", b"DEC",
];

/// GNU の `getmonth`。月の番号 (1〜12、不明なら 0) と、名前の直後の位置を返す。
pub fn getmonth(s: &[u8]) -> (u8, usize) {
    let start = s.iter().take_while(|&&c| field_sep(c)).count();
    if s.len() >= start + 3 {
        let name = [
            s[start].to_ascii_uppercase(),
            s[start + 1].to_ascii_uppercase(),
            s[start + 2].to_ascii_uppercase(),
        ];
        if let Some(m) = MONTHS.iter().position(|m| **m == name) {
            return (m as u8 + 1, start + 3);
        }
    }
    (0, 0)
}

impl Comparator {
    /// キー `text` の `-R` のハッシュ値 (GNU の `compare_random` の MD5)。
    pub fn random_digest(&self, text: &[u8]) -> [u8; 16] {
        let mut h = self.random_state.clone().unwrap_or_default();
        if self.hard_collate {
            // strxfrm (C.UTF-8 では恒等変換) した NUL 区切りの各部分を、終端の NUL を
            // 含めて順に処理する
            for_each_xfrm_segment(text, |seg| h.update(seg));
        } else {
            h.update(text);
        }
        h.finalize()
    }

    /// GNU の `compare_random`。
    fn compare_random(&self, a: &[u8], b: &[u8]) -> Ordering {
        let da = self.random_digest(a);
        let db = self.random_digest(b);
        da.cmp(&db).then_with(|| {
            if self.hard_collate {
                let mut xa = Vec::new();
                let mut xb = Vec::new();
                for_each_xfrm_segment(a, |s| xa.extend_from_slice(s));
                for_each_xfrm_segment(b, |s| xb.extend_from_slice(s));
                xa.cmp(&xb)
            } else {
                a.cmp(b)
            }
        })
    }

    /// 1 つのキーを比べる (変換・無視の済んでいない生のキー)。
    fn compare_one_key(&self, key: &Key, ta: &[u8], tb: &[u8]) -> Ordering {
        let special = key.is_numeric() || key.month || key.random || key.version;
        if special {
            if key.ignore != Ignore::None || key.translate {
                let ca = transform(ta, key);
                let cb = transform(tb, key);
                return self.compare_special(key, &ca, &cb);
            }
            return self.compare_special(key, ta, tb);
        }
        if key.ignore != Ignore::None {
            let ignore = key.ignore;
            let mut ia = ta.iter().filter(|&&c| !ignore.ignores(c));
            let mut ib = tb.iter().filter(|&&c| !ignore.ignores(c));
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(&x), Some(&y)) => {
                        let (x, y) = if key.translate {
                            (x.to_ascii_uppercase(), y.to_ascii_uppercase())
                        } else {
                            (x, y)
                        };
                        if x != y {
                            return x.cmp(&y);
                        }
                    }
                }
            }
        }
        if key.translate {
            let n = ta.len().min(tb.len());
            for i in 0..n {
                let (x, y) = (ta[i].to_ascii_uppercase(), tb[i].to_ascii_uppercase());
                if x != y {
                    return x.cmp(&y);
                }
            }
            return ta.len().cmp(&tb.len());
        }
        ta.cmp(tb)
    }

    fn compare_special(&self, key: &Key, a: &[u8], b: &[u8]) -> Ordering {
        if key.numeric {
            numcompare(a, b)
        } else if key.general_numeric {
            general_numcompare(a, b)
        } else if key.human_numeric {
            human_numcompare(a, b)
        } else if key.month {
            getmonth(a).0.cmp(&getmonth(b).0)
        } else if key.random {
            self.compare_random(a, b)
        } else {
            filevercmp(a, b)
        }
    }

    /// キーで比べる (GNU の `keycompare`)。`first` は最初のキーの範囲 (計算済みの行だけ)。
    pub fn keycompare(&self, a: &[u8], b: &[u8], first: KeyPos) -> Ordering {
        for (n, key) in self.keys.iter().enumerate() {
            let (pa, pb) = if n == 0 { first } else { (None, None) };
            let (ba, la) = pa.unwrap_or_else(|| key_bounds(a, key, self.tab));
            let (bb, lb) = pb.unwrap_or_else(|| key_bounds(b, key, self.tab));
            // 終了位置が開始位置より前なら空のキー
            let ta = &a[ba..la.max(ba)];
            let tb = &b[bb..lb.max(bb)];
            let diff = self.compare_one_key(key, ta, tb);
            if diff != Ordering::Equal {
                return diff_reversed(diff, key.reverse);
            }
        }
        Ordering::Equal
    }

    /// 行を比べる (GNU の `compare`)。
    pub fn compare(&self, a: &[u8], b: &[u8], first: KeyPos) -> Ordering {
        if !self.keys.is_empty() {
            let diff = self.keycompare(a, b, first);
            if diff != Ordering::Equal || self.unique || self.stable {
                return diff;
            }
        }
        self.compare_lines(a, b)
    }

    /// 行全体をバイト順で比べる (キーが無いときの比較と、最後の手段の比較)。
    pub fn compare_lines(&self, a: &[u8], b: &[u8]) -> Ordering {
        diff_reversed(a.cmp(b), self.reverse)
    }
}

/// 行 a と行 b の最初のキーの範囲 (`(開始, 終了)`。`None` なら比べるときに求める)。
pub type KeyPos = (Option<(usize, usize)>, Option<(usize, usize)>);

/// `-d` / `-i` / `-f` を適用したキーの写し。
fn transform(s: &[u8], key: &Key) -> Vec<u8> {
    s.iter()
        .filter(|&&c| !key.ignore.ignores(c))
        .map(|&c| {
            if key.translate {
                c.to_ascii_uppercase()
            } else {
                c
            }
        })
        .collect()
}

/// `strxfrm` (C.UTF-8 では恒等変換) で変換した NUL 区切りの各部分を、終端の NUL を含めて渡す。
fn for_each_xfrm_segment(text: &[u8], mut f: impl FnMut(&[u8])) {
    let mut p = 0;
    while p < text.len() {
        let q = memchr::memchr(0, &text[p..]).map_or(text.len(), |i| p + i);
        f(&text[p..q]);
        f(b"\0");
        p = q + 1;
    }
}

/// F80 の大小関係を保つ (同じ値なら同じ) 63 ビット未満の符号なし整数 (絶対値)。
fn f80_magnitude_code(v: F80) -> u64 {
    match v.kind {
        Kind::Zero => 0,
        Kind::Finite { mant, exp } => {
            let e = (i64::from(exp) - i64::from(f80::MIN_EXP)) as u64;
            1 + ((e << 46) | (mant >> F80_REST_BITS))
        }
        Kind::Inf => 1 << 62,
        Kind::Nan => 0,
    }
}

/// 最初のキーの比較用の値。
///
/// `code` は比較の順序を保つ (小さければキーも小さいか等しい)。`exact` な値同士は、
/// `(code, rest)` の順序がキーの順序と一致し、どちらも等しければキーも必ず等しい。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefix {
    pub code: u64,
    pub exact: bool,
    /// `code` に入りきらなかった部分 (上位の `rest_bits` ビットに詰め、残りは 0)。
    pub rest: u64,
    /// `rest` の幅 (64 未満)。`exact` で `code` が等しい値同士では必ず等しい。
    pub rest_bits: u32,
}

impl Prefix {
    /// `code` だけで表した値。
    fn new(code: u64, exact: bool) -> Prefix {
        Prefix {
            code,
            exact,
            rest: 0,
            rest_bits: 0,
        }
    }

    /// `rest` を逆の順序にする。
    fn reverse_rest(&mut self) {
        self.rest ^= !(u64::MAX >> self.rest_bits);
    }

    /// 比較の順序を逆にする。
    fn reversed(mut self) -> Prefix {
        self.code = !self.code;
        self.reverse_rest();
        self
    }

    /// 絶対値の値 `self` (`code` は 2^63 以下) に符号を付ける。
    fn signed(mut self, neg: bool) -> Prefix {
        if neg {
            self.code = (1 << 63) - self.code;
            self.reverse_rest();
        } else {
            self.code += 1 << 63;
        }
        self
    }
}

/// F80 の仮数のうち `f80_magnitude_code` に入らない下位のビット数。
const F80_REST_BITS: u32 = 18;

/// `-g` の比較用の値。
pub fn general_prefix(v: Option<F80>) -> Prefix {
    match v {
        None => Prefix::new(0, true),
        // NaN は符号だけで比べる
        Some(v) if v.is_nan() => Prefix::new(if v.neg { 1 } else { 2 }, true),
        Some(v) => {
            let mut p = Prefix::new(f80_magnitude_code(v), true);
            if let Kind::Finite { mant, .. } = v.kind {
                p.rest = mant << (64 - F80_REST_BITS);
                p.rest_bits = F80_REST_BITS;
            }
            p.signed(v.neg)
        }
    }
}

/// `-n` の比較用の値。`s` は空白を読み飛ばす前のキー。
pub fn numeric_prefix(s: &[u8]) -> Prefix {
    let s = skip_blanks(s);
    let mut i = 0;
    let neg = at(s, 0) == b'-';
    if neg {
        i = 1;
    }
    while at(s, i) == b'0' {
        i += 1;
    }
    let int_start = i;
    while is_digit(at(s, i)) {
        i += 1;
    }
    let int_len = i - int_start;
    const CAP: usize = 0x7fff;
    /// `rest` に詰める整数部の桁数の上限 (合わせて 20 桁で、64 ビットの整数がすべて入る)。
    const REST_DIGITS: usize = 8;
    // 整数部と小数部の桁がすべて入ったか (入らなかった桁がすべて 0 の場合を含む)
    let mut exact = int_len < CAP;
    let mut rest = 0;
    let mut rest_bits = 0;
    let code: u64 = if int_len >= CAP {
        (CAP as u64) << 48
    } else {
        // 整数部と小数部の先頭 12 桁を 4 ビットずつ詰める
        let mut bcd: u64 = 0;
        let mut n = 0;
        let mut j = int_start;
        while n < 12 && j < i {
            bcd = bcd << 4 | u64::from(s[j] - b'0');
            n += 1;
            j += 1;
        }
        if int_len > 12 {
            // 整数部の残りの桁は rest に詰める (幅は code に入っている桁数で決まる)
            let end = i.min(int_start + 12 + REST_DIGITS);
            for &c in &s[j..end] {
                rest = rest << 4 | u64::from(c - b'0');
            }
            rest_bits = 4 * (end - j) as u32;
            rest <<= 64 - rest_bits;
            exact &= s[end..i].iter().all(|&c| c == b'0');
        }
        if at(s, i) == b'.' {
            let mut k = i + 1;
            while n < 12 && is_digit(at(s, k)) {
                bcd = bcd << 4 | u64::from(s[k] - b'0');
                n += 1;
                k += 1;
            }
            while at(s, k) == b'0' {
                k += 1;
            }
            exact &= !is_digit(at(s, k));
        }
        bcd <<= 4 * (12 - n);
        ((int_len as u64) << 48) | bcd
    };
    Prefix {
        code,
        exact,
        rest,
        rest_bits,
    }
    .signed(neg)
}

/// `-h` の比較用の値。
pub fn human_prefix(s: &[u8]) -> Prefix {
    let t = skip_blanks(s);
    let order = find_unit_order(t);
    let num = numeric_prefix(t);
    let code = (((order + 10) as u64) << 59) | (num.code >> 5);
    // rest は使わないので、あれば正確でない扱いにする
    Prefix::new(
        code,
        num.exact && num.rest_bits == 0 && num.code & 0x1f == 0,
    )
}

/// テキストのキー (`-d` / `-i` / `-f` を適用) の先頭 8 バイト (足りなければ 0 で埋める)。
pub fn text_prefix(s: &[u8], key: Option<&Key>) -> u64 {
    match key {
        Some(k) if k.ignore != Ignore::None || k.translate => {
            let mut v = 0u64;
            let mut n = 0;
            for &c in s {
                if k.ignore.ignores(c) {
                    continue;
                }
                let c = if k.translate {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                v = v << 8 | u64::from(c);
                n += 1;
                if n == 8 {
                    return v;
                }
            }
            if n == 0 {
                0
            } else {
                v << (8 * (8 - n))
            }
        }
        _ => bytes_prefix(s),
    }
}

/// `s` の先頭 8 バイトをビッグエンディアンで読んだ値 (足りなければ 0 で埋める)。
#[inline]
pub fn bytes_prefix(s: &[u8]) -> u64 {
    if s.len() >= 8 {
        u64::from_be_bytes(s[..8].try_into().unwrap_or([0; 8]))
    } else {
        let mut buf = [0u8; 8];
        buf[..s.len()].copy_from_slice(s);
        u64::from_be_bytes(buf)
    }
}

impl Comparator {
    /// 行全体の比較 (`compare_lines`) の順序を保つ 64 ビットの値。
    #[inline]
    pub fn line_prefix(&self, line: &[u8]) -> u64 {
        let p = bytes_prefix(line);
        if self.reverse {
            !p
        } else {
            p
        }
    }

    /// 行 `line` の最初のキー (キーが無ければ行全体) の比較用の値。
    /// `bounds` は最初のキーの範囲。
    pub fn prefix(&self, line: &[u8], bounds: (usize, usize)) -> Prefix {
        let Some(key) = self.keys.first() else {
            return Prefix::new(self.line_prefix(line), false);
        };
        let (b, l) = bounds;
        let text = &line[b..l.max(b)];
        let special = key.is_numeric() || key.month || key.random || key.version;
        let p = if special && (key.ignore != Ignore::None || key.translate) {
            let t = transform(text, key);
            self.special_prefix(key, &t)
        } else if special {
            self.special_prefix(key, text)
        } else {
            Prefix::new(text_prefix(text, Some(key)), false)
        };
        if key.reverse {
            p.reversed()
        } else {
            p
        }
    }

    fn special_prefix(&self, key: &Key, text: &[u8]) -> Prefix {
        if key.numeric {
            numeric_prefix(text)
        } else if key.general_numeric {
            general_prefix(parse_general(text))
        } else if key.human_numeric {
            human_prefix(text)
        } else if key.month {
            Prefix::new(u64::from(getmonth(text).0), true)
        } else if key.random {
            let d = self.random_digest(text);
            Prefix::new(
                u64::from_be_bytes(d[..8].try_into().unwrap_or([0; 8])),
                false,
            )
        } else {
            // -V は先頭で決められないので、常に比べ直す
            Prefix::new(0, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(a: &str, b: &str) -> Ordering {
        numcompare(a.as_bytes(), b.as_bytes())
    }

    #[test]
    fn numeric() {
        assert_eq!(n("1", "2"), Ordering::Less);
        assert_eq!(n("10", "9"), Ordering::Greater);
        assert_eq!(n("-1", "1"), Ordering::Less);
        assert_eq!(n("-0", "0"), Ordering::Equal);
        assert_eq!(n("1.50", "1.5"), Ordering::Equal);
        assert_eq!(n("  007", "7"), Ordering::Equal);
        assert_eq!(n("-10", "-9"), Ordering::Less);
        assert_eq!(n("-.5", "-0.4"), Ordering::Less);
        assert_eq!(n("abc", ""), Ordering::Equal);
        assert_eq!(n(".1", "0.09"), Ordering::Greater);
    }

    #[test]
    fn numeric_prefix_is_monotone() {
        let vals = [
            "-100",
            "-99.5",
            "-1",
            "-0.5",
            "-0",
            "0",
            "",
            "x",
            "0.0001",
            "0.5",
            "1",
            "1.5",
            "9",
            "10",
            "99",
            "100",
            "1000000000000000000",
        ];
        for a in vals {
            for b in vals {
                let o = n(a, b);
                let pa = numeric_prefix(a.as_bytes());
                let pb = numeric_prefix(b.as_bytes());
                assert_prefix(o, pa, pb, a, b);
                if o == Ordering::Equal {
                    assert_eq!(pa, pb, "{a} {b}");
                }
            }
        }
    }

    /// 値が比較の順序 `o` を保ち、正確な値同士ならキーの順序と一致することを確かめる。
    fn assert_prefix(o: Ordering, pa: Prefix, pb: Prefix, a: &str, b: &str) {
        for (pa, pb) in [(pa, pb), (pb.reversed(), pa.reversed())] {
            match o {
                Ordering::Less => assert!(pa.code <= pb.code, "{a} {b}"),
                Ordering::Greater => assert!(pa.code >= pb.code, "{a} {b}"),
                Ordering::Equal => {}
            }
            if pa.exact && pb.exact {
                assert_eq!((pa.code, pa.rest).cmp(&(pb.code, pb.rest)), o, "{a} {b}");
                if pa.code == pb.code {
                    assert_eq!(pa.rest_bits, pb.rest_bits, "{a} {b}");
                }
            }
        }
    }

    #[test]
    fn exact_prefix_means_equal_key() {
        let vals = [
            "",
            "x",
            "-",
            ".",
            "-.",
            "0",
            "-0",
            "0.0",
            "00",
            "-x",
            "1",
            "1.",
            "1.0",
            "01",
            "1.50",
            "1.5",
            "-1",
            "-1.",
            "-1.0",
            ".05",
            "0.05",
            "0.5",
            "123456789012",
            "123456789012.",
            "123456789012.0",
            "123456789012.5",
            "-123456789012.5",
            "-123456789012",
            "1234567890123",
            "1234567890124",
            "12345678901.2",
            "12345678901.23",
            "1234567890120",
            "1234567890120.0",
            "1234567890120.01",
            "-1234567890120",
            "12345678901200",
            "123456789012345678901",
            "123456789012345678902",
            "123456789012345678900",
            "-18446744073709551615",
            "-18446744073709551614",
            "-0.1",
            "1e-1",
            "0.10000000000000000001",
            "0.1000000000000000000001",
            "-0.10000000000000000001",
            "0x1.8p1",
            "3",
            "0x1.8000000000000002p1",
            "0x1p-16444",
            "-0x1p-16445",
            "3.3621031431120935063e-4932",
            "3.3621031431120935059e-4932",
            "1e-5000",
            "-1e5000",
            "12345678901.24",
            "1.00000000000",
            "1.000000000001",
            "1.0000000000001",
            "1K",
            "1.0K",
            "1M",
            "0K",
            "-1K",
            "1234567890K",
            "12345678901K",
            "12345678902K",
            "12345678903K",
            "inf",
            "-inf",
            "nan",
            "-nan",
            "0x1p-16445",
            "1e-4950",
            "1e4932",
            "9007199254740993",
            "9007199254740992",
            "18446744073709551615",
            "18446744073709551614",
            "0.1",
            "0.10",
            "0.1000000000000000000000001",
        ];
        for a in vals {
            for b in vals {
                let (x, y) = (a.as_bytes(), b.as_bytes());
                assert_prefix(numcompare(x, y), numeric_prefix(x), numeric_prefix(y), a, b);
                assert_prefix(
                    human_numcompare(x, y),
                    human_prefix(x),
                    human_prefix(y),
                    a,
                    b,
                );
                let (ga, gb) = (parse_general(x), parse_general(y));
                let o = general_cmp_values(ga, gb);
                assert_prefix(o, general_prefix(ga), general_prefix(gb), a, b);
            }
        }
        assert!(numeric_prefix(b"abc").exact);
        assert!(numeric_prefix(b"18446744073709551615").exact);
        assert!(!numeric_prefix(b"123456789012345678901").exact);
        assert!(!human_prefix(b"1234567890123").exact);
        // 入らなかった桁がすべて 0 なら正確
        assert!(numeric_prefix(b"1.0000000000000").exact);
        assert!(numeric_prefix(b"-1234567890120.00").exact);
        assert!(!numeric_prefix(b"1.0000000000001").exact);
        assert!(!numeric_prefix(b"1234567890120.01").exact);
        assert!(general_prefix(None).exact);
    }

    #[test]
    fn human() {
        let h = |a: &str, b: &str| human_numcompare(a.as_bytes(), b.as_bytes());
        assert_eq!(h("2K", "1M"), Ordering::Less);
        assert_eq!(h("1023", "1K"), Ordering::Less);
        assert_eq!(h("-1M", "-1K"), Ordering::Less);
        assert_eq!(h("0K", "1"), Ordering::Less);
    }

    #[test]
    fn months() {
        assert_eq!(getmonth(b"  jan"), (1, 5));
        assert_eq!(getmonth(b"Decx"), (12, 3));
        assert_eq!(getmonth(b"ja"), (0, 0));
    }

    #[test]
    fn month_prefix_is_exact() {
        let cmp = Comparator {
            keys: vec![Key {
                month: true,
                ..Key::new()
            }],
            tab: None,
            reverse: false,
            stable: false,
            unique: false,
            hard_collate: false,
            random_state: None,
        };
        let vals = ["", "x", "ja", "JAN", " jan", "Janx", "feb", "FEB 2", "DEC"];
        for a in vals {
            for b in vals {
                let (x, y) = (a.as_bytes(), b.as_bytes());
                let (pa, pb) = (cmp.prefix(x, (0, x.len())), cmp.prefix(y, (0, y.len())));
                assert!(pa.exact && pb.exact, "{a} {b}");
                assert_eq!(
                    pa.code.cmp(&pb.code),
                    getmonth(x).0.cmp(&getmonth(y).0),
                    "{a} {b}"
                );
            }
        }
    }

    #[test]
    fn general() {
        let g = |a: &str, b: &str| general_numcompare(a.as_bytes(), b.as_bytes());
        assert_eq!(g("x", "nan"), Ordering::Less);
        assert_eq!(g("nan", "-inf"), Ordering::Less);
        assert_eq!(g("-nan", "nan"), Ordering::Less);
        assert_eq!(g("1e3", "999"), Ordering::Greater);
        assert_eq!(g("-0", "0"), Ordering::Equal);
        assert_eq!(g("0x10", "15"), Ordering::Greater);
    }
}
