//! 接尾辞付きの数値引数の解析 (gnulib の `xstrtoumax` / `xdectoumax`、glibc の `strtoumax` 相当)。
//!
//! `head -n 5k` や `tail -c +1MiB` のような、GNU coreutils の数値オプションと
//! 同じ意味で数値を解析する。既定は 10 進数 ([`xstrtoumax`])。基数を指定する場合は
//! [`xstrtoumax_base`] / [`strtoumax`] を使う。結果は `u64` (`uintmax_t` 相当)。
//!
//! # 使い方
//!
//! エラー時に GNU と同じメッセージを出すだけなら [`xdectoumax`] と [`error_message`] を使う。
//! 符号付きなら [`xdectoimax`]、`0x`・`0` の前置で基数を決めるなら [`xnumtoumax`] /
//! [`xnumtoimax`] を使う。
//!
//! ```
//! use fsh_common::xstrtol::{self, SIZE_SUFFIXES};
//!
//! // head -n 2k
//! assert_eq!(xstrtol::xdectoumax(b"2k", 0, u64::MAX, SIZE_SUFFIXES), Ok(2048));
//!
//! // head -n 1x → "invalid number of lines: '1x'"
//! let err = xstrtol::xdectoumax(b"1x", 0, u64::MAX, SIZE_SUFFIXES).unwrap_err();
//! assert_eq!(
//!     xstrtol::error_message("invalid number of lines", b"1x", err, false),
//!     "invalid number of lines: '1x'"
//! );
//!
//! // head -c 1Q → "invalid number of bytes: '1Q': Value too large for defined data type"
//! let err = xstrtol::xdectoumax(b"1Q", 0, u64::MAX, SIZE_SUFFIXES).unwrap_err();
//! assert_eq!(
//!     xstrtol::error_message("invalid number of bytes", b"1Q", err, false),
//!     "invalid number of bytes: '1Q': Value too large for defined data type"
//! );
//! ```
//!
//! 状態を細かく見たい場合 (tail の旧形式 `tail -5b` のように一部のエラーを無視する場合など) は
//! [`xstrtoumax`] を使う。戻り値の [`Parsed`] には値・状態・解析を終えた位置・
//! `strtoumax` 自体が `ERANGE` になったか (GNU で `errno` が `ERANGE` のまま残るか) が入る。
//! tail の旧形式のエラーメッセージ (`invalid number: '-99999999999999999999999': Numerical
//! result out of range`) は [`obsolete_error_message`] で組み立てられる。
//!
//! # 符号
//!
//! `-` で始まる値は無効になるため、`head -n -5` の `-` は各コマンド側で取り除いてから渡す。
//! `+` は 1 個だけそのまま受け付けるので、`tail -n +5` は `"+5"` をそのまま渡せばよく、
//! コマンド側は「先頭から数える」フラグ (GNU の `from_start`) を立てるだけでよい。
//!
//! # 解析規則 (gnulib と同じ)
//!
//! - 先頭の空白 (C ロケールの `isspace`: 空白・`\t` `\n` `\v` `\f` `\r`) は読み飛ばす。
//!   空白の後に `-` が来たら無効 ([`Status::Invalid`])。`+` は 1 個だけ許す。
//! - [`xstrtoumax`] は常に 10 進数。`0x10` は `0` の後ろに不正な接尾辞 `x`、`010` は 10。
//!   基数を指定する場合は [`xstrtoumax_base`] を使う (0 なら前置で基数を決める。
//!   数字列の規則は [`strtoumax`] を参照)。
//! - 数字が無くても、文字列の**先頭文字**が有効な接尾辞なら数値を 1 とみなす (`k` = 1024)。
//! - 接尾辞の意味: `b`=512、`B`=1024、`c`=1、`w`=2、`k`/`K`=1024、`M`/`m`=1024²、
//!   `G`/`g`=1024³、`T`/`t`=1024⁴、`P`=1024⁵、`E`=1024⁶、`Z`=1024⁷、`Y`=1024⁸、
//!   `R`=1024⁹、`Q`=1024¹⁰。いずれも `valid_suffixes` に含まれる文字だけが有効。
//! - `valid_suffixes` に `0` を含む場合、`k` `K` `M` `m` `G` `g` `T` `t` `P` `E` `Z` `Y` `R` `Q`
//!   の後ろに `B` か `D` (底が 1000 になる。例 `kB`=1000) または `iB` (底は 1024 のまま。
//!   例 `KiB`=1024) を付けられる。
//! - 値があふれた場合は `u64::MAX` に飽和し、[`Status::Overflow`] になる。
//!   あふれた上に不正な接尾辞がある場合は [`Status::InvalidSuffixCharWithOverflow`]。
//! - C 文字列と同じく、NUL バイト以降は無視する。
//!
//! # GNU との差異
//!
//! - `errno` の文字列は glibc の文言 (`Value too large for defined data type`、
//!   `Numerical result out of range`) に固定している。macOS / Windows の GNU 版が出す
//!   `strerror` の文言とは異なる場合がある。

use crate::ctype::is_space;
use crate::getopt::OptionName;
use crate::quote;

/// head / tail の `-n` / `-c` で使う接尾辞の集合 (GNU の `"bkKmMGTPEZYRQ0"`)。
pub const SIZE_SUFFIXES: &str = "bkKmMGTPEZYRQ0";

/// `EOVERFLOW` の glibc の文言。
pub const EOVERFLOW_MESSAGE: &str = "Value too large for defined data type";

/// `ERANGE` の glibc の文言。
pub const ERANGE_MESSAGE: &str = "Numerical result out of range";

/// [`xstrtoumax`] の結果の状態 (gnulib の `strtol_error`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// 正常 (`LONGINT_OK`)。
    Ok,
    /// 値があふれた (`LONGINT_OVERFLOW`)。値は `u64::MAX` に飽和する。
    Overflow,
    /// 不正な接尾辞がある (`LONGINT_INVALID_SUFFIX_CHAR`)。値はそこまでの解析結果。
    InvalidSuffixChar,
    /// あふれた上に不正な接尾辞がある (`LONGINT_INVALID_SUFFIX_CHAR_WITH_OVERFLOW`)。
    InvalidSuffixCharWithOverflow,
    /// 数値として解釈できない (`LONGINT_INVALID`)。
    Invalid,
}

impl Status {
    /// あふれを含むか (`err & LONGINT_OVERFLOW`)。
    pub fn has_overflow(self) -> bool {
        matches!(
            self,
            Status::Overflow | Status::InvalidSuffixCharWithOverflow
        )
    }

    /// 不正な接尾辞を含むか (`err & LONGINT_INVALID_SUFFIX_CHAR`)。
    pub fn has_invalid_suffix(self) -> bool {
        matches!(
            self,
            Status::InvalidSuffixChar | Status::InvalidSuffixCharWithOverflow
        )
    }

    /// 不正な接尾辞を無視した状態 (`err & ~LONGINT_INVALID_SUFFIX_CHAR`)。
    pub fn without_invalid_suffix(self) -> Status {
        match self {
            Status::InvalidSuffixChar => Status::Ok,
            Status::InvalidSuffixCharWithOverflow => Status::Overflow,
            s => s,
        }
    }

    fn from_flags(overflow: bool, invalid_suffix: bool) -> Status {
        match (overflow, invalid_suffix) {
            (false, false) => Status::Ok,
            (true, false) => Status::Overflow,
            (false, true) => Status::InvalidSuffixChar,
            (true, true) => Status::InvalidSuffixCharWithOverflow,
        }
    }
}

/// [`xstrtoumax`] (`T` が `u64`) と [`xstrtoimax`] (`T` が `i64`) の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parsed<T = u64> {
    /// 解析した値。[`Status::Invalid`] のときは 0。あふれた場合は型の最大値
    /// (符号付きで負の値があふれた場合は最小値) に飽和する。
    pub value: T,
    /// 状態。
    pub status: Status,
    /// 解析を終えた位置 (gnulib の `*ptr` に相当するバイト位置)。
    /// 不正な接尾辞がある場合はその文字の位置、[`Status::Invalid`] のときは 0。
    pub end: usize,
    /// 数字列そのものが `T` に収まらなかったか (`strtoumax` / `strtoimax` が `ERANGE` を返した)。
    ///
    /// GNU でこの関数の直後に `errno` を表示すると、これが真なら
    /// `Numerical result out of range` ([`ERANGE_MESSAGE`])、偽なら何も付かない。
    /// 接尾辞の倍率であふれた場合は偽のまま。
    pub digits_overflow: bool,
}

