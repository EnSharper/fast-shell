//! ダンプ本体 (GNU od の `write_block` / `dump` / `dump_strings`)。

use crate::float;
use crate::input::Input;
use crate::output::{Fatal, Output};
use crate::spec::{Kind, Spec};

/// アドレスの表示形式 (`format_address`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddrFmt {
    /// 表示しない。
    None,
    /// `base` 進数で `pad` 桁以上。
    Std { base: u32, pad: usize },
    /// `(アドレス)` (`-A n` で擬似開始アドレスを指定した場合。8 進数 7 桁)。
    Paren,
    /// `アドレス (アドレス + offset)`。
    Label { base: u32, pad: usize, offset: u64 },
}

impl AddrFmt {
    /// 2 つ目以降の形式の行の先頭に置く空白の数 (`address_pad_len`)。
    pub fn pad_len(self) -> usize {
        match self {
            AddrFmt::None => 0,
            AddrFmt::Std { pad, .. } | AddrFmt::Label { pad, .. } => pad,
            AddrFmt::Paren => 7,
        }
    }

    /// アドレスを書き、`c` があれば続けて書く。
    fn write(self, out: &mut Vec<u8>, addr: u64, c: Option<u8>) {
        match self {
            AddrFmt::None => {}
            AddrFmt::Std { base, pad } => {
                write_std_address(out, addr, base, pad);
                out.extend(c);
            }
            AddrFmt::Paren => {
                out.push(b'(');
                write_std_address(out, addr, 8, 7);
                out.push(b')');
                out.extend(c);
            }
            AddrFmt::Label { base, pad, offset } => {
                write_std_address(out, addr, base, pad);
                out.extend_from_slice(b" (");
                write_std_address(out, addr.wrapping_add(offset), base, pad);
                out.push(b')');
                out.extend(c);
            }
        }
    }
}

/// アドレスを `base` 進数で `pad` 桁以上 (上位を `0` で埋める) で書く。
///
/// 行ごとに呼ぶので、一時バッファに作ってから可変長でコピーする代わりに、桁数を先に求めて
/// 出力に直接書く (一時バッファの 1 バイトずつの書き込みをまとめて読み出すとストアフォワーディングが
/// 効かず遅い)。
#[inline]
fn write_std_address(out: &mut Vec<u8>, mut addr: u64, base: u32, pad: usize) {
    const ZEROS: [u8; 32] = [b'0'; 32];
    let bits = (64 - addr.leading_zeros()) as usize;
    let digits = match base {
        8 => bits.div_ceil(3),
        16 => bits.div_ceil(4),
        _ => {
            let mut n = 1;
            let mut x = addr;
            while x >= 10 {
                x /= 10;
                n += 1;
            }
            n
        }
    };
    // 呼び出し側の不変条件: `pad` は 32 以下 (`-A` の形式ごとの固定値で、実際は 6 か 7)。
    // 桁数は 22 以下 (u64 の 8 進数) なので、`n` は `ZEROS` の長さに収まる。これを破ると
    // 下の切り出しで panic する (release では debug_assert が無いため)。
    let n = digits.max(pad).max(1);
    debug_assert!(n <= ZEROS.len());
    let start = out.len();
    out.extend_from_slice(&ZEROS);
    out.truncate(start + n);
    let dst = &mut out[start + n - digits.max(1)..];
    // 基数ごとに定数で割る (GNU と同じく、汎用の割り算より速い)
    match base {
        8 => write_octal(dst, addr),
        16 => {
            for d in dst.iter_mut().rev() {
                *d = HEX_DIGITS[(addr & 15) as usize];
                addr >>= 4;
            }
        }
        _ => {
            for d in dst.iter_mut().rev() {
                *d = b'0' + (addr % 10) as u8;
                addr /= 10;
            }
        }
    }
}

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// 1 バイトを 16 進 2 桁にする表。
static HEX_PAIRS: [[u8; 2]; 256] = {
    let mut t = [[0u8; 2]; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = [HEX_DIGITS[i >> 4], HEX_DIGITS[i & 15]];
        i += 1;
    }
    t
};

