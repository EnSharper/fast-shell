//! 復号 (gnulib の `base64_decode_ctx`・`base32_decode_ctx` と basenc.c の各 `*_decode_ctx`)。
//!
//! GNU の復号は入力のブロックごとに呼ばれ、ブロックをまたぐ文字の組は文脈 (ctx) に持ち越す。
//! 改行を除いた入力を 4 文字 (base32 は 8 文字、Z85 は 5 文字) の組に区切り、組ごとに
//! `decode_4` (`decode_8`) で復号して、最初に不正な組が現れた所で止まる。止まった組の
//! 途中まで復号できたバイト (`YQ=A` の `a` 等) も出力される。本実装は同じ規則を
//! ブロックの区切りによらない形で実装し、改行もパディングも無い組は表引きでまとめて復号する。
//!
//! 各復号器は、出力先に `入力の長さ + SLACK` バイト以上の領域を受け取り、書いたバイト数と
//! 成否を返す。

use crate::args::Encoding;
use crate::encode::Z85;

/// 出力先に入力の長さより余分に必要なバイト数 (持ち越した組と 8 バイト単位の書き込みの分)。
pub const SLACK: usize = 16;

/// 表で不正な文字を表す値。
const INV: u8 = 0xff;

/// 復号の状態。
pub trait Decoder {
    /// `input` を復号して `out` に書く。書いたバイト数と、不正な入力が無かったかを返す。
    fn decode(&mut self, input: &[u8], out: &mut [u8]) -> (usize, bool);
    /// 入力の終わりで、持ち越した文字を処理する。
    fn finish(&mut self, out: &mut [u8]) -> (usize, bool);
}

/// `encoding` の復号器を作る。
///
/// 復号器は改行を読み飛ばす。`ignore_garbage` (`-i`) なら、GNU が復号の前に取り除く
/// バイト ([`keep_table`] で残さないバイト) もすべて読み飛ばす。
pub fn decoder(encoding: Encoding, ignore_garbage: bool) -> Box<dyn Decoder> {
    let mut skip = [false; 256];
    if ignore_garbage {
        for (s, k) in skip.iter_mut().zip(keep_table(encoding)) {
            *s = !k;
        }
    } else {
        skip[usize::from(b'\n')] = true;
    }
    match encoding {
        Encoding::Base64 => Box::new(Base64::new(&B64_STD_TABLES, skip)),
        Encoding::Base64Url => Box::new(Base64::new(&B64_URL_TABLES, skip)),
        Encoding::Base32 => Box::new(Base32::new(&B32_STD_TABLES, skip)),
        // -i では W-Z をゴミとして読み飛ばす
        Encoding::Base32Hex if ignore_garbage => {
            Box::new(Base32::new(&B32_HEX_STRICT_TABLES, skip))
        }
        Encoding::Base32Hex => Box::new(Base32::new(&B32_HEX_TABLES, skip)),
        Encoding::Base16 => Box::new(Base16 { nibble: None, skip }),
        Encoding::Base2Msbf => Box::new(Base2 {
            msb_first: true,
            bits: 0,
            octet: 0,
            skip,
        }),
        Encoding::Base2Lsbf => Box::new(Base2 {
            msb_first: false,
            bits: 0,
            octet: 0,
            skip,
        }),
        Encoding::Z85 => Box::new(Z85Dec {
            buf: [0; 5],
            n: 0,
            skip,
        }),
    }
}

/// `-i` で残すバイトか (GNU の `isbase (c) || c == '='`)。
pub fn keep_table(encoding: Encoding) -> [bool; 256] {
    let mut t = [false; 256];
    t[usize::from(b'=')] = true;
    match encoding {
        Encoding::Base64 => mark(&mut t, &B64_STD_TABLES.values),
        Encoding::Base64Url => mark(&mut t, &B64_URL_TABLES.values),
        Encoding::Base32 => mark(&mut t, &B32_STD_TABLES.values),
        Encoding::Base32Hex => {
            // isbase32hex は 0-9 と A-V だけ (W-Z は復号では受け付けるがゴミとして除く)
            for c in (b'0'..=b'9').chain(b'A'..=b'V') {
                t[usize::from(c)] = true;
            }
        }
        Encoding::Base16 => {
            for c in (b'0'..=b'9').chain(b'A'..=b'F') {
                t[usize::from(c)] = true;
            }
        }
        Encoding::Base2Msbf | Encoding::Base2Lsbf => {
            t[usize::from(b'0')] = true;
            t[usize::from(b'1')] = true;
        }
        Encoding::Z85 => {
            for &c in Z85 {
                t[usize::from(c)] = true;
            }
            // GNU の isz85 は strchr を使うため、NUL もアルファベットとみなされる
            t[0] = true;
        }
    }
    t
}