impl<T> Parsed<T> {
    /// この解析の直後に GNU が `error (..., errno, ...)` で表示する `strerror(errno)` の文言。
    ///
    /// gnulib の `xstrtoumax` 直後の `errno` は、数字列が `u64` に収まらなかったとき
    /// (`strtoumax` の `ERANGE`) だけ非 0 になる。接尾辞の倍率であふれた場合は 0 のまま。
    /// tail の旧形式 (`tail -5` 等) のように、`xstrtoumax` の結果をそのまま
    /// `error (EXIT_FAILURE, errno, ...)` に渡すコマンドで使う。
    pub fn errno_message(&self) -> Option<&'static str> {
        self.digits_overflow.then_some(ERANGE_MESSAGE)
    }
}

/// [`strtoumax`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strtoumax {
    /// 変換した値。あふれた場合は `u64::MAX`、変換できなければ 0。
    /// `-` で始まる場合は C と同じく符号を反転した値 (`u64` での 2 の補数) になる。
    pub value: u64,
    /// 解析を終えた位置 (C の `*endptr` に相当するバイト位置)。
    /// 変換できなければ 0 (先頭の空白・符号も読まなかったことになる)。
    pub end: usize,
    /// 値が `u64` に収まらなかったか (`errno` が `ERANGE` になる)。
    pub overflow: bool,
}

/// glibc の `strtoumax(s, &end, base)` と同じ規則で `s` を解析する。
///
/// - 先頭の空白 (C ロケールの `isspace`) を読み飛ばし、`+` か `-` を 1 個だけ許す。
///   `-` なら値の符号を反転する (C と同じく `-1` は `u64::MAX`)。
/// - `base` は 0 または 2〜36。英字の数字は大文字・小文字を区別しない。
/// - `base` が 16 なら `0x` / `0X` の前置を読み飛ばす。0 なら前置で基数を決める
///   (`0x` / `0X` なら 16、`0b` / `0B` なら 2、それ以外の `0` なら 8、そうでなければ 10)。
/// - `0b` / `0B` の前置 (`base` が 0 か 2 のとき) は、C23 の規則に従う glibc 2.38 以降
///   (`_GNU_SOURCE` でビルドした GNU coreutils を含む) の挙動に合わせている。GNU 9.4 では
///   od・ls・install・mknod・stty などが基数 0 で解析するため、この違いは出力に表れる。
///   macOS・Windows や古い glibc でビルドした GNU 版は `0b10` を `0` と接尾辞 `b` として扱うので、
///   それらと比べる場合はコマンドのドキュメントに差異として書く。
/// - 前置の後ろに数字が無い場合 (`0x`、`0xg` 等) は、先頭の `0` だけを読んで 0 を返し、
///   [`Strtoumax::end`] は `x` / `b` の位置になる (glibc と同じ)。
/// - あふれた場合も数字を最後まで読み、値は `u64::MAX` になる。
/// - C 文字列と同じく、NUL バイトで解析を終える。
///
/// # Panics
///
/// `base` が 0 でも 2〜36 でもない場合。基数 1 は glibc では `EINVAL`、37 以上や負の値は
/// gnulib の `xstrtol` の `assure` で異常終了になる。どちらも呼び出し側の誤りなのでパニックにする。
pub fn strtoumax(s: &[u8], base: u32) -> Strtoumax {
    assert!(
        base == 0 || (2..=36).contains(&base),
        "strtoumax: invalid base {base}"
    );
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let no_conversion = Strtoumax {
        value: 0,
        end: 0,
        overflow: false,
    };

    let mut i = 0;
    while is_space(at(i)) {
        i += 1;
    }
    let negative = at(i) == b'-';
    if matches!(at(i), b'+' | b'-') {
        i += 1;
    }

    // 前置 (`0x` / `0b`) と基数を決める
    let mut base = base;
    let mut prefixed = false;
    if at(i) == b'0' {
        let prefix = at(i + 1).to_ascii_lowercase();
        if (base == 0 || base == 16) && prefix == b'x' {
            base = 16;
            prefixed = true;
        } else if (base == 0 || base == 2) && prefix == b'b' {
            base = 2;
            prefixed = true;
        } else if base == 0 {
            base = 8;
        }
    } else if base == 0 {
        base = 10;
    }
    if prefixed {
        i += 2;
    }

    let digits_start = i;
    let mut value: u64 = 0;
    let mut overflow = false;
    while let Some(d) = digit_value(at(i), base) {
        match value
            .checked_mul(u64::from(base))
            .and_then(|v| v.checked_add(u64::from(d)))
        {
            Some(v) => value = v,
            None => overflow = true,
        }
        i += 1;
    }

    if i == digits_start {
        // `0x` / `0b` の後ろに数字が無ければ、`0` だけを読んだことにする (glibc と同じ)
        if prefixed {
            return Strtoumax {
                value: 0,
                end: i - 1,
                overflow: false,
            };
        }
        return no_conversion;
    }

    let value = if overflow {
        u64::MAX
    } else if negative {
        value.wrapping_neg()
    } else {
        value
    };
    Strtoumax {
        value,
        end: i,
        overflow,
    }
}

/// [`strtoimax`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strtoimax {
    /// 変換した値。あふれた場合は `i64::MAX` (負なら `i64::MIN`)、変換できなければ 0。
    pub value: i64,
    /// 解析を終えた位置 (C の `*endptr` に相当するバイト位置)。変換できなければ 0。
    pub end: usize,
    /// 値が `i64` に収まらなかったか (`errno` が `ERANGE` になる)。
    pub overflow: bool,
}

/// glibc の `strtoimax(s, &end, base)` と同じ規則で `s` を解析する。
///
/// 規則は [`strtoumax`] と同じ (空白・符号・前置・NUL の扱い)。値が `i64` の範囲を超えた
/// 場合は `i64::MAX` か `i64::MIN` に飽和し、[`Strtoimax::overflow`] が真になる。
///
/// # Panics
///
/// `base` が 0 でも 2〜36 でもない場合 ([`strtoumax`] と同じ)。
pub fn strtoimax(s: &[u8], base: u32) -> Strtoimax {
    let r = strtoumax(s, base);
    if r.end == 0 {
        return Strtoimax {
            value: 0,
            end: 0,
            overflow: false,
        };
    }
    // 変換できたなら、空白の後の最初の文字が符号 (strtoumax が読んだもの)
    let negative = s.iter().copied().find(|&c| !is_space(c)) == Some(b'-');
    let (value, overflow) = if negative {
        // strtoumax は負の値を 2 の補数で返す (あふれたら u64::MAX のまま)
        let magnitude = r.value.wrapping_neg();
        if r.overflow || magnitude > 1 << 63 {
            (i64::MIN, true)
        } else {
            ((magnitude as i64).wrapping_neg(), false)
        }
    } else if r.overflow || r.value > i64::MAX as u64 {
        (i64::MAX, true)
    } else {
        (r.value as i64, false)
    };
    Strtoimax {
        value,
        end: r.end,
        overflow,
    }
}

/// C の `strtol (s, &end, 10)` で `s` 全体を読めたとき (`*end == '\0'`) の値。範囲外は
/// `i64` に飽和させる。先頭の空白と符号を受け付け、数字が無い・後ろに余りがあれば `None`。
pub(crate) fn strtol_whole(s: &[u8]) -> Option<i64> {
    let r = strtoimax(s, 10);
    (r.end != 0 && r.end == s.len()).then_some(r.value)
}

/// `c` を基数 `base` の数字として読んだ値。数字でなければ `None`。
fn digit_value(c: u8, base: u32) -> Option<u32> {
    char::from(c).to_digit(base)
}

/// gnulib の `xstrtoumax(s, &end, 10, &val, valid_suffixes)` と同じ意味で `s` を解析する。
///
/// `valid_suffixes` が `None` なら gnulib の `NULL` と同じく任意の後続文字を許し、
/// 数字列の直後で解析を終える ([`Parsed::end`] で位置がわかる)。
/// `Some("")` なら接尾辞を一切許さない。
///
/// 10 以外の基数で解析する場合は [`xstrtoumax_base`] を使う。
pub fn xstrtoumax(s: &[u8], valid_suffixes: Option<&str>) -> Parsed {
    xstrtoumax_base(s, 10, valid_suffixes)
}