/// 9 ビットの値を 8 進数 3 桁にする表。
static OCT_TRIPLES: [[u8; 3]; 512] = {
    let mut t = [[0u8; 3]; 512];
    let mut i = 0;
    while i < 512 {
        t[i] = [
            b'0' + (i >> 6) as u8,
            b'0' + ((i >> 3) & 7) as u8,
            b'0' + (i & 7) as u8,
        ];
        i += 1;
    }
    t
};

/// `dst` (長さが桁数) に `v` の下位の桁を 8 進数で書く (上位の桁は捨てる)。
///
/// 1 桁ずつではなく、表で 3 桁ずつ書く。
#[inline(always)]
fn write_octal(dst: &mut [u8], mut v: u64) {
    let mut i = dst.len();
    while i >= 3 {
        dst[i - 3..i].copy_from_slice(&OCT_TRIPLES[(v & 511) as usize]);
        v >>= 9;
        i -= 3;
    }
    for d in dst[..i].iter_mut().rev() {
        *d = b'0' + (v & 7) as u8;
        v >>= 3;
    }
}

/// `-t c` の表示 (`print_ascii`)。C ロケールの `isprint` (0x20〜0x7e) で判定する。
const fn char_repr(c: u8) -> ([u8; 3], usize) {
    const fn esc(b: u8) -> ([u8; 3], usize) {
        ([b'\\', b, 0], 2)
    }
    match c {
        0 => esc(b'0'),
        7 => esc(b'a'),
        8 => esc(b'b'),
        0x0c => esc(b'f'),
        b'\n' => esc(b'n'),
        b'\r' => esc(b'r'),
        b'\t' => esc(b't'),
        0x0b => esc(b'v'),
        0x20..=0x7e => ([c, 0, 0], 1),
        _ => ([b'0' + (c >> 6), b'0' + ((c >> 3) & 7), b'0' + (c & 7)], 3),
    }
}

/// `-t c` の各バイトの表示 (3 バイトまでの文字列と、4 バイト目に長さ)。
static CHAR_TABLE: [[u8; 4]; 256] = {
    let mut t = [[0u8; 4]; 256];
    let mut i = 0;
    while i < 256 {
        let (s, n) = char_repr(i as u8);
        t[i] = [s[0], s[1], s[2], n as u8];
        i += 1;
    }
    t
};

/// `-t a` の各バイトの表示 (形式は [`CHAR_TABLE`] と同じ)。
static NAMED_TABLE: [[u8; 4]; 256] = {
    let mut t = [[0u8; 4]; 256];
    let mut i = 0;
    while i < 256 {
        let c = (i & 0x7f) as u8;
        t[i] = if c == 127 {
            [b'd', b'e', b'l', 3]
        } else if c <= 0x20 {
            let name = CHARNAME[c as usize];
            if name.len() == 3 {
                [name[0], name[1], name[2], 3]
            } else {
                [name[0], name[1], 0, 2]
            }
        } else {
            [c, 0, 0, 1]
        };
        i += 1;
    }
    t
};

/// 表の文字列を空白で 3 バイトに右詰めにした表 (要素の幅は 3 以上なので、行の中では
/// 常に 3 バイトを書けばよく、長さが可変のコピーにならない)。
const fn right_aligned(table: &[[u8; 4]; 256]) -> [[u8; 3]; 256] {
    let mut t = [[b' '; 3]; 256];
    let mut i = 0;
    while i < 256 {
        let n = table[i][3] as usize;
        let mut j = 0;
        while j < n {
            t[i][3 - n + j] = table[i][j];
            j += 1;
        }
        i += 1;
    }
    t
}

/// [`CHAR_TABLE`] を右詰めにしたもの。
static CHAR_TABLE3: [[u8; 3]; 256] = right_aligned(&CHAR_TABLE);

/// [`NAMED_TABLE`] を右詰めにしたもの。
static NAMED_TABLE3: [[u8; 3]; 256] = right_aligned(&NAMED_TABLE);