fn mark(keep: &mut [bool; 256], values: &[u8; 256]) {
    for (k, &v) in keep.iter_mut().zip(values) {
        if v != INV {
            *k = true;
        }
    }
}

/// 文字の値の表と、組の中の位置ごとにシフト済みの値の表 (不正な文字は最上位ビットが立つ)。
pub struct Tables {
    values: [u8; 256],
    shifted: [[u32; 256]; 4],
}

const INV32: u32 = 0x8000_0000;

/// `alphabet[i]` の値を `i` とする表を作る。`extra` は追加で受け付ける文字と値。
const fn tables(alphabet: &[u8], extra: &[(u8, u8)], bits: u32) -> Tables {
    let mut values = [INV; 256];
    let mut i = 0;
    while i < alphabet.len() {
        values[alphabet[i] as usize] = i as u8;
        i += 1;
    }
    let mut i = 0;
    while i < extra.len() {
        values[extra[i].0 as usize] = extra[i].1;
        i += 1;
    }
    let mut shifted = [[INV32; 256]; 4];
    let mut c = 0;
    while c < 256 {
        if values[c] != INV {
            let mut k = 0;
            while k < 4 {
                shifted[k][c] = (values[c] as u32) << (bits * (3 - k as u32));
                k += 1;
            }
        }
        c += 1;
    }
    Tables { values, shifted }
}