/// gnulib の `xstrtoumax(s, &end, base, &val, valid_suffixes)` と同じ意味で `s` を解析する。
///
/// 数字列の解析は [`strtoumax`] と同じ規則 (`base` は 0 または 2〜36、`0x` 等の前置を含む)。
/// 空白の後の `-` は無効 ([`Status::Invalid`])。接尾辞の扱いは [`xstrtoumax`] と同じ。
///
/// ```
/// use fsh_common::xstrtol::{xstrtoumax_base, Status};
///
/// // tr の `[c*n]` の繰り返し回数: 0 で始まれば 8 進数、そうでなければ 10 進数
/// let n = b"017]";
/// let base = if n[0] == b'0' { 8 } else { 10 };
/// let r = xstrtoumax_base(n, base, None);
/// assert_eq!((r.value, r.status, r.end), (15, Status::Ok, 3));
///
/// // 基数 16 では `0x` を読み飛ばす
/// assert_eq!(xstrtoumax_base(b"0x1f", 16, Some("")).value, 31);
/// ```
///
/// # Panics
///
/// `base` が 0 でも 2〜36 でもない場合 ([`strtoumax`] と同じ)。
pub fn xstrtoumax_base(s: &[u8], base: u32, valid_suffixes: Option<&str>) -> Parsed {
    // C 文字列と同じく NUL で終わるものとして扱う
    let s = until_nul(s);
    // 符号なし型では、空白の後の '-' を無効とする
    if s.iter().copied().find(|&c| !is_space(c)) == Some(b'-') {
        return Parsed {
            value: 0,
            status: Status::Invalid,
            end: 0,
            digits_overflow: false,
        };
    }
    let r = strtoumax(s, base);
    with_suffix(
        s,
        (r.end != 0).then_some((r.value, r.end, r.overflow)),
        valid_suffixes,
    )
}

/// gnulib の `xstrtoimax(s, &end, 10, &val, valid_suffixes)` と同じ意味で `s` を解析する
/// ([`xstrtoumax`] の符号付き版)。
///
/// `-` で始まる値も受け付ける。あふれた場合は `i64::MAX` (負なら `i64::MIN`) に飽和し、
/// [`Status::Overflow`] になる。接尾辞の扱い (倍率・数字が無い場合の 1) は [`xstrtoumax`] と
/// 同じで、倍率を掛けてあふれた場合も符号に応じて飽和する。
///
/// ```
/// use fsh_common::xstrtol::{xstrtoimax, Status};
///
/// let r = xstrtoimax(b"-2k", Some("k"));
/// assert_eq!((r.value, r.status), (-2048, Status::Ok));
/// assert_eq!(xstrtoimax(b"-9223372036854775809", Some("")).status, Status::Overflow);
/// ```
pub fn xstrtoimax(s: &[u8], valid_suffixes: Option<&str>) -> Parsed<i64> {
    xstrtoimax_base(s, 10, valid_suffixes)
}

/// gnulib の `xstrtoimax(s, &end, base, &val, valid_suffixes)` と同じ意味で `s` を解析する
/// ([`xstrtoumax_base`] の符号付き版。数字列の規則は [`strtoimax`] と同じ)。
///
/// # Panics
///
/// `base` が 0 でも 2〜36 でもない場合 ([`strtoumax`] と同じ)。
pub fn xstrtoimax_base(s: &[u8], base: u32, valid_suffixes: Option<&str>) -> Parsed<i64> {
    let s = until_nul(s);
    let r = strtoimax(s, base);
    with_suffix(
        s,
        (r.end != 0).then_some((r.value, r.end, r.overflow)),
        valid_suffixes,
    )
}

/// C 文字列として見た部分 (NUL より前)。
fn until_nul(s: &[u8]) -> &[u8] {
    match s.iter().position(|&c| c == 0) {
        Some(n) => &s[..n],
        None => s,
    }
}

/// [`xstrtoumax_base`] と [`xstrtoimax_base`] が扱う整数 (gnulib の `__strtol_t`)。
trait StrtolInt: Copy {
    const ZERO: Self;
    const ONE: Self;
    /// `self * factor`。あふれたら符号に応じて最大値か最小値に飽和し、真を返す
    /// (gnulib の `bkm_scale`)。
    fn scale(self, factor: u64) -> (Self, bool);
}

impl StrtolInt for u64 {
    const ZERO: Self = 0;
    const ONE: Self = 1;
    fn scale(self, factor: u64) -> (Self, bool) {
        match self.checked_mul(factor) {
            Some(v) => (v, false),
            None => (u64::MAX, true),
        }
    }
}

impl StrtolInt for i64 {
    const ZERO: Self = 0;
    const ONE: Self = 1;
    fn scale(self, factor: u64) -> (Self, bool) {
        // 倍率は 1024 以下なので i64 に収まる
        match self.checked_mul(factor as i64) {
            Some(v) => (v, false),
            None if self < 0 => (i64::MIN, true),
            None => (i64::MAX, true),
        }
    }
}

/// gnulib の `xstrtol` の、`strtol` の後の処理 (接尾辞の解析と倍率)。
///
/// `s` は NUL より前の部分。`digits` は `strtoumax` / `strtoimax` の結果
/// (値, 解析を終えた位置, あふれたか)。変換できなかった場合は `None`。
fn with_suffix<T: StrtolInt>(
    s: &[u8],
    digits: Option<(T, usize, bool)>,
    valid_suffixes: Option<&str>,
) -> Parsed<T> {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let invalid = Parsed {
        value: T::ZERO,
        status: Status::Invalid,
        end: 0,
        digits_overflow: false,
    };

    let mut value;
    let mut p;
    let mut overflow = false;
    let mut digits_overflow = false;
    match digits {
        None => {
            // 数字が無くても先頭文字が有効な接尾辞なら 1 とみなす
            // (gnulib では変換失敗時に *p == s となるため、空白を飛ばす前の先頭文字を見る)
            match valid_suffixes {
                Some(v) if !s.is_empty() && contains(v, s[0]) => {
                    value = T::ONE;
                    p = 0;
                }
                _ => return invalid,
            }
        }
        Some((v, end, o)) => {
            value = v;
            p = end;
            overflow = o;
            digits_overflow = o;
        }
    }

    let parsed = |value, overflow, invalid_suffix, end| Parsed {
        value,
        status: Status::from_flags(overflow, invalid_suffix),
        end,
        digits_overflow,
    };

    let Some(valid) = valid_suffixes else {
        return parsed(value, overflow, false, p);
    };
    if p >= s.len() {
        return parsed(value, overflow, false, p);
    }

    let c = s[p];
    if !contains(valid, c) {
        return parsed(value, overflow, true, p);
    }

    let mut base: u64 = 1024;
    let mut suffixes = 1;
    if matches!(
        c,
        b'E' | b'G'
            | b'g'
            | b'k'
            | b'K'
            | b'M'
            | b'm'
            | b'P'
            | b'Q'
            | b'R'
            | b'T'
            | b't'
            | b'Y'
            | b'Z'
    ) && contains(valid, b'0')
    {
        match at(p + 1) {
            b'i' => {
                if at(p + 2) == b'B' {
                    suffixes += 2;
                }
            }
            b'B' | b'D' => {
                base = 1000;
                suffixes += 1;
            }
            _ => {}
        }
    }

    let (factor, power) = match c {
        b'b' => (512, 1),
        b'B' => (1024, 1),
        b'c' => (1, 0),
        b'w' => (2, 1),
        b'k' | b'K' => (base, 1),
        b'M' | b'm' => (base, 2),
        b'G' | b'g' => (base, 3),
        b'T' | b't' => (base, 4),
        b'P' => (base, 5),
        b'E' => (base, 6),
        b'Z' => (base, 7),
        b'Y' => (base, 8),
        b'R' => (base, 9),
        b'Q' => (base, 10),
        _ => return parsed(value, overflow, true, p),
    };
    for _ in 0..power {
        let (v, o) = value.scale(factor);
        value = v;
        overflow |= o;
    }

    p += suffixes;
    let invalid_suffix = p < s.len();
    parsed(value, overflow, invalid_suffix, p)
}

/// [`xdectoumax`]・[`xdectoimax`]・[`xnumtoumax`]・[`xnumtoimax`] のエラー。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumError {
    /// 数値として不正 (不正な接尾辞を含む)。GNU は `errno` を表示しない。
    Invalid,
    /// 値が大きすぎる (`EOVERFLOW`)。
    Overflow,
    /// 値が `min..=max` の範囲外 (`ERANGE`)。
    OutOfRange,
}

impl NumError {
    /// GNU がメッセージの末尾に付ける `strerror(errno)` の文言。付けない場合は `None`。
    pub fn errno_message(self) -> Option<&'static str> {
        match self {
            NumError::Invalid => None,
            NumError::Overflow => Some(EOVERFLOW_MESSAGE),
            NumError::OutOfRange => Some(ERANGE_MESSAGE),
        }
    }
}

/// gnulib の `xdectoumax(s, min, max, suffixes, ...)` と同じ判定で `s` を解析する
/// (10 進数の [`xnumtoumax`])。
///
/// gnulib はエラー時にメッセージを出して終了するが、こちらは [`NumError`] を返す。
/// メッセージは [`error_message`] で組み立てられる。
///
/// 範囲外の値は、gnulib と同じく `int` の範囲を目安に `INT_MAX / 2` より大きければ
/// [`NumError::Overflow`]、そうでなければ [`NumError::OutOfRange`] とする。
pub fn xdectoumax(s: &[u8], min: u64, max: u64, suffixes: &str) -> Result<u64, NumError> {
    xnumtoumax(s, 10, min, max, suffixes)
}