/// `-t a` の制御文字の名前 (`charname`)。
const CHARNAME: [&[u8]; 33] = [
    b"nul", b"soh", b"stx", b"etx", b"eot", b"enq", b"ack", b"bel", b"bs", b"ht", b"nl", b"vt",
    b"ff", b"cr", b"so", b"si", b"dle", b"dc1", b"dc2", b"dc3", b"dc4", b"nak", b"syn", b"etb",
    b"can", b"em", b"sub", b"esc", b"fs", b"gs", b"rs", b"us", b"sp",
];

/// C ロケールの `isprint`。
#[inline]
fn is_print(c: u8) -> bool {
    (0x20..0x7f).contains(&c)
}

const SPACES: [u8; 64] = [b' '; 64];

/// 空白を `n` 個書く。
///
/// 行ごとに呼ぶので、256 バイト以下 (`-w 32` の 1 行程度まで) なら長さが可変の `memset`
/// (関数呼び出し) を避け、定数の 64 バイトずつ (4 回まで) 書いてから余分を切り詰める。
/// それより長ければ (大きな `-w` 等) ループが長くならないよう `resize` に任せる。
#[inline]
fn push_spaces(out: &mut Vec<u8>, n: usize) {
    if n <= 4 * SPACES.len() {
        let end = out.len() + n;
        while out.len() < end {
            out.extend_from_slice(&SPACES);
        }
        out.truncate(end);
    } else {
        out.resize(out.len() + n, b' ');
    }
}

/// `printf ("%*s", width, s)`。
#[inline]
fn push_padded(out: &mut Vec<u8>, width: usize, s: &[u8]) {
    if width > s.len() {
        push_spaces(out, width - s.len());
    }
    out.extend_from_slice(s);
}

/// 行の配置を決めた出力形式。
#[derive(Clone, Debug)]
pub struct Layout {
    pub spec: Spec,
    /// 1 行の要素数。
    pub fields: usize,
    /// 行全体で要素に振り分ける空白の量 (`pad_width`)。
    pub pad: usize,
    /// すべての要素の幅が等しければその幅 (行ごとに割り算をしないよう先に求めておく)。
    uniform: Option<usize>,
}

impl Layout {
    /// 左から `k` 番目の要素の幅 (前の空白を含む)。
    #[inline]
    fn width(&self, k: usize) -> usize {
        let pad = self.pad as u128;
        let fields = self.fields as u128;
        let k = k as u128;
        let rem = pad * (fields - k) / fields;
        let next = pad * (fields - k - 1) / fields;
        (rem - next) as usize + self.spec.field_width
    }

    /// すべての要素の幅が等しければその幅。
    fn uniform_width(pad: usize, fields: usize, field_width: usize) -> Option<usize> {
        (pad % fields == 0).then(|| pad / fields + field_width)
    }
}

/// 各形式の配置を求める (GNU の main の該当部分)。
pub fn layouts(specs: &[Spec], bytes_per_block: usize) -> Vec<Layout> {
    let width_per_block = specs
        .iter()
        .map(|s| (s.field_width + 1).saturating_mul(bytes_per_block / s.size))
        .max()
        .unwrap_or(0);
    specs
        .iter()
        .map(|&spec| {
            let fields = bytes_per_block / spec.size;
            // 巨大な幅 (確保に失敗して終了する) でもあふれないようにする
            let pad = width_per_block.saturating_sub(spec.field_width.saturating_mul(fields));
            Layout {
                spec,
                fields,
                pad,
                uniform: Layout::uniform_width(pad, fields, spec.field_width),
            }
        })
        .collect()
}

/// 整数を読む (`size` は 1, 2, 4, 8)。
#[inline]
fn read_uint(b: &[u8], size: usize, big: bool) -> u64 {
    let mut v = 0u64;
    if big {
        for &x in &b[..size] {
            v = (v << 8) | u64::from(x);
        }
    } else {
        for &x in b[..size].iter().rev() {
            v = (v << 8) | u64::from(x);
        }
    }
    v
}

/// 符号付きに拡張する。
#[inline]
fn sign_extend(v: u64, size: usize) -> i64 {
    let shift = 64 - 8 * size as u32;
    ((v << shift) as i64) >> shift
}