static B64_STD_TABLES: Tables = tables(
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/",
    &[],
    6,
);
// '+' と '/' を含むブロックは呼び出し側で拒否する (GNU の base64url_decode_ctx_wrapper)
static B64_URL_TABLES: Tables = tables(
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_",
    &[],
    6,
);
static B32_STD_TABLES: Tables = tables(b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567", &[], 5);
// GNU は base32hex の文字だけを base32 の文字に置き換えてから base32 として復号するため、
// 置き換えられない W-Z は base32 の値 (22-25) のまま受け付けられる
static B32_HEX_TABLES: Tables = tables(
    b"0123456789ABCDEFGHIJKLMNOPQRSTUV",
    &[(b'W', 22), (b'X', 23), (b'Y', 24), (b'Z', 25)],
    5,
);
static B32_HEX_STRICT_TABLES: Tables = tables(b"0123456789ABCDEFGHIJKLMNOPQRSTUV", &[], 5);

/// base64 / base64url。
struct Base64 {
    /// 読み飛ばすバイト。
    skip: [bool; 256],
    t: &'static Tables,
    buf: [u8; 4],
    n: usize,
}

impl Base64 {
    fn new(t: &'static Tables, skip: [bool; 256]) -> Self {
        Base64 {
            skip,
            t,
            buf: [0; 4],
            n: 0,
        }
    }
}

/// gnulib の `decode_4`。`g` は改行を除いた 4 文字以下の組。
/// 不正な組でも、それまでに復号できたバイトは書く。
fn decode_4(values: &[u8; 256], g: &[u8], out: &mut [u8], o: &mut usize) -> bool {
    let v = |i: usize| values[usize::from(g[i])];
    if g.len() < 2 || v(0) == INV || v(1) == INV {
        return false;
    }
    out[*o] = (v(0) << 2) | (v(1) >> 4);
    *o += 1;
    if g.len() == 2 {
        return false;
    }
    if g[2] == b'=' {
        return g.len() == 4 && g[3] == b'=';
    }
    if v(2) == INV {
        return false;
    }
    out[*o] = (v(1) << 4) | (v(2) >> 2);
    *o += 1;
    if g.len() == 3 {
        return false;
    }
    if g[3] == b'=' {
        return true;
    }
    if v(3) == INV {
        return false;
    }
    out[*o] = (v(2) << 6) | v(3);
    *o += 1;
    true
}

impl Decoder for Base64 {
    fn decode(&mut self, input: &[u8], out: &mut [u8]) -> (usize, bool) {
        let t = self.t;
        let mut i = 0;
        let mut o = 0;
        loop {
            if self.n == 0 {
                // 改行もパディングも無い組をまとめて復号する
                let [t0, t1, t2, t3] = &t.shifted;
                while i + 8 <= input.len() {
                    let s = &input[i..i + 8];
                    let a = t0[usize::from(s[0])]
                        | t1[usize::from(s[1])]
                        | t2[usize::from(s[2])]
                        | t3[usize::from(s[3])];
                    let b = t0[usize::from(s[4])]
                        | t1[usize::from(s[5])]
                        | t2[usize::from(s[6])]
                        | t3[usize::from(s[7])];
                    if (a | b) & INV32 != 0 {
                        break;
                    }
                    let v = u64::from(a) << 40 | u64::from(b) << 16;
                    out[o..o + 8].copy_from_slice(&v.to_be_bytes());
                    o += 6;
                    i += 8;
                }
                while i + 4 <= input.len() {
                    let s = &input[i..i + 4];
                    let a = t0[usize::from(s[0])]
                        | t1[usize::from(s[1])]
                        | t2[usize::from(s[2])]
                        | t3[usize::from(s[3])];
                    if a & INV32 != 0 {
                        break;
                    }
                    out[o..o + 4].copy_from_slice(&(a << 8).to_be_bytes());
                    o += 3;
                    i += 4;
                }
            }
            let Some(&c) = input.get(i) else {
                return (o, true);
            };
            i += 1;
            if self.skip[usize::from(c)] {
                continue;
            }
            self.buf[self.n] = c;
            self.n += 1;
            if self.n == 4 {
                self.n = 0;
                if !decode_4(&t.values, &self.buf, out, &mut o) {
                    return (o, false);
                }
            }
        }
    }

    fn finish(&mut self, out: &mut [u8]) -> (usize, bool) {
        let mut o = 0;
        if self.n == 0 {
            return (0, true);
        }
        // 4 文字に満たない組は不正 (途中まで復号できたバイトは書く)
        decode_4(&self.t.values, &self.buf[..self.n], out, &mut o);
        self.n = 0;
        (o, false)
    }
}

/// base32 / base32hex。
struct Base32 {
    /// 読み飛ばすバイト。
    skip: [bool; 256],
    t: &'static Tables,
    buf: [u8; 8],
    n: usize,
}

impl Base32 {
    fn new(t: &'static Tables, skip: [bool; 256]) -> Self {
        Base32 {
            skip,
            t,
            buf: [0; 8],
            n: 0,
        }
    }
}

/// gnulib の `decode_8`。`g` は改行を除いた 8 文字の組。
fn decode_8(values: &[u8; 256], g: &[u8; 8], out: &mut [u8], o: &mut usize) -> bool {
    let v = |i: usize| values[usize::from(g[i])];
    let pad = |range: std::ops::Range<usize>| g[range].iter().all(|&c| c == b'=');
    if v(0) == INV || v(1) == INV {
        return false;
    }
    out[*o] = (v(0) << 3) | (v(1) >> 2);
    *o += 1;
    if g[2] == b'=' {
        return pad(3..8);
    }
    if v(2) == INV || v(3) == INV {
        return false;
    }
    out[*o] = (v(1) << 6) | (v(2) << 1) | (v(3) >> 4);
    *o += 1;
    if g[4] == b'=' {
        return pad(5..8);
    }
    if v(4) == INV {
        return false;
    }
    out[*o] = (v(3) << 4) | (v(4) >> 1);
    *o += 1;
    if g[5] == b'=' {
        return pad(6..8);
    }
    if v(5) == INV || v(6) == INV {
        return false;
    }
    out[*o] = (v(4) << 7) | (v(5) << 2) | (v(6) >> 3);
    *o += 1;
    if g[7] != b'=' {
        if v(7) == INV {
            return false;
        }
        out[*o] = (v(6) << 5) | v(7);
        *o += 1;
    }
    true
}

impl Decoder for Base32 {
    fn decode(&mut self, input: &[u8], out: &mut [u8]) -> (usize, bool) {
        let t = self.t;
        let mut i = 0;
        let mut o = 0;
        loop {
            if self.n == 0 {
                let [t0, t1, t2, t3] = &t.shifted;
                while i + 8 <= input.len() {
                    let s = &input[i..i + 8];
                    let a = t0[usize::from(s[0])]
                        | t1[usize::from(s[1])]
                        | t2[usize::from(s[2])]
                        | t3[usize::from(s[3])];
                    let b = t0[usize::from(s[4])]
                        | t1[usize::from(s[5])]
                        | t2[usize::from(s[6])]
                        | t3[usize::from(s[7])];
                    if (a | b) & INV32 != 0 {
                        break;
                    }
                    // 20 ビットずつの 2 つを 40 ビットにまとめ、上位に寄せて書く
                    let v = (u64::from(a) << 20 | u64::from(b)) << 24;
                    out[o..o + 8].copy_from_slice(&v.to_be_bytes());
                    o += 5;
                    i += 8;
                }
            }
            let Some(&c) = input.get(i) else {
                return (o, true);
            };
            i += 1;
            if self.skip[usize::from(c)] {
                continue;
            }
            self.buf[self.n] = c;
            self.n += 1;
            if self.n == 8 {
                self.n = 0;
                if !decode_8(&t.values, &self.buf, out, &mut o) {
                    return (o, false);
                }
            }
        }
    }

    fn finish(&mut self, _out: &mut [u8]) -> (usize, bool) {
        // 8 文字に満たない組は何も書かずに不正とする (decode_8 の `inlen < 8`)
        let ok = self.n == 0;
        self.n = 0;
        (0, ok)
    }
}

/// 16 進数 1 桁の値 (大文字だけ。GNU 9.4 は小文字を受け付けない)。
const fn hex_table() -> [u8; 256] {
    let mut t = [INV; 256];
    let mut i = 0;
    while i < 16 {
        t[b"0123456789ABCDEF"[i] as usize] = i as u8;
        i += 1;
    }
    t
}

static HEX: [u8; 256] = hex_table();

/// base16。
struct Base16 {
    /// 読み飛ばすバイト。
    skip: [bool; 256],
    nibble: Option<u8>,
}

impl Decoder for Base16 {
    fn decode(&mut self, input: &[u8], out: &mut [u8]) -> (usize, bool) {
        let mut i = 0;
        let mut o = 0;
        loop {
            if self.nibble.is_none() {
                while i + 2 <= input.len() {
                    let hi = HEX[usize::from(input[i])];
                    let lo = HEX[usize::from(input[i + 1])];
                    if (hi | lo) >= 0x10 {
                        break;
                    }
                    out[o] = hi << 4 | lo;
                    o += 1;
                    i += 2;
                }
            }
            let Some(&c) = input.get(i) else {
                return (o, true);
            };
            i += 1;
            if self.skip[usize::from(c)] {
                continue;
            }
            let v = HEX[usize::from(c)];
            if v == INV {
                return (o, false);
            }
            match self.nibble.take() {
                Some(hi) => {
                    out[o] = hi << 4 | v;
                    o += 1;
                }
                None => self.nibble = Some(v),
            }
        }
    }

    fn finish(&mut self, _out: &mut [u8]) -> (usize, bool) {
        (0, self.nibble.take().is_none())
    }
}

/// base2msbf / base2lsbf。
struct Base2 {
    /// 読み飛ばすバイト。
    skip: [bool; 256],
    msb_first: bool,
    /// 現在のバイトに読んだビット数。
    bits: u32,
    octet: u8,
}

impl Decoder for Base2 {
    fn decode(&mut self, input: &[u8], out: &mut [u8]) -> (usize, bool) {
        const ZEROS: u64 = 0x3030_3030_3030_3030;
        const MASK: u64 = 0xfefe_fefe_fefe_fefe;
        let mut i = 0;
        let mut o = 0;
        loop {
            if self.bits == 0 {
                // 8 文字がすべて '0' か '1' なら、乗算でビットを集める
                while i + 8 <= input.len() {
                    let mut w = [0u8; 8];
                    w.copy_from_slice(&input[i..i + 8]);
                    let x = u64::from_le_bytes(w);
                    if x & MASK != ZEROS {
                        break;
                    }
                    let y = x & 0x0101_0101_0101_0101;
                    out[o] = if self.msb_first {
                        (y.wrapping_mul(0x8040_2010_0804_0201) >> 56) as u8
                    } else {
                        (y.wrapping_mul(0x0102_0408_1020_4080) >> 56) as u8
                    };
                    o += 1;
                    i += 8;
                }
            }
            let Some(&c) = input.get(i) else {
                return (o, true);
            };
            i += 1;
            if self.skip[usize::from(c)] {
                continue;
            }
            if c != b'0' && c != b'1' {
                return (o, false);
            }
            let bit = u8::from(c == b'1');
            let shift = if self.msb_first {
                7 - self.bits
            } else {
                self.bits
            };
            self.octet |= bit << shift;
            self.bits += 1;
            if self.bits == 8 {
                out[o] = self.octet;
                o += 1;
                self.octet = 0;
                self.bits = 0;
            }
        }
    }

    fn finish(&mut self, _out: &mut [u8]) -> (usize, bool) {
        (0, self.bits == 0)
    }
}

/// Z85 の文字の値。
const fn z85_table() -> [u8; 256] {
    let mut t = [INV; 256];
    let mut i = 0;
    while i < 85 {
        t[Z85[i] as usize] = i as u8;
        i += 1;
    }
    t
}

static Z85_VALUES: [u8; 256] = z85_table();

/// Z85。
struct Z85Dec {
    /// 読み飛ばすバイト。
    skip: [bool; 256],
    buf: [u8; 5],
    n: usize,
}

/// 5 文字の値から 4 バイトを求める。2^32 以上になる組 (GNU が拒否する) なら `None`。
fn z85_group(v: [u8; 5]) -> Option<[u8; 4]> {
    let val = v.iter().fold(0u64, |acc, &d| acc * 85 + u64::from(d));
    u32::try_from(val).ok().map(u32::to_be_bytes)
}

impl Decoder for Z85Dec {
    fn decode(&mut self, input: &[u8], out: &mut [u8]) -> (usize, bool) {
        let mut i = 0;
        let mut o = 0;
        loop {
            if self.n == 0 {
                while i + 5 <= input.len() {
                    let s = &input[i..i + 5];
                    let v = [
                        Z85_VALUES[usize::from(s[0])],
                        Z85_VALUES[usize::from(s[1])],
                        Z85_VALUES[usize::from(s[2])],
                        Z85_VALUES[usize::from(s[3])],
                        Z85_VALUES[usize::from(s[4])],
                    ];
                    if v.contains(&INV) {
                        break;
                    }
                    let Some(bytes) = z85_group(v) else {
                        return (o, false);
                    };
                    out[o..o + 4].copy_from_slice(&bytes);
                    o += 4;
                    i += 5;
                }
            }
            let Some(&c) = input.get(i) else {
                return (o, true);
            };
            i += 1;
            if self.skip[usize::from(c)] {
                continue;
            }
            let d = Z85_VALUES[usize::from(c)];
            if d == INV {
                return (o, false);
            }
            self.buf[self.n] = d;
            self.n += 1;
            if self.n == 5 {
                self.n = 0;
                let Some(bytes) = z85_group(self.buf) else {
                    return (o, false);
                };
                out[o..o + 4].copy_from_slice(&bytes);
                o += 4;
            }
        }
    }

    fn finish(&mut self, _out: &mut [u8]) -> (usize, bool) {
        let ok = self.n == 0;
        self.n = 0;
        (0, ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `input` を `chunk` バイトずつ渡して復号する。
    fn dec_chunks(e: Encoding, input: &[u8], chunk: usize) -> (Vec<u8>, bool) {
        let mut d = decoder(e, false);
        let mut result = Vec::new();
        for piece in input.chunks(chunk.max(1)) {
            let mut out = vec![0; piece.len() + SLACK];
            let (n, ok) = d.decode(piece, &mut out);
            result.extend_from_slice(&out[..n]);
            if !ok {
                return (result, false);
            }
        }
        let mut out = vec![0; SLACK];
        let (n, ok) = d.finish(&mut out);
        result.extend_from_slice(&out[..n]);
        (result, ok)
    }

    /// 区切り方によらず同じ結果になることを確かめて返す。
    fn dec(e: Encoding, input: &[u8]) -> (Vec<u8>, bool) {
        let whole = dec_chunks(e, input, input.len());
        for chunk in 1..12 {
            assert_eq!(dec_chunks(e, input, chunk), whole, "{chunk} {input:?}");
        }
        whole
    }

    fn ok(e: Encoding, input: &str) -> Vec<u8> {
        let (out, ok) = dec(e, input.as_bytes());
        assert!(ok, "{input}");
        out
    }

    fn bad(e: Encoding, input: &str) -> Vec<u8> {
        let (out, ok) = dec(e, input.as_bytes());
        assert!(!ok, "{input}");
        out
    }

    #[test]
    fn base64() {
        use Encoding::Base64 as B;
        assert_eq!(ok(B, "Zm9vYmFy"), b"foobar");
        assert_eq!(ok(B, "Zm9v\nYmE=\n"), b"fooba");
        assert_eq!(ok(B, "Z\nm9\nvY\ng=\n=\n"), b"foob");
        assert_eq!(ok(B, "YQ==YQ=="), b"aa");
        assert_eq!(ok(B, ""), b"");
        assert_eq!(ok(B, "\n\n"), b"");
        assert_eq!(bad(B, "YQ=A"), b"a");
        assert_eq!(bad(B, "YQ"), b"a");
        assert_eq!(bad(B, "YWI"), b"ab");
        assert_eq!(bad(B, "YW="), b"a");
        assert_eq!(bad(B, "Y"), b"");
        assert_eq!(bad(B, "Zm9vYm!y"), b"foob");
        assert_eq!(bad(B, "Zm9vY!Fy"), b"foo");
        assert_eq!(bad(B, "Zm9vYm\r\n"), b"foob");
        assert_eq!(bad(B, "===="), b"");
        assert_eq!(bad(B, "Zm9vYmFy_"), b"foobar");
        assert_eq!(ok(Encoding::Base64Url, "-_8="), b"\xfb\xff");
    }

    #[test]
    fn base32() {
        use Encoding::Base32 as B;
        assert_eq!(ok(B, "MZXW6YTBOI======"), b"foobar");
        assert_eq!(ok(B, "MZXW\n6YQ=\n"), b"foob");
        assert_eq!(ok(B, "MY======MY======"), b"ff");
        assert_eq!(bad(B, "MZXW6YQ"), b"");
        assert_eq!(bad(B, "MZXW6Y=A"), b"foo");
        assert_eq!(bad(B, "MZ=====A"), b"f");
        assert_eq!(bad(B, "MZXW6YTB1I======"), b"fooba");
        assert_eq!(ok(Encoding::Base32Hex, "CPNMUOJ1E8======"), b"foobar");
        // W-Z は base32 の値として受け付ける (GNU と同じ)
        assert_eq!(ok(Encoding::Base32Hex, "WXYZ2345"), ok(B, "WXYZCDEF"));
    }

    #[test]
    fn others() {
        assert_eq!(ok(Encoding::Base16, "666F\n6F"), b"foo");
        assert_eq!(bad(Encoding::Base16, "666"), b"f");
        assert_eq!(bad(Encoding::Base16, "66a6"), b"f");
        assert_eq!(
            ok(Encoding::Base2Msbf, "0110011001101111\n01101111"),
            b"foo"
        );
        assert_eq!(ok(Encoding::Base2Lsbf, "01100110\n11110110"), b"fo");
        assert_eq!(bad(Encoding::Base2Lsbf, "0110011"), b"");
        assert_eq!(bad(Encoding::Base2Msbf, "011001102"), b"f");
        assert_eq!(
            ok(Encoding::Z85, "Hello\nWorld"),
            b"\x86\x4F\xD2\x6F\xB5\x59\xF7\x5B"
        );
        assert_eq!(bad(Encoding::Z85, "Hell"), b"");
        assert_eq!(bad(Encoding::Z85, "HelloWorl~"), b"\x86\x4F\xD2\x6F");
        // 2^32 以上になる組
        assert_eq!(bad(Encoding::Z85, "%nSc1"), b"");
        assert_eq!(ok(Encoding::Z85, "%nSc0"), b"\xff\xff\xff\xff");
        // base2 の高速な部分と 1 文字ずつの部分の一致
        let all: Vec<u8> = (0..=255).collect();
        for e in [
            Encoding::Base2Msbf,
            Encoding::Base2Lsbf,
            Encoding::Base16,
            Encoding::Base64,
            Encoding::Base32,
        ] {
            let mut enc = vec![0; e.encoded_len(all.len())];
            crate::encode::encode(e, &all, &mut enc);
            assert_eq!(dec(e, &enc), (all.clone(), true), "{e:?}");
        }
    }

    #[test]
    fn ignore_garbage() {
        let mut d = decoder(Encoding::Base64, true);
        let mut out = [0u8; 64];
        let (n, ok) = d.decode(b"Zm9v!\r\nYm Fy=", &mut out);
        assert!(ok);
        assert_eq!(&out[..n], b"foobar");
        // '=' は取り除かないので、1 文字の組が残り、入力の終わりで不正になる
        let (n, ok) = d.decode(b"!=", &mut out);
        assert_eq!((n, ok), (0, true));
        assert_eq!(d.finish(&mut out), (0, false));
    }

    #[test]
    fn keep() {
        let k = keep_table(Encoding::Z85);
        assert!(k[0] && k[usize::from(b'=')] && !k[usize::from(b'\n')]);
        let k = keep_table(Encoding::Base32Hex);
        assert!(k[usize::from(b'V')] && !k[usize::from(b'W')]);
        let k = keep_table(Encoding::Base64Url);
        assert!(k[usize::from(b'-')] && !k[usize::from(b'+')] && k[usize::from(b'=')]);
    }
}