/// gnulib の `xnumtoumax(s, base, min, max, suffixes, ...)` と同じ判定で `s` を解析する。
///
/// 数字列は [`xstrtoumax_base`] と同じ規則で読む (`base` が 0 なら C と同じく `0x`・`0` の前置で
/// 基数を決める)。範囲の判定とエラーの種類は [`xdectoumax`] と同じ。
///
/// ```
/// use fsh_common::xstrtol::{xnumtoumax, NumError};
///
/// assert_eq!(xnumtoumax(b"0x10", 0, 0, 255, ""), Ok(16));
/// assert_eq!(xnumtoumax(b"010", 0, 0, 255, ""), Ok(8));
/// assert_eq!(xnumtoumax(b"2b", 0, 0, 4096, "bB"), Ok(1024));
/// assert_eq!(xnumtoumax(b"256", 0, 0, 255, ""), Err(NumError::OutOfRange));
/// assert_eq!(xnumtoumax(b"08", 0, 0, 255, ""), Err(NumError::Invalid));
/// ```
///
/// # Panics
///
/// `base` が 0 でも 2〜36 でもない場合 ([`strtoumax`] と同じ)。
pub fn xnumtoumax(
    s: &[u8],
    base: u32,
    min: u64,
    max: u64,
    suffixes: &str,
) -> Result<u64, NumError> {
    let r = xstrtoumax_base(s, base, Some(suffixes));
    match r.status {
        Status::Ok => {
            if r.value < min || max < r.value {
                if r.value > (i32::MAX / 2) as u64 {
                    Err(NumError::Overflow)
                } else {
                    Err(NumError::OutOfRange)
                }
            } else {
                Ok(r.value)
            }
        }
        Status::Overflow => Err(NumError::Overflow),
        // 不正な接尾辞の前であふれていても errno は表示しない (gnulib は errno を 0 にする)
        Status::InvalidSuffixChar | Status::InvalidSuffixCharWithOverflow | Status::Invalid => {
            Err(NumError::Invalid)
        }
    }
}

/// gnulib の `xdectoimax(s, min, max, suffixes, ...)` と同じ判定で `s` を解析する
/// ([`xdectoumax`] の符号付き版。10 進数の [`xnumtoimax`])。
///
/// 範囲外の値は、gnulib と同じく `INT_MAX / 2` より大きいか `INT_MIN / 2` より小さければ
/// [`NumError::Overflow`]、そうでなければ [`NumError::OutOfRange`] とする (gnulib の
/// `xdectoint.c` は符号付きの版 (`__xdectoint_signed`) で `INT_MIN / 2` の判定を常に行う。
/// これと同じ)。
///
/// ```
/// use fsh_common::xstrtol::{xdectoimax, NumError};
///
/// assert_eq!(xdectoimax(b"-5", -10, 10, ""), Ok(-5));
/// assert_eq!(xdectoimax(b"-11", -10, 10, ""), Err(NumError::OutOfRange));
/// assert_eq!(xdectoimax(b"-1x", -10, 10, ""), Err(NumError::Invalid));
/// ```
pub fn xdectoimax(s: &[u8], min: i64, max: i64, suffixes: &str) -> Result<i64, NumError> {
    xnumtoimax(s, 10, min, max, suffixes)
}

/// gnulib の `xnumtoimax(s, base, min, max, suffixes, ...)` と同じ判定で `s` を解析する
/// ([`xnumtoumax`] の符号付き版。数字列は [`xstrtoimax_base`] と同じ規則で読む)。
///
/// # Panics
///
/// `base` が 0 でも 2〜36 でもない場合 ([`strtoumax`] と同じ)。
pub fn xnumtoimax(
    s: &[u8],
    base: u32,
    min: i64,
    max: i64,
    suffixes: &str,
) -> Result<i64, NumError> {
    let r = xstrtoimax_base(s, base, Some(suffixes));
    match r.status {
        Status::Ok => {
            if r.value < min || max < r.value {
                if r.value > i64::from(i32::MAX / 2) || r.value < i64::from(i32::MIN / 2) {
                    Err(NumError::Overflow)
                } else {
                    Err(NumError::OutOfRange)
                }
            } else {
                Ok(r.value)
            }
        }
        Status::Overflow => Err(NumError::Overflow),
        Status::InvalidSuffixChar | Status::InvalidSuffixCharWithOverflow | Status::Invalid => {
            Err(NumError::Invalid)
        }
    }
}

/// GNU の `error (..., "%s: %s", desc, quote (arg))` と同じメッセージを組み立てる
/// (プログラム名は含まない)。
///
/// `desc` は `"invalid number of lines"` 等。`arg` は gnulib の `quote` と同じく
/// ロケールに応じた引用符で囲む (`utf8` が真なら ‘…’、偽なら '…')。
/// `err` に `errno` の文言があれば `: <文言>` を付ける。
pub fn error_message(desc: &str, arg: &[u8], err: NumError, utf8: bool) -> String {
    error_message_with_errno(desc, arg, err.errno_message(), utf8)
}

/// [`error_message`] の `errno` の文言を直接指定する版。
///
/// `errno` が `Some` なら末尾に `: <文言>` を付ける。
pub fn error_message_with_errno(desc: &str, arg: &[u8], errno: Option<&str>, utf8: bool) -> String {
    let mut msg = format!("{desc}: {}", quote::locale_quote_bytes(arg, utf8));
    if let Some(e) = errno {
        msg.push_str(": ");
        msg.push_str(e);
    }
    msg
}

/// tail の旧形式 (`tail -5`、`tail +5c` 等) の数値が不正なときのメッセージを組み立てる
/// (プログラム名は含まない)。
///
/// GNU 9.4 の tail.c `parse_obsolete_option` は
/// `xstrtoumax (n_string, nullptr, 10, n_units, "b") & ~LONGINT_INVALID_SUFFIX_CHAR` が
/// `LONGINT_OK` でなければ `error (EXIT_FAILURE, errno, "%s: %s", _("invalid number"),
/// quote (argv[1]))` を出す。`arg` には数字列ではなく**引数全体** (`argv[1]`、
/// 例 `-99999999999999999999999c`) を、`parsed` にはその数字列以降を
/// `xstrtoumax(.., Some("b"))` で解析した結果を渡す。
///
/// 例: `invalid number: '-99999999999999999999999': Numerical result out of range`、
/// `invalid number: '-36028797018963968b'` (倍率であふれた場合は `errno` が付かない)。
pub fn obsolete_error_message(arg: &[u8], parsed: &Parsed, utf8: bool) -> String {
    error_message_with_errno("invalid number", arg, parsed.errno_message(), utf8)
}

/// gnulib の `xstrtol_fatal` (`xstrtol_error`) と同じメッセージを組み立てる
/// (プログラム名は含まない)。
///
/// オプション名 `option` は、getopt で指定された形 ([`Parser::last_option`](crate::getopt::Parser::last_option)) を渡す。
/// `invalid -j argument 'x'`、`invalid suffix in -j argument '1x'`、
/// `--skip-bytes argument '1Q' too large` のように、オプション名と値 `arg` を
/// (引用符の中で、エスケープせずに) 含める。GNU はこの後 `EXIT_FAILURE` で終了する。
///
/// ```
/// use fsh_common::getopt::OptionName;
/// use fsh_common::xstrtol::{fatal_message, Status};
///
/// let msg = fatal_message(Status::Overflow, OptionName::Long("skip-bytes"), b"1Q");
/// assert_eq!(msg, b"--skip-bytes argument '1Q' too large");
/// ```
///
/// # Panics
///
/// `status` が [`Status::Ok`] の場合 (gnulib は `abort` する)。
pub fn fatal_message(status: Status, option: OptionName<'_>, arg: &[u8]) -> Vec<u8> {
    let option = match option {
        OptionName::Short(c) => format!("-{}", char::from(c)),
        OptionName::Long(name) => format!("--{name}"),
    };
    let (head, tail) = match status {
        Status::Invalid => (format!("invalid {option} argument '"), "'"),
        Status::InvalidSuffixChar | Status::InvalidSuffixCharWithOverflow => {
            (format!("invalid suffix in {option} argument '"), "'")
        }
        Status::Overflow => (format!("{option} argument '"), "' too large"),
        Status::Ok => panic!("fatal_message: Status::Ok"),
    };
    let mut msg = head.into_bytes();
    msg.extend_from_slice(arg);
    msg.extend_from_slice(tail.as_bytes());
    msg
}

/// `strchr(valid, c)` 相当 (`c` は NUL 以外)。
fn contains(valid: &str, c: u8) -> bool {
    valid.as_bytes().contains(&c)
}