/// 10 進数の文字列 (右詰め) を `tmp` の末尾に作り、開始位置を返す。
#[inline]
fn fmt_dec(mut v: u64, tmp: &mut [u8; 24]) -> usize {
    let mut i = tmp.len();
    loop {
        i -= 1;
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            return i;
        }
    }
}

/// 1 つの形式の `count` 個の要素を書く (`print_function`)。
fn write_fields(out: &mut Vec<u8>, layout: &Layout, block: &[u8], count: usize, big: bool) {
    let spec = &layout.spec;
    let size = spec.size;
    match (spec.kind, layout.uniform) {
        (kind, Some(w)) if kind != Kind::Float => {
            // 空白で埋めてから各要素を右詰めで書き込む (どの値も `field_width` 桁に収まる)
            let start = out.len();
            push_spaces(out, count * w);
            let dst = &mut out[start..];
            let block = &block[..count * size];
            // 要素の幅が `field_width + 1` (形式が 1 つだけのときなど) なら幅を定数にした版を使う
            let tight = w == spec.field_width + 1;
            match (kind, size) {
                (Kind::Octal, 1) if tight => oct_fields::<1, 3, 4>(dst, block, w, big),
                (Kind::Octal, 1) => oct_fields::<1, 3, 0>(dst, block, w, big),
                (Kind::Octal, 2) if tight => oct_fields::<2, 6, 7>(dst, block, w, big),
                (Kind::Octal, 2) => oct_fields::<2, 6, 0>(dst, block, w, big),
                (Kind::Octal, 4) if tight => oct_fields::<4, 11, 12>(dst, block, w, big),
                (Kind::Octal, 4) => oct_fields::<4, 11, 0>(dst, block, w, big),
                (Kind::Octal, _) if tight => oct_fields::<8, 22, 23>(dst, block, w, big),
                (Kind::Octal, _) => oct_fields::<8, 22, 0>(dst, block, w, big),
                (Kind::Hex, 1) if tight => hex_fields::<1, 3>(dst, block, w, big),
                (Kind::Hex, 1) => hex_fields::<1, 0>(dst, block, w, big),
                (Kind::Hex, 2) if tight => hex_fields::<2, 5>(dst, block, w, big),
                (Kind::Hex, 2) => hex_fields::<2, 0>(dst, block, w, big),
                (Kind::Hex, 4) if tight => hex_fields::<4, 9>(dst, block, w, big),
                (Kind::Hex, 4) => hex_fields::<4, 0>(dst, block, w, big),
                (Kind::Hex, _) if tight => hex_fields::<8, 17>(dst, block, w, big),
                (Kind::Hex, _) => hex_fields::<8, 0>(dst, block, w, big),
                (Kind::UnsignedDec | Kind::SignedDec, 1) => {
                    dec_fields::<1>(dst, block, w, big, kind)
                }
                (Kind::UnsignedDec | Kind::SignedDec, 2) => {
                    dec_fields::<2>(dst, block, w, big, kind)
                }
                (Kind::UnsignedDec | Kind::SignedDec, 4) => {
                    dec_fields::<4>(dst, block, w, big, kind)
                }
                (Kind::UnsignedDec | Kind::SignedDec, _) => {
                    dec_fields::<8>(dst, block, w, big, kind)
                }
                (Kind::Char, _) if tight => table_fields::<4>(dst, block, w, &CHAR_TABLE3),
                (Kind::Char, _) => table_fields::<0>(dst, block, w, &CHAR_TABLE3),
                (_, _) if tight => table_fields::<4>(dst, block, w, &NAMED_TABLE3),
                (_, _) => table_fields::<0>(dst, block, w, &NAMED_TABLE3),
            }
        }
        _ => {
            for k in 0..count {
                write_one(out, layout, &block[k * size..], layout.width(k), big);
            }
        }
    }
}

/// `rest` の先頭の `w` バイトを切り出す。
///
/// `chunks_exact_mut(w)` は作るときに可変の `w` で割り算をするため、行ごとに使うと遅い。
#[inline(always)]
fn next_field<'a>(rest: &mut &'a mut [u8], w: usize) -> &'a mut [u8] {
    let (field, tail) = std::mem::take(rest).split_at_mut(w);
    *rest = tail;
    field
}