/// gnulib の `xstrtoul`・`xstrtoumax` (10 進、接尾辞なし) を `errno` の変化ごと再現する。
///
/// 先頭の空白の後が `-` なら `errno` に触れずに無効、それ以外は `errno` を 0 にしてから解析し、
/// あふれたら `ERANGE` にする (chroot の `invalid group 'X': <理由>` の理由の有無が、この `errno`
/// で決まる)。解析できれば値を返す。Unix 以外では `errno` に触れない。
pub fn xstrtou_errno(s: &[u8]) -> Option<u64> {
    let r = xstrtoumax(s, Some(""));
    #[cfg(unix)]
    {
        let negative = s.iter().copied().find(|c| !is_space(*c)) == Some(b'-');
        if !negative {
            let overflow = r.status == Status::Overflow || r.digits_overflow;
            crate::errno::set_errno(if overflow { libc::ERANGE } else { 0 });
        }
    }
    (r.status == Status::Ok).then_some(r.value)
}

/// 先頭の空白を除いた `tok` (C ロケールの `isspace` で飛ばす。chroot の `parse_additional_groups` が
/// 名前を引き直す形)。
pub fn trim_leading_space(tok: &[u8]) -> &[u8] {
    &tok[tok.iter().take_while(|c| is_space(**c)).count()..]
}

#[cfg(test)]
mod tests {
    use super::*;

    const KI: u64 = 1024;

    fn dec(s: &str) -> Result<u64, NumError> {
        xdectoumax(s.as_bytes(), 0, u64::MAX, SIZE_SUFFIXES)
    }

    fn strto(s: &str, v: Option<&str>) -> Parsed {
        xstrtoumax(s.as_bytes(), v)
    }

    #[test]
    fn plain_numbers() {
        assert_eq!(dec("0"), Ok(0));
        assert_eq!(dec("5"), Ok(5));
        assert_eq!(dec("010"), Ok(10), "8 進数として扱わない");
        assert_eq!(dec("18446744073709551615"), Ok(u64::MAX));
        assert_eq!(dec("000000000000000000000000000001"), Ok(1));
    }

    #[test]
    fn binary_suffixes() {
        assert_eq!(dec("5b"), Ok(5 * 512));
        assert_eq!(dec("5k"), Ok(5 * KI));
        assert_eq!(dec("5K"), Ok(5 * KI));
        assert_eq!(dec("5m"), Ok(5 * KI.pow(2)));
        assert_eq!(dec("5M"), Ok(5 * KI.pow(2)));
        assert_eq!(dec("5G"), Ok(5 * KI.pow(3)));
        assert_eq!(dec("5T"), Ok(5 * KI.pow(4)));
        assert_eq!(dec("5P"), Ok(5 * KI.pow(5)));
        assert_eq!(dec("5E"), Ok(5 * KI.pow(6)));
        assert_eq!(dec("15E"), Ok(15 * KI.pow(6)));
        assert_eq!(dec("0Z"), Ok(0));
        assert_eq!(dec("0Y"), Ok(0));
        assert_eq!(dec("0R"), Ok(0));
        assert_eq!(dec("0Q"), Ok(0));
    }

    #[test]
    fn second_suffixes() {
        assert_eq!(dec("5kB"), Ok(5000));
        assert_eq!(dec("5KB"), Ok(5000));
        assert_eq!(dec("5kD"), Ok(5000));
        assert_eq!(dec("5KiB"), Ok(5 * KI));
        assert_eq!(dec("5kiB"), Ok(5 * KI));
        assert_eq!(dec("5MB"), Ok(5_000_000));
        assert_eq!(dec("5MiB"), Ok(5 * KI.pow(2)));
        assert_eq!(dec("5GB"), Ok(5_000_000_000));
        assert_eq!(dec("5TB"), Ok(5 * 10u64.pow(12)));
        assert_eq!(dec("5PB"), Ok(5 * 10u64.pow(15)));
        assert_eq!(dec("16EB"), Ok(16 * 10u64.pow(18)));
        assert_eq!(dec("17EB"), Ok(17 * 10u64.pow(18)));
        // 'b' の後ろには第 2 接尾辞を付けられない
        assert_eq!(dec("5bB"), Err(NumError::Invalid));
        // 'i' だけ・'iB' の途中・先頭の 'i' は不正
        assert_eq!(dec("5Ki"), Err(NumError::Invalid));
        assert_eq!(dec("5ki"), Err(NumError::Invalid));
        assert_eq!(dec("5iB"), Err(NumError::Invalid));
        assert_eq!(dec("5kBx"), Err(NumError::Invalid));
        assert_eq!(dec("5MiBx"), Err(NumError::Invalid));
        assert_eq!(dec("1QQ"), Err(NumError::Invalid));
        assert_eq!(dec("1kQ"), Err(NumError::Invalid));
    }

    #[test]
    fn second_suffix_requires_zero_flag() {
        // '0' を含まない集合では kB は 'k' の後ろに不正な 'B'
        let r = strto("5kB", Some("kK"));
        assert_eq!(r.status, Status::InvalidSuffixChar);
        assert_eq!(r.value, 5 * KI);
        assert_eq!(r.end, 2);
        assert_eq!(strto("5k", Some("kK")).value, 5 * KI);
    }

    #[test]
    fn suffix_must_be_listed() {
        // SIZE_SUFFIXES に無い g / t / B / c / w は不正 (GNU head と同じ)
        for s in ["5g", "5t", "5B", "5c", "5w", "5Bk", "5x"] {
            assert_eq!(dec(s), Err(NumError::Invalid), "{s}");
        }
        assert_eq!(strto("5g", Some("g")).value, 5 * KI.pow(3));
        assert_eq!(strto("5t", Some("t")).value, 5 * KI.pow(4));
        assert_eq!(strto("5B", Some("B")).value, 5 * KI);
        assert_eq!(strto("5c", Some("c")).value, 5);
        assert_eq!(strto("5w", Some("w")).value, 10);
        // 'B' (1024) は第 2 接尾辞の対象外
        assert_eq!(strto("5BB", Some("B0")).status, Status::InvalidSuffixChar);
    }

    #[test]
    fn suffix_without_number_means_one() {
        assert_eq!(dec("k"), Ok(KI));
        assert_eq!(dec("kB"), Ok(1000));
        assert_eq!(dec("KiB"), Ok(KI));
        assert_eq!(dec("kD"), Ok(1000));
        assert_eq!(dec("b"), Ok(512));
        assert_eq!(dec("Q"), Err(NumError::Overflow));
        assert_eq!(dec("ki"), Err(NumError::Invalid));
        assert_eq!(dec("Ki"), Err(NumError::Invalid));
        // 先頭文字で判定するため、空白・'+' の後の接尾辞は数値にならない
        assert_eq!(dec(" k"), Err(NumError::Invalid));
        assert_eq!(dec("+k"), Err(NumError::Invalid));
        // 接尾辞を許さない場合は無効
        assert_eq!(strto("k", Some("")).status, Status::Invalid);
        assert_eq!(strto("k", None).status, Status::Invalid);
    }

    #[test]
    fn whitespace_and_signs() {
        assert_eq!(dec(" 5"), Ok(5));
        assert_eq!(dec("\t5"), Ok(5));
        assert_eq!(dec("\x0b\x0c\r\n 5"), Ok(5));
        assert_eq!(dec("+5"), Ok(5));
        assert_eq!(dec(" +5"), Ok(5));
        assert_eq!(dec("-5"), Err(NumError::Invalid));
        assert_eq!(dec(" -5"), Err(NumError::Invalid));
        assert_eq!(dec("-0"), Err(NumError::Invalid));
        assert_eq!(dec("++5"), Err(NumError::Invalid));
        assert_eq!(dec("+ 5"), Err(NumError::Invalid));
        // 後ろの空白は不正な接尾辞
        assert_eq!(dec("5 "), Err(NumError::Invalid));
        assert_eq!(dec("1\n"), Err(NumError::Invalid));
        let r = strto("-5", Some(SIZE_SUFFIXES));
        assert_eq!((r.status, r.value, r.end), (Status::Invalid, 0, 0));
    }

    #[test]
    fn empty_and_garbage() {
        assert_eq!(dec(""), Err(NumError::Invalid));
        assert_eq!(dec(" "), Err(NumError::Invalid));
        assert_eq!(dec("+"), Err(NumError::Invalid));
        assert_eq!(dec("x"), Err(NumError::Invalid));
        assert_eq!(dec("0x10"), Err(NumError::Invalid));
        assert_eq!(dec("\"x"), Err(NumError::Invalid));
        assert_eq!(dec("5\""), Err(NumError::Invalid));
        assert_eq!(dec("\u{e9}"), Err(NumError::Invalid));
        assert_eq!(strto("", None).status, Status::Invalid);
    }

    #[test]
    fn overflow() {
        assert_eq!(dec("18446744073709551616"), Err(NumError::Overflow));
        assert_eq!(dec("99999999999999999999999"), Err(NumError::Overflow));
        assert_eq!(dec("18446744073709551615b"), Err(NumError::Overflow));
        assert_eq!(dec("16E"), Err(NumError::Overflow));
        assert_eq!(dec("1Z"), Err(NumError::Overflow));
        assert_eq!(dec("1Y"), Err(NumError::Overflow));
        assert_eq!(dec("1R"), Err(NumError::Overflow));
        assert_eq!(dec("1Q"), Err(NumError::Overflow));
        assert_eq!(dec("19EB"), Err(NumError::Overflow));
        assert_eq!(dec("36028797018963967b"), Ok(36028797018963967 * 512));
        assert_eq!(dec("36028797018963968b"), Err(NumError::Overflow));

        let r = strto("99999999999999999999999", Some(SIZE_SUFFIXES));
        assert_eq!(r.status, Status::Overflow);
        assert_eq!(r.value, u64::MAX);
        assert!(r.digits_overflow);

        let r = strto("1Q", Some(SIZE_SUFFIXES));
        assert_eq!(r.status, Status::Overflow);
        assert_eq!(r.value, u64::MAX);
        assert!(!r.digits_overflow, "倍率であふれた場合は ERANGE にならない");
    }

    #[test]
    fn overflow_with_invalid_suffix() {
        // GNU はこの場合 errno を表示しない
        for s in ["99999999999999999999999x", "1Qx", "1QQ"] {
            let r = strto(s, Some(SIZE_SUFFIXES));
            assert_eq!(r.status, Status::InvalidSuffixCharWithOverflow, "{s}");
            assert_eq!(dec(s), Err(NumError::Invalid), "{s}");
        }
    }

    #[test]
    fn end_position() {
        let r = strto("12kx", Some(SIZE_SUFFIXES));
        assert_eq!(
            (r.value, r.status, r.end),
            (12 * KI, Status::InvalidSuffixChar, 3)
        );
        let r = strto("12x", Some(SIZE_SUFFIXES));
        assert_eq!(
            (r.value, r.status, r.end),
            (12, Status::InvalidSuffixChar, 2)
        );
        let r = strto("12KiB", Some(SIZE_SUFFIXES));
        assert_eq!((r.value, r.status, r.end), (12 * KI, Status::Ok, 5));
        // NULL (None) は任意の後続を許して数字の直後で止まる
        let r = strto(" 12abc", None);
        assert_eq!((r.value, r.status, r.end), (12, Status::Ok, 3));
    }

    #[test]
    fn tail_obsolete_style() {
        // tail -5b のように "b" だけを許し、不正な接尾辞は無視する
        let r = strto("5l", Some("b"));
        assert_eq!(r.status.without_invalid_suffix(), Status::Ok);
        assert_eq!(r.value, 5);
        let r = strto("36028797018963968b", Some("b"));
        assert_eq!(r.status.without_invalid_suffix(), Status::Overflow);
        assert!(!r.digits_overflow);
        let r = strto("99999999999999999999999", Some("b"));
        assert_eq!(r.status.without_invalid_suffix(), Status::Overflow);
        assert!(r.digits_overflow);
    }

    #[test]
    fn tail_obsolete_messages_match_gnu() {
        // (引数全体, tail が xstrtoumax に渡す数字列以降, GNU 9.4 の出力)
        let cases: [(&str, &str, Option<&str>); 6] = [
            (
                "-99999999999999999999999",
                "99999999999999999999999",
                Some("invalid number: '-99999999999999999999999': Numerical result out of range"),
            ),
            (
                "-99999999999999999999999c",
                "99999999999999999999999c",
                Some("invalid number: '-99999999999999999999999c': Numerical result out of range"),
            ),
            (
                "-99999999999999999999999b",
                "99999999999999999999999b",
                Some("invalid number: '-99999999999999999999999b': Numerical result out of range"),
            ),
            (
                "+99999999999999999999999",
                "99999999999999999999999",
                Some("invalid number: '+99999999999999999999999': Numerical result out of range"),
            ),
            (
                "-36028797018963968b",
                "36028797018963968b",
                Some("invalid number: '-36028797018963968b'"),
            ),
            ("-36028797018963967b", "36028797018963967b", None),
        ];
        for (arg, n, expected) in cases {
            let r = strto(n, Some("b"));
            let failed = r.status.without_invalid_suffix() != Status::Ok;
            assert_eq!(failed, expected.is_some(), "{arg}");
            if let Some(expected) = expected {
                assert_eq!(obsolete_error_message(arg.as_bytes(), &r, false), expected);
            }
        }
        let r = strto("99999999999999999999999", Some("b"));
        assert_eq!(
            obsolete_error_message(b"-99999999999999999999999", &r, true),
            "invalid number: \u{2018}-99999999999999999999999\u{2019}: \
             Numerical result out of range"
        );
        assert_eq!(r.errno_message(), Some(ERANGE_MESSAGE));
        assert_eq!(strto("1Q", Some(SIZE_SUFFIXES)).errno_message(), None);
        assert_eq!(strto("5", Some("b")).errno_message(), None);
    }

    #[test]
    fn status_helpers() {
        assert!(Status::Overflow.has_overflow());
        assert!(Status::InvalidSuffixCharWithOverflow.has_overflow());
        assert!(!Status::InvalidSuffixChar.has_overflow());
        assert!(Status::InvalidSuffixChar.has_invalid_suffix());
        assert!(!Status::Invalid.has_invalid_suffix());
        assert_eq!(
            Status::InvalidSuffixCharWithOverflow.without_invalid_suffix(),
            Status::Overflow
        );
        assert_eq!(Status::Invalid.without_invalid_suffix(), Status::Invalid);
    }

    #[test]
    fn nul_terminates() {
        assert_eq!(xdectoumax(b"5\0x", 0, u64::MAX, SIZE_SUFFIXES), Ok(5));
        assert_eq!(
            xdectoumax(b"\0", 0, u64::MAX, SIZE_SUFFIXES),
            Err(NumError::Invalid)
        );
    }

    /// glibc 2.39 (`_GNU_SOURCE` 付きでビルド) の `strtoumax` の実測値。
    #[test]
    fn strtoumax_matches_glibc() {
        const MAX: u64 = u64::MAX;
        // (文字列, 基数, 値, 終了位置, ERANGE)
        let cases: &[(&str, u32, u64, usize, bool)] = &[
            ("0x1f", 0, 31, 4, false),
            ("0X1F", 0, 31, 4, false),
            ("0x", 0, 0, 1, false),
            ("0xg", 0, 0, 1, false),
            ("  0x10", 0, 16, 6, false),
            ("0b101", 0, 5, 5, false),
            ("0B2", 0, 0, 1, false),
            ("0b", 0, 0, 1, false),
            ("010", 0, 8, 3, false),
            ("08", 0, 0, 1, false),
            ("0", 0, 0, 1, false),
            ("  -1", 0, MAX, 4, false),
            ("-0x10", 0, MAX - 15, 5, false),
            ("+0x10", 0, 16, 5, false),
            ("-18446744073709551616", 0, MAX, 21, true),
            ("18446744073709551616", 0, MAX, 20, true),
            ("0xffffffffffffffff", 0, MAX, 18, false),
            ("0x10000000000000000", 0, MAX, 19, true),
            ("777777777777777777777", 0, MAX, 21, true),
            ("z", 0, 0, 0, false),
            ("-", 0, 0, 0, false),
            ("+-1", 0, 0, 0, false),
            ("0x-1", 0, 0, 1, false),
            ("0x1f", 2, 0, 1, false),
            ("  0x10", 2, 0, 3, false),
            ("0b101", 2, 5, 5, false),
            ("010", 2, 2, 3, false),
            ("-0x10", 2, 0, 2, false),
            ("-18446744073709551616", 2, MAX, 2, false),
            ("0x1f", 8, 0, 1, false),
            ("0b101", 8, 0, 1, false),
            ("010", 8, 8, 3, false),
            ("08", 8, 0, 1, false),
            ("  -1", 8, MAX, 4, false),
            ("777777777777777777777", 8, 9223372036854775807, 21, false),
            ("1777777777777777777777", 8, MAX, 22, false),
            ("2000000000000000000000", 8, MAX, 22, true),
            ("0x1f", 10, 0, 1, false),
            ("010", 10, 10, 3, false),
            ("ff", 10, 0, 0, false),
            ("0x1f", 16, 31, 4, false),
            ("0x", 16, 0, 1, false),
            ("0xg", 16, 0, 1, false),
            ("0b101", 16, 45313, 5, false),
            ("0B2", 16, 178, 3, false),
            ("0b", 16, 11, 2, false),
            ("08", 16, 8, 2, false),
            ("fF", 16, 255, 2, false),
            ("-0x10", 16, MAX - 15, 5, false),
            ("0x10000000000000000", 16, MAX, 19, true),
            ("zZ", 36, 35 * 36 + 35, 2, false),
            ("0x", 36, 33, 2, false),
        ];
        for &(s, base, value, end, overflow) in cases {
            assert_eq!(
                strtoumax(s.as_bytes(), base),
                Strtoumax {
                    value,
                    end,
                    overflow
                },
                "{s:?} base {base}"
            );
        }
    }