/// `block` の `SIZE` バイトずつの要素と、`dst` の幅 `w` の要素の組に `f` を適用する。
///
/// `W` が 0 でなければ `w` と等しい定数で、要素の位置の計算を定数にできる。
#[inline(always)]
fn each_field<const SIZE: usize, const W: usize>(
    dst: &mut [u8],
    block: &[u8],
    w: usize,
    mut f: impl FnMut(&mut [u8], &[u8]),
) {
    if W != 0 {
        debug_assert_eq!(w, W);
        for (field, chunk) in dst.chunks_exact_mut(W).zip(block.chunks_exact(SIZE)) {
            f(field, chunk);
        }
    } else {
        let mut rest = dst;
        for chunk in block.chunks_exact(SIZE) {
            f(next_field(&mut rest, w), chunk);
        }
    }
}

/// 幅 `w` の要素を空白で埋めた `dst` に、8 進数の数字を右詰めで書く
/// (`SIZE` バイトの整数を `ND` 桁で。`W` は 0 でなければ `w` と等しい定数)。
#[inline(always)]
fn oct_fields<const SIZE: usize, const ND: usize, const W: usize>(
    dst: &mut [u8],
    block: &[u8],
    w: usize,
    big: bool,
) {
    each_field::<SIZE, W>(dst, block, w, |field, chunk| {
        let len = field.len();
        write_octal(&mut field[len - ND..], read_uint(chunk, SIZE, big));
    });
}

/// 幅 `w` の要素を空白で埋めた `dst` に、10 進数を右詰めで書く。
#[inline(always)]
fn dec_fields<const SIZE: usize>(dst: &mut [u8], block: &[u8], w: usize, big: bool, kind: Kind) {
    each_field::<SIZE, 0>(dst, block, w, |field, chunk| {
        let raw = read_uint(chunk, SIZE, big);
        let (mut v, negative) = if kind == Kind::SignedDec {
            let x = sign_extend(raw, SIZE);
            (x.unsigned_abs(), x < 0)
        } else {
            (raw, false)
        };
        let mut i = w;
        loop {
            i -= 1;
            field[i] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        if negative {
            field[i - 1] = b'-';
        }
    });
}

/// 幅 `w` (3 以上) の要素を空白で埋めた `dst` に、1 バイトごとの表の文字列
/// (空白で 3 バイトに右詰めにしたもの) を書く。`W` は [`each_field`] と同じ。
#[inline(always)]
fn table_fields<const W: usize>(dst: &mut [u8], block: &[u8], w: usize, table: &[[u8; 3]; 256]) {
    each_field::<1, W>(dst, block, w, |field, chunk| {
        let len = field.len();
        field[len - 3..].copy_from_slice(&table[usize::from(chunk[0])]);
    });
}

/// 幅 `w` の要素を空白で埋めた `dst` に、16 進数の数字を右詰めで書く
/// (`SIZE` バイトの整数を `2 * SIZE` 桁で。`W` は [`each_field`] と同じ)。
#[inline(always)]
fn hex_fields<const SIZE: usize, const W: usize>(
    dst: &mut [u8],
    block: &[u8],
    w: usize,
    big: bool,
) {
    each_field::<SIZE, W>(dst, block, w, |field, chunk| {
        let len = field.len();
        let digits = &mut field[len - 2 * SIZE..];
        for j in 0..SIZE {
            let b = if big { chunk[j] } else { chunk[SIZE - 1 - j] };
            let pair = HEX_PAIRS[usize::from(b)];
            digits[2 * j] = pair[0];
            digits[2 * j + 1] = pair[1];
        }
    });
}

/// 1 要素を幅 `w` で書く。
fn write_one(out: &mut Vec<u8>, layout: &Layout, b: &[u8], w: usize, big: bool) {
    let spec = &layout.spec;
    let size = spec.size;
    match spec.kind {
        Kind::Hex | Kind::Octal => {
            let (shift, mask) = if spec.kind == Kind::Hex {
                (4, 15)
            } else {
                (3, 7)
            };
            let mut v = read_uint(b, size, big);
            let mut tmp = [0u8; 24];
            let nd = spec.field_width;
            for d in tmp[..nd].iter_mut().rev() {
                *d = HEX_DIGITS[(v & mask) as usize];
                v >>= shift;
            }
            push_padded(out, w, &tmp[..nd]);
        }
        Kind::UnsignedDec => {
            let mut tmp = [0u8; 24];
            let i = fmt_dec(read_uint(b, size, big), &mut tmp);
            push_padded(out, w, &tmp[i..]);
        }
        Kind::SignedDec => {
            let v = sign_extend(read_uint(b, size, big), size);
            let mut tmp = [0u8; 24];
            let mut i = fmt_dec(v.unsigned_abs(), &mut tmp);
            if v < 0 {
                i -= 1;
                tmp[i] = b'-';
            }
            push_padded(out, w, &tmp[i..]);
        }
        Kind::Float => {
            let mut s = Vec::with_capacity(32);
            match size {
                4 => float::ftoastr(f32::from_bits(read_uint(b, 4, big) as u32), &mut s),
                8 => float::dtoastr(f64::from_bits(read_uint(b, 8, big)), &mut s),
                _ => {
                    let mut raw = [0u8; 16];
                    raw.copy_from_slice(&b[..16]);
                    if big {
                        raw.reverse();
                    }
                    let mut x = [0u8; 10];
                    x.copy_from_slice(&raw[..10]);
                    float::ldtoastr(&x, &mut s);
                }
            }
            push_padded(out, w, &s);
        }
        Kind::Named | Kind::Char => {
            let table = if spec.kind == Kind::Char {
                &CHAR_TABLE
            } else {
                &NAMED_TABLE
            };
            let e = &table[usize::from(b[0])];
            push_padded(out, w, &e[..usize::from(e[3])]);
        }
    }
}

/// ダンプの設定。
pub struct Config {
    pub layouts: Vec<Layout>,
    pub bytes_per_block: usize,
    pub addr: AddrFmt,
    pub abbreviate: bool,
    pub big_endian: bool,
    /// 先頭のアドレス (読み飛ばした量)。
    pub start: u64,
    /// 出力を終えるアドレス (`-N`)。
    pub end: Option<u64>,
}

/// 重複した行の判定の状態 (`write_block` の static 変数)。
struct Dup {
    first: bool,
    prev_pair_equal: bool,
}

/// 2 つのブロック (同じ長さ) が等しいか。
///
/// 行ごとに呼ぶので、`memcmp` を呼ぶ代わりに 16 バイト (残りは 8 バイト) ずつ整数として比べる
/// (乱数のような入力では最初の 16 バイトで決まる)。
#[inline]
fn blocks_equal(a: &[u8], b: &[u8]) -> bool {
    debug_assert_eq!(a.len(), b.len());
    let mut ca = a.chunks_exact(16);
    let mut cb = b.chunks_exact(16);
    for (x, y) in (&mut ca).zip(&mut cb) {
        let x = u128::from_ne_bytes(x.try_into().unwrap());
        let y = u128::from_ne_bytes(y.try_into().unwrap());
        if x != y {
            return false;
        }
    }
    let (ra, rb) = (ca.remainder(), cb.remainder());
    if ra.len() >= 8 {
        let x = u64::from_ne_bytes(ra[..8].try_into().unwrap());
        let y = u64::from_ne_bytes(rb[..8].try_into().unwrap());
        x == y && ra[8..] == rb[8..]
    } else {
        ra == rb
    }
}

/// 1 ブロックを出力する (`write_block`)。
fn write_block(
    cfg: &Config,
    dup: &mut Dup,
    out: &mut Vec<u8>,
    offset: u64,
    n_bytes: usize,
    prev: &[u8],
    curr: &[u8],
) {
    let bpb = cfg.bytes_per_block;
    if cfg.abbreviate && !dup.first && n_bytes == bpb && blocks_equal(&prev[..bpb], &curr[..bpb]) {
        if !dup.prev_pair_equal {
            out.extend_from_slice(b"*\n");
            dup.prev_pair_equal = true;
        }
    } else {
        dup.prev_pair_equal = false;
        for (i, layout) in cfg.layouts.iter().enumerate() {
            // 行ごとの割り算を避ける (半端なのは最後の行だけ)
            let blank = if n_bytes == bpb {
                0
            } else {
                (bpb - n_bytes) / layout.spec.size
            };
            if i == 0 {
                // `-A n` では関数を呼ばない (行ごとに呼ぶため)
                if cfg.addr != AddrFmt::None {
                    cfg.addr.write(out, offset, None);
                }
            } else {
                push_spaces(out, cfg.addr.pad_len());
            }
            write_fields(out, layout, curr, layout.fields - blank, cfg.big_endian);
            if layout.spec.trailer {
                let pad = layout.pad * blank / layout.fields;
                push_spaces(out, blank * layout.spec.field_width + pad);
                out.extend_from_slice(b"  >");
                let start = out.len();
                out.extend_from_slice(&curr[..n_bytes]);
                for c in &mut out[start..] {
                    *c = if is_print(*c) { *c } else { b'.' };
                }
                out.push(b'<');
            }
            out.push(b'\n');
        }
    }
    dup.first = false;
}

/// 形式の要素の大きさの最小公倍数 (`get_lcm`)。
pub fn lcm_of(specs: &[Spec]) -> usize {
    fn gcd(a: usize, b: usize) -> usize {
        if b == 0 {
            a
        } else {
            gcd(b, a % b)
        }
    }
    specs.iter().fold(1, |l, s| l / gcd(l, s.size) * s.size)
}

/// 通常のダンプ (`dump`)。読み込みエラーが無ければ `Ok(true)`。
///
/// `blocks` はブロックの作業バッファ 3 つ (大きさ `bytes_per_block`、0 で初期化済み)。
/// GNU の 2 つのバッファ (直前とその前に出力したブロック) と読み込み用。
pub fn dump(
    cfg: &Config,
    input: &mut Input,
    out: &mut Output,
    blocks: [Vec<u8>; 3],
) -> Result<bool, Fatal> {
    let bpb = cfg.bytes_per_block;
    let lcm = lcm_of(&cfg.layouts.iter().map(|l| l.spec).collect::<Vec<_>>());
    let mut dup = Dup {
        first: true,
        prev_pair_equal: false,
    };
    // 直前に出力したブロックと、その 1 つ前のブロック (GNU の 2 つのバッファ)
    let [mut last, mut before_last, mut cur] = blocks;
    let mut offset = cfg.start;
    let mut ok = true;
    let mut n_read;
    loop {
        let n_needed = match cfg.end {
            Some(end) => {
                if offset >= end {
                    n_read = 0;
                    break;
                }
                (end - offset).min(bpb as u64) as usize
            }
            None => bpb,
        };
        // バッファにまとまって読めているブロックはコピーせずに処理する
        if n_needed == bpb && input.buffered().len() >= bpb {
            let avail = input.buffered();
            let mut count = avail.len() / bpb;
            if let Some(end) = cfg.end {
                // 32bit では残りのブロック数が usize に収まらないことがある
                count =
                    count.min(usize::try_from((end - offset) / bpb as u64).unwrap_or(usize::MAX));
            }
            for j in 0..count {
                let prev: &[u8] = if j == 0 {
                    &last
                } else {
                    &avail[(j - 1) * bpb..j * bpb]
                };
                write_block(
                    cfg,
                    &mut dup,
                    &mut out.buf,
                    offset,
                    bpb,
                    prev,
                    &avail[j * bpb..(j + 1) * bpb],
                );
                offset += bpb as u64;
                out.maybe_flush()?;
            }
            if count >= 2 {
                before_last.copy_from_slice(&avail[(count - 2) * bpb..(count - 1) * bpb]);
            } else {
                std::mem::swap(&mut before_last, &mut last);
            }
            last.copy_from_slice(&avail[(count - 1) * bpb..count * bpb]);
            input.consume(count * bpb);
            continue;
        }
        n_read = input.read_block(&mut cur[..n_needed]);
        let block_ok = !input.take_error();
        ok &= block_ok;
        if n_read < bpb {
            break;
        }
        write_block(cfg, &mut dup, &mut out.buf, offset, bpb, &last, &cur);
        out.maybe_flush()?;
        offset += bpb as u64;
        // GNU のバッファの入れ替え
        std::mem::swap(&mut before_last, &mut last);
        std::mem::swap(&mut last, &mut cur);
        if !block_ok {
            // GNU はここでループを抜けた後、1 つ前のブロック (読み込み先だったバッファの
            // 古い内容) をもう一度出力する
            cur.copy_from_slice(&before_last);
            break;
        }
    }
    if n_read > 0 {
        let bytes_to_write = n_read.div_ceil(lcm) * lcm;
        cur[n_read..bytes_to_write].fill(0);
        write_block(cfg, &mut dup, &mut out.buf, offset, n_read, &last, &cur);
        offset += n_read as u64;
    }
    cfg.addr.write(&mut out.buf, offset, Some(b'\n'));
    out.maybe_flush()?;
    Ok(ok)
}

/// 文字列のダンプ (`dump_strings`)。読み込みエラーが無ければ `Ok(true)`。
pub fn dump_strings(
    cfg: &Config,
    string_min: u64,
    input: &mut Input,
    out: &mut Output,
) -> Result<bool, Fatal> {
    let mut buf: Vec<u8> = Vec::new();
    let mut address = cfg.start;
    let mut ok = true;
    'tryline: loop {
        if let Some(end) = cfg.end {
            if end < string_min || end - string_min <= address {
                break;
            }
        }
        buf.clear();
        let mut i = 0;
        while i < string_min {
            let c = input.read_char();
            ok &= !input.take_error();
            address = address.wrapping_add(1);
            let Some(c) = c else {
                return Ok(ok);
            };
            if !is_print(c) {
                continue 'tryline;
            }
            buf.push(c);
            i += 1;
        }
        while cfg.end.is_none_or(|end| address < end) {
            let c = input.read_char();
            ok &= !input.take_error();
            address = address.wrapping_add(1);
            let Some(c) = c else {
                return Ok(ok);
            };
            if c == 0 {
                break;
            }
            if !is_print(c) {
                continue 'tryline;
            }
            buf.push(c);
        }
        let len = buf.len() as u64;
        cfg.addr.write(
            &mut out.buf,
            address.wrapping_sub(len).wrapping_sub(1),
            Some(b' '),
        );
        out.buf.extend_from_slice(&buf);
        out.buf.push(b'\n');
        out.maybe_flush()?;
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_equal_detects_any_differing_byte() {
        for len in [0, 7, 8, 9, 15, 16, 17, 24, 25, 31, 33] {
            let a: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
            assert!(blocks_equal(&a, &a.clone()), "len={len}");
            for k in 0..len {
                let mut b = a.clone();
                b[k] ^= 0x80;
                assert!(!blocks_equal(&a, &b), "len={len} k={k}");
            }
        }
    }

    #[test]
    fn right_aligned_tables_match() {
        for (t4, t3) in [(&CHAR_TABLE, &CHAR_TABLE3), (&NAMED_TABLE, &NAMED_TABLE3)] {
            for i in 0..256 {
                let n = usize::from(t4[i][3]);
                let mut want = [b' '; 3];
                want[3 - n..].copy_from_slice(&t4[i][..n]);
                assert_eq!(t3[i], want, "i={i}");
            }
        }
    }

    #[test]
    fn write_octal_matches_format() {
        let values = [
            0u64,
            1,
            7,
            8,
            0o777,
            0o1000,
            0xffff,
            0x1234_5678,
            0xffff_ffff,
            0x0123_4567_89ab_cdef,
            u64::MAX,
        ];
        for nd in [3, 6, 11, 22] {
            for &v in &values {
                let mut dst = vec![0u8; nd];
                write_octal(&mut dst, v);
                let full = format!("{:0>22o}", v);
                assert_eq!(dst, full.as_bytes()[22 - nd..], "nd={nd} v={v:o}");
            }
        }
    }
}