    #[test]
    fn strtoumax_stops_at_nul() {
        assert_eq!(strtoumax(b"12\x003", 10).value, 12);
        assert_eq!(strtoumax(b"0x\x001", 16).end, 1);
        assert_eq!(strtoumax(b"", 0).end, 0);
    }

    #[test]
    #[should_panic(expected = "invalid base")]
    fn strtoumax_rejects_invalid_base() {
        let _ = strtoumax(b"1", 1);
    }

    /// gnulib の `xstrtoumax` (coreutils 9.4 の lib/xstrtol.c を glibc 2.39 でビルド) の実測値。
    #[test]
    fn xstrtoumax_base_matches_gnulib() {
        use Status::{Invalid, InvalidSuffixChar as Suffix, Ok as Good, Overflow};
        const MAX: u64 = u64::MAX;
        // (文字列, 基数, 接尾辞, 値, 状態, 終了位置)
        type Case = (&'static str, u32, Option<&'static str>, u64, Status, usize);
        let cases: &[Case] = &[
            ("017", 8, None, 15, Good, 3),
            ("017]", 8, None, 15, Good, 3),
            ("019", 8, None, 1, Good, 2),
            ("18", 8, None, 1, Good, 1),
            ("0x1f", 16, Some(""), 31, Good, 4),
            ("0x1fk", 16, Some("k"), 31 * 1024, Good, 5),
            ("1fk", 16, Some("k"), 31 * 1024, Good, 3),
            ("0x", 16, Some(""), 0, Suffix, 1),
            ("0xk", 16, Some("k"), 0, Suffix, 1),
            ("0x", 0, Some("x"), 0, Suffix, 1),
            ("k", 16, Some("k"), 1024, Good, 1),
            ("0b11", 0, Some(""), 3, Good, 4),
            ("010", 0, Some(""), 8, Good, 3),
            ("0x10", 0, Some(""), 16, Good, 4),
            ("10", 0, Some(""), 10, Good, 2),
            (" -0x1", 16, Some(""), 0, Invalid, 0),
            ("+0x1", 16, Some(""), 1, Good, 4),
            ("ffffffffffffffffff", 16, Some(""), MAX, Overflow, 18),
            ("ffffffffffffffffffk", 16, Some("k"), MAX, Overflow, 19),
            ("1777777777777777777777", 8, Some(""), MAX, Good, 22),
            ("2000000000000000000000", 8, Some(""), MAX, Overflow, 22),
            ("7k", 8, Some("k0"), 7 * 1024, Good, 2),
            ("7kB", 8, Some("k0"), 7000, Good, 3),
            ("zz", 36, Some(""), 1295, Good, 2),
            // 数字として読める文字は接尾辞より優先する
            ("b", 16, Some("b"), 11, Good, 1),
            ("b", 10, Some("b"), 512, Good, 1),
            ("Z", 36, Some("Z"), 35, Good, 1),
            ("", 8, None, 0, Invalid, 0),
            ("08", 0, None, 0, Good, 1),
            ("08", 0, Some(""), 0, Suffix, 1),
        ];
        for &(s, base, valid, value, status, end) in cases {
            let r = xstrtoumax_base(s.as_bytes(), base, valid);
            assert_eq!(
                (r.value, r.status, r.end),
                (value, status, end),
                "{s:?} base {base} suffixes {valid:?}"
            );
        }
        let r = xstrtoumax_base(b"2000000000000000000000", 8, Some(""));
        assert!(r.digits_overflow);
    }

    #[test]
    fn xstrtoumax_is_base_10() {
        for s in [
            "0x10",
            "010",
            "12kB",
            " +7",
            "-1",
            "99999999999999999999999x",
            "k",
        ] {
            assert_eq!(
                xstrtoumax(s.as_bytes(), Some(SIZE_SUFFIXES)),
                xstrtoumax_base(s.as_bytes(), 10, Some(SIZE_SUFFIXES)),
                "{s}"
            );
        }
    }

    #[test]
    fn range_check() {
        // gnulib: INT_MAX / 2 より大きければ EOVERFLOW、そうでなければ ERANGE
        assert_eq!(xdectoumax(b"5", 1, 10, ""), Ok(5));
        assert_eq!(xdectoumax(b"0", 1, 10, ""), Err(NumError::OutOfRange));
        assert_eq!(xdectoumax(b"11", 1, 10, ""), Err(NumError::OutOfRange));
        assert_eq!(
            xdectoumax(b"1073741823", 0, 10, ""),
            Err(NumError::OutOfRange)
        );
        assert_eq!(
            xdectoumax(b"1073741824", 0, 10, ""),
            Err(NumError::Overflow)
        );
        assert_eq!(xdectoumax(b"1k", 0, 10, ""), Err(NumError::Invalid));
    }

    #[test]
    fn messages_match_gnu() {
        let lines = "invalid number of lines";
        let m = |s: &str, utf8| {
            let e = dec(s).unwrap_err();
            error_message(lines, s.as_bytes(), e, utf8)
        };
        assert_eq!(m("1x", false), "invalid number of lines: '1x'");
        assert_eq!(m("", false), "invalid number of lines: ''");
        assert_eq!(
            m("99999999999999999999999", false),
            "invalid number of lines: '99999999999999999999999': \
             Value too large for defined data type"
        );
        assert_eq!(
            m("1Q", false),
            "invalid number of lines: '1Q': Value too large for defined data type"
        );
        assert_eq!(
            m("99999999999999999999999x", false),
            "invalid number of lines: '99999999999999999999999x'"
        );
        assert_eq!(m("1'", false), "invalid number of lines: '1\\''");
        assert_eq!(m("1\n", false), "invalid number of lines: '1\\n'");
        assert_eq!(
            m("1'\u{e9}", false),
            "invalid number of lines: '1\\'\\303\\251'"
        );
        assert_eq!(
            m("1'\u{e9}", true),
            "invalid number of lines: \u{2018}1'\u{e9}\u{2019}"
        );
        assert_eq!(
            error_message("x", b"0", NumError::OutOfRange, false),
            "x: '0': Numerical result out of range"
        );
    }

    /// od の旧実装 (接尾辞を許さない `xstrtoimax`) と同じ結果になるか。
    fn reference_imax(arg: &[u8]) -> (i64, Status) {
        let s = until_nul(arg);
        let r = strtoumax(s, 10);
        if r.end == 0 {
            return (0, Status::Invalid);
        }
        let negative = s.iter().find(|&&c| !is_space(c)) == Some(&b'-');
        let (value, overflow) = if negative {
            let magnitude = r.value.wrapping_neg();
            if r.overflow || magnitude > 1 << 63 {
                (i64::MIN, true)
            } else {
                ((magnitude as i64).wrapping_neg(), false)
            }
        } else if r.overflow || r.value > i64::MAX as u64 {
            (i64::MAX, true)
        } else {
            (r.value as i64, false)
        };
        (value, Status::from_flags(overflow, r.end < s.len()))
    }

    #[test]
    fn signed_matches_reference() {
        for s in [
            "0",
            "-0",
            "+5",
            " \t-17",
            "9223372036854775807",
            "9223372036854775808",
            "-9223372036854775808",
            "-9223372036854775809",
            "99999999999999999999999",
            "-99999999999999999999999",
            "-99999999999999999999999x",
            "12x",
            "-12 ",
            "",
            "-",
            "x",
            " ",
            "1\x002",
            "0x10",
        ] {
            let r = xstrtoimax(s.as_bytes(), Some(""));
            assert_eq!((r.value, r.status), reference_imax(s.as_bytes()), "{s:?}");
            let r = strtoimax(s.as_bytes(), 10);
            let (v, st) = reference_imax(s.as_bytes());
            if st != Status::Invalid {
                assert_eq!((r.value, r.overflow), (v, st.has_overflow()), "{s:?}");
            }
        }
    }

    /// 境界値の期待値を直接書く (glibc の `strtoimax` と gnulib の `xstrtoimax` で確認済み)。
    #[test]
    fn signed_boundaries() {
        let r = strtoimax(b"-18446744073709551615", 10);
        assert_eq!((r.value, r.overflow), (i64::MIN, true));
        let r = strtoimax(b"-0x8000000000000000", 0);
        assert_eq!((r.value, r.overflow), (i64::MIN, false));
        let r = xstrtoimax(b"-9007199254740992k", Some("k"));
        assert_eq!((r.value, r.status), (i64::MIN, Status::Ok));
    }

    #[test]
    fn signed_suffixes() {
        let r = |s: &str| {
            let p = xstrtoimax(s.as_bytes(), Some("bkKMG0"));
            (p.value, p.status, p.end)
        };
        assert_eq!(r("-2k"), (-2048, Status::Ok, 3));
        assert_eq!(r("3b"), (1536, Status::Ok, 2));
        assert_eq!(r("-1kB"), (-1000, Status::Ok, 4));
        assert_eq!(r("-1KiB"), (-1024, Status::Ok, 5));
        assert_eq!(r("k"), (1024, Status::Ok, 1));
        assert_eq!(r("-k"), (0, Status::Invalid, 0));
        assert_eq!(r("8G"), (8 << 30, Status::Ok, 2));
        assert_eq!(r("-9007199254740993G").0, i64::MIN);
        assert_eq!(r("-9007199254740993G").1, Status::Overflow);
        assert_eq!(r("9007199254740993G"), (i64::MAX, Status::Overflow, 17));
        assert_eq!(r("-99999999999999999999k").1, Status::Overflow);
        assert_eq!(r("-99999999999999999999k").0, i64::MIN);
        assert_eq!(r("5kx"), (5120, Status::InvalidSuffixChar, 2));
        assert_eq!(r("5x"), (5, Status::InvalidSuffixChar, 1));
        assert!(xstrtoimax(b"-99999999999999999999", None).digits_overflow);
        // 基数の指定
        let p = xstrtoimax_base(b"-0x10", 0, Some(""));
        assert_eq!((p.value, p.status), (-16, Status::Ok));
    }

    #[test]
    fn signed_dec() {
        assert_eq!(xdectoimax(b"-5", -10, 10, ""), Ok(-5));
        assert_eq!(xdectoimax(b"10", -10, 10, ""), Ok(10));
        assert_eq!(xdectoimax(b"11", -10, 10, ""), Err(NumError::OutOfRange));
        assert_eq!(xdectoimax(b"-11", -10, 10, ""), Err(NumError::OutOfRange));
        assert_eq!(
            xdectoimax(b"-1073741825", -10, 10, ""),
            Err(NumError::Overflow)
        );
        assert_eq!(
            xdectoimax(b"-1073741824", -10, 10, ""),
            Err(NumError::OutOfRange)
        );
        assert_eq!(
            xdectoimax(b"1073741824", -10, 10, ""),
            Err(NumError::Overflow)
        );
        assert_eq!(
            xdectoimax(b"-99999999999999999999", i64::MIN, 0, ""),
            Err(NumError::Overflow)
        );
        assert_eq!(xdectoimax(b"1x", -10, 10, ""), Err(NumError::Invalid));
        assert_eq!(
            xdectoimax(b"-99999999999999999999x", i64::MIN, 0, ""),
            Err(NumError::Invalid)
        );
    }

    #[test]
    fn fatal_messages() {
        let m = |st, o, a: &str| String::from_utf8(fatal_message(st, o, a.as_bytes())).unwrap();
        assert_eq!(
            m(Status::Invalid, OptionName::Short(b'j'), "x"),
            "invalid -j argument 'x'"
        );
        assert_eq!(
            m(Status::InvalidSuffixChar, OptionName::Short(b'j'), "1x"),
            "invalid suffix in -j argument '1x'"
        );
        assert_eq!(
            m(
                Status::InvalidSuffixCharWithOverflow,
                OptionName::Long("width"),
                "99999999999999999999x"
            ),
            "invalid suffix in --width argument '99999999999999999999x'"
        );
        assert_eq!(
            m(Status::Overflow, OptionName::Long("skip-bytes"), "1Q"),
            "--skip-bytes argument '1Q' too large"
        );
    }

    #[test]
    #[should_panic(expected = "Status::Ok")]
    fn fatal_message_ok_panics() {
        fatal_message(Status::Ok, OptionName::Short(b'w'), b"1");
    }

    /// `xnumtoumax`・`xnumtoimax` (基数の指定)。期待値は GNU 9.4 の stty・shred・ls で確認した。
    #[test]
    fn num_with_base() {
        let u = |s: &str, max| xnumtoumax(s.as_bytes(), 0, 0, max, "bB");
        assert_eq!(u("0x7f", 255), Ok(127));
        assert_eq!(u("0177", 255), Ok(127));
        assert_eq!(u("1b", 512), Ok(512));
        assert_eq!(u("1B", 1023), Err(NumError::OutOfRange));
        // INT_MAX / 2 より大きい範囲外は EOVERFLOW
        assert_eq!(u("0x40000000", 255), Err(NumError::Overflow));
        assert_eq!(u("0x3fffffff", 255), Err(NumError::OutOfRange));
        assert_eq!(u("0xffffffffffffffffff", 255), Err(NumError::Overflow));
        assert_eq!(u("0xffffffffffffffffffx", 255), Err(NumError::Invalid));
        assert_eq!(u("-1", 255), Err(NumError::Invalid));
        assert_eq!(u("09", 255), Err(NumError::Invalid));
        assert_eq!(u("", 255), Err(NumError::Invalid));
        // 最小値
        assert_eq!(xnumtoumax(b"0", 0, 1, 9, ""), Err(NumError::OutOfRange));
        // 10 進数の版と同じ結果
        for s in ["12", "-3", "99999999999999999999", "7k", " 8", "0x10"] {
            let s = s.as_bytes();
            assert_eq!(xnumtoumax(s, 10, 1, 100, "k"), xdectoumax(s, 1, 100, "k"));
            assert_eq!(
                xnumtoimax(s, 10, -100, 100, "k"),
                xdectoimax(s, -100, 100, "k")
            );
        }
        let i = |s: &str| xnumtoimax(s.as_bytes(), 0, -16, 16, "");
        assert_eq!(i("-0x10"), Ok(-16));
        assert_eq!(i("-0x11"), Err(NumError::OutOfRange));
        // INT_MIN / 2 ちょうどは ERANGE、それより小さければ EOVERFLOW
        assert_eq!(i("-0x40000000"), Err(NumError::OutOfRange));
        assert_eq!(i("-0x40000001"), Err(NumError::Overflow));
    }

    /// split・csplit・pr・nl が使う形 (接尾辞なし・倍率付き) の境界値。
    #[test]
    fn signed_like_split() {
        let r = xstrtoimax(b"-8E", Some("bEGKkMmPQRTYZ0"));
        assert_eq!((r.value, r.status), (i64::MIN, Status::Ok));
        let r = xstrtoimax(b"9223372036854775808", Some(""));
        assert_eq!(
            (r.value, r.status, r.digits_overflow),
            (i64::MAX, Status::Overflow, true)
        );
        let r = xstrtoimax(b"12/3", Some(""));
        assert_eq!(
            (r.value, r.status, r.end),
            (12, Status::InvalidSuffixChar, 2)
        );
        let r = xstrtoimax(b"-99999999999999999999x", Some(""));
        assert_eq!(
            (r.value, r.status),
            (i64::MIN, Status::InvalidSuffixCharWithOverflow)
        );
        // 数字の無い接尾辞は 1 に掛ける
        let r = xstrtoimax(b"K", Some("bEGKkMmPQRTYZ0"));
        assert_eq!((r.value, r.status), (1024, Status::Ok));
        let r = xstrtoimax(b"Q", Some("bEGKkMmPQRTYZ0"));
        assert_eq!(
            (r.value, r.status, r.digits_overflow),
            (i64::MAX, Status::Overflow, false)
        );
        assert_eq!(xstrtoimax(b"-+5", Some("")).status, Status::Invalid);
        assert_eq!(xstrtoimax(b"", Some("")).status, Status::Invalid);
        assert_eq!(xstrtoimax(b" +3", Some("")).value, 3);
        assert_eq!(
            xstrtoimax(b"-9223372036854775808", Some("")).status,
            Status::Ok
        );
    }

    #[cfg(unix)]
    #[test]
    fn errno_like_xstrtoul() {
        use crate::errno::{errno, set_errno};
        set_errno(libc::EINVAL);
        assert_eq!(xstrtou_errno(b"7"), Some(7));
        assert_eq!(errno(), 0);
        set_errno(libc::EINVAL);
        assert_eq!(xstrtou_errno(b"7k"), None);
        assert_eq!(errno(), 0);
        assert_eq!(xstrtou_errno(b"99999999999999999999999"), None);
        assert_eq!(errno(), libc::ERANGE);
        // `-` で始まれば errno に触れない
        set_errno(libc::EINVAL);
        assert_eq!(xstrtou_errno(b" -5"), None);
        assert_eq!(errno(), libc::EINVAL);
        assert_eq!(trim_leading_space(b" \t+8"), b"+8");
        assert_eq!(trim_leading_space(b"   "), b"");
    }
}
