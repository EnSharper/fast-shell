//! 符号化 (gnulib の `base64_encode`・`base32_encode` と basenc.c の各 `*_encode`)。
//!
//! 入力をまとめて表引きで変換する。base64 は 3 バイト (24 ビット) を 12 ビットずつに分け、
//! 12 ビットから 2 文字への表 (4096 項目) を 2 回引く。base32 は 5 バイト (40 ビット) を
//! 10 ビットずつ 4 回引く。base16・base2 は 1 バイトからの表を引く。
//!
//! 呼び出し側は、最後のブロック以外は 3・4・5 の倍数の長さで渡す (パディングは入力の
//! 最後にだけ付く)。

use crate::args::Encoding;

const B64_STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const B32_STD: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const B32_HEX: &[u8; 32] = b"0123456789ABCDEFGHIJKLMNOPQRSTUV";
const B16: &[u8; 16] = b"0123456789ABCDEF";
pub(crate) const Z85: &[u8; 85] =
    b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?&<>()[]{}@%$#";

/// `bits` ビットの値から 2 文字への表 (前半の文字が上位ビット)。
const fn pair_table<const N: usize>(alphabet: &[u8], bits: u32) -> [[u8; 2]; N] {
    let mut t = [[0u8; 2]; N];
    let mask = (1usize << bits) - 1;
    let mut i = 0;
    while i < N {
        t[i] = [alphabet[i >> bits], alphabet[i & mask]];
        i += 1;
    }
    t
}

static B64_STD_PAIRS: [[u8; 2]; 4096] = pair_table(B64_STD, 6);
static B64_URL_PAIRS: [[u8; 2]; 4096] = pair_table(B64_URL, 6);
static B32_STD_PAIRS: [[u8; 2]; 1024] = pair_table(B32_STD, 5);
static B32_HEX_PAIRS: [[u8; 2]; 1024] = pair_table(B32_HEX, 5);
static B16_PAIRS: [[u8; 2]; 256] = pair_table(B16, 4);

/// 1 バイトから 8 文字のビット列への表。`msb_first` なら最上位ビットから並べる。
const fn bits_table(msb_first: bool) -> [[u8; 8]; 256] {
    let mut t = [[0u8; 8]; 256];
    let mut i = 0;
    while i < 256 {
        let mut j = 0;
        while j < 8 {
            let bit = if msb_first { 7 - j } else { j };
            t[i][j] = if (i >> bit) & 1 != 0 { b'1' } else { b'0' };
            j += 1;
        }
        i += 1;
    }
    t
}

static B2_MSBF: [[u8; 8]; 256] = bits_table(true);
static B2_LSBF: [[u8; 8]; 256] = bits_table(false);

impl Encoding {
    /// パディング無しで符号化できる組の文字数とバイト数。
    fn group(self) -> (usize, usize) {
        match self {
            Encoding::Base64 | Encoding::Base64Url => (4, 3),
            Encoding::Base32 | Encoding::Base32Hex => (8, 5),
            Encoding::Base16 => (2, 1),
            Encoding::Base2Msbf | Encoding::Base2Lsbf => (8, 1),
            Encoding::Z85 => (5, 4),
        }
    }

    /// `n` バイトを符号化した長さ (GNU の `BASE_LENGTH`)。Z85 は `n` が 4 の倍数のとき。
    pub fn encoded_len(self, n: usize) -> usize {
        match self {
            Encoding::Base64 | Encoding::Base64Url => n.div_ceil(3) * 4,
            Encoding::Base32 | Encoding::Base32Hex => n.div_ceil(5) * 8,
            Encoding::Base16 => n * 2,
            Encoding::Base2Msbf | Encoding::Base2Lsbf => n * 8,
            Encoding::Z85 => n / 4 * 5,
        }
    }
}

/// `input` を符号化して `dst` (長さは `encoded_len (input.len ())`) に書く。
///
/// Z85 では `input` の長さが 4 の倍数でなければならない (呼び出し側で確認する)。
pub fn encode(encoding: Encoding, input: &[u8], dst: &mut [u8]) {
    match encoding {
        Encoding::Base64 => base64(&B64_STD_PAIRS, B64_STD, input, dst),
        Encoding::Base64Url => base64(&B64_URL_PAIRS, B64_URL, input, dst),
        Encoding::Base32 => base32(&B32_STD_PAIRS, B32_STD, input, dst),
        Encoding::Base32Hex => base32(&B32_HEX_PAIRS, B32_HEX, input, dst),
        Encoding::Base16 => {
            for (d, &b) in dst.chunks_exact_mut(2).zip(input) {
                d.copy_from_slice(&B16_PAIRS[usize::from(b)]);
            }
        }
        Encoding::Base2Msbf => bits(&B2_MSBF, input, dst),
        Encoding::Base2Lsbf => bits(&B2_LSBF, input, dst),
        Encoding::Z85 => z85(input, dst),
    }
}

fn base64(pairs: &[[u8; 2]; 4096], alphabet: &[u8; 64], input: &[u8], dst: &mut [u8]) {
    // SIMD で符号化できる部分 (12 バイトずつ) を先に処理する
    let full = input.len() / 3 * 3;
    let done = crate::simd::encode_base64(&input[..full], dst, alphabet[62] == b'-');
    base64_scalar(pairs, alphabet, &input[done..], &mut dst[done / 3 * 4..]);
}

/// 表引きによる base64 の符号化 (パディングを含む)。
fn base64_scalar(pairs: &[[u8; 2]; 4096], alphabet: &[u8; 64], input: &[u8], dst: &mut [u8]) {
    let full = input.len() / 3 * 3;
    let (body, tail) = input.split_at(full);
    let (dst_body, dst_tail) = dst.split_at_mut(full / 3 * 4);
    // 残りを 12 バイトずつ (16 文字) 処理する
    let mut src = body.chunks_exact(12);
    let mut out = dst_body.chunks_exact_mut(16);
    for (s, d) in (&mut src).zip(&mut out) {
        for k in 0..4 {
            let v = usize::from(s[3 * k]) << 16
                | usize::from(s[3 * k + 1]) << 8
                | usize::from(s[3 * k + 2]);
            d[4 * k..4 * k + 2].copy_from_slice(&pairs[v >> 12]);
            d[4 * k + 2..4 * k + 4].copy_from_slice(&pairs[v & 0xfff]);
        }
    }
    for (s, d) in src
        .remainder()
        .chunks_exact(3)
        .zip(out.into_remainder().chunks_exact_mut(4))
    {
        let v = usize::from(s[0]) << 16 | usize::from(s[1]) << 8 | usize::from(s[2]);
        d[..2].copy_from_slice(&pairs[v >> 12]);
        d[2..].copy_from_slice(&pairs[v & 0xfff]);
    }
    if !tail.is_empty() {
        // 1 バイトなら 2 文字 + "==", 2 バイトなら 3 文字 + "="
        let b0 = usize::from(tail[0]);
        let b1 = tail.get(1).map_or(0, |&b| usize::from(b));
        dst_tail[0] = alphabet[b0 >> 2];
        dst_tail[1] = alphabet[((b0 << 4) | (b1 >> 4)) & 0x3f];
        dst_tail[2] = if tail.len() == 2 {
            alphabet[(b1 << 2) & 0x3f]
        } else {
            b'='
        };
        dst_tail[3] = b'=';
    }
}

fn base32(pairs: &[[u8; 2]; 1024], alphabet: &[u8; 32], input: &[u8], dst: &mut [u8]) {
    let full = input.len() / 5 * 5;
    let (body, tail) = input.split_at(full);
    let (dst_body, dst_tail) = dst.split_at_mut(full / 5 * 8);
    // SIMD で符号化できる部分 (20 バイトずつ) を先に処理する
    let done = crate::simd::encode_base32(body, dst_body, alphabet[0] == b'0');
    let (body, dst_body) = (&body[done..], &mut dst_body[done / 5 * 8..]);
    for (s, d) in body.chunks_exact(5).zip(dst_body.chunks_exact_mut(8)) {
        let v = u64::from(s[0]) << 32
            | u64::from(s[1]) << 24
            | u64::from(s[2]) << 16
            | u64::from(s[3]) << 8
            | u64::from(s[4]);
        d[0..2].copy_from_slice(&pairs[(v >> 30) as usize]);
        d[2..4].copy_from_slice(&pairs[(v >> 20) as usize & 0x3ff]);
        d[4..6].copy_from_slice(&pairs[(v >> 10) as usize & 0x3ff]);
        d[6..8].copy_from_slice(&pairs[v as usize & 0x3ff]);
    }
    if !tail.is_empty() {
        let mut s = [0u8; 5];
        s[..tail.len()].copy_from_slice(tail);
        let v = s.iter().fold(0u64, |acc, &b| acc << 8 | u64::from(b));
        // 入力のバイト数に対する有効な文字数 (残りは '=')
        let chars = [0, 2, 4, 5, 7][tail.len()];
        for (j, d) in dst_tail.iter_mut().enumerate() {
            *d = if j < chars {
                alphabet[(v >> (35 - 5 * j)) as usize & 0x1f]
            } else {
                b'='
            };
        }
    }
}

fn bits(table: &[[u8; 8]; 256], input: &[u8], dst: &mut [u8]) {
    for (d, &b) in dst.chunks_exact_mut(8).zip(input) {
        d.copy_from_slice(&table[usize::from(b)]);
    }
}

fn z85(input: &[u8], dst: &mut [u8]) {
    for (s, d) in input.chunks_exact(4).zip(dst.chunks_exact_mut(5)) {
        let mut v = u32::from_be_bytes([s[0], s[1], s[2], s[3]]);
        for c in d.iter_mut().rev() {
            *c = Z85[(v % 85) as usize];
            v /= 85;
        }
    }
}

/// SIMD でまとめて書くために、行の後ろに要る余裕 (バイト数)。
const PAD: usize = 32;

/// 出力の折り返し (GNU の `wrap_write`)。
///
/// 改行は次のデータを書くときに入れる (桁がちょうど幅に達した時点では入れない)。
/// 最後の行の改行は [`Wrapper::finish`] で付ける。
///
/// 出力先は呼び出し側が用意した領域で、同じ領域を繰り返し使える (`Vec` に追加する形にすると、
/// 符号化の前に領域を 0 で埋める処理が毎回要る)。
#[derive(Debug)]
pub struct Wrapper {
    width: usize,
    column: usize,
}

impl Wrapper {
    /// 幅 `width` (0 なら折り返さない) で折り返す。
    pub fn new(width: usize) -> Self {
        Wrapper { width, column: 0 }
    }

    /// `n` 文字を折り返すときに要る、出力先の長さ。
    pub fn buffer_len(&self, n: usize) -> usize {
        // 改行は多くても n / width + 1 個
        n + n.checked_div(self.width).map_or(0, |lines| lines + 1) + PAD
    }

    /// `data` を折り返しながら `out` の先頭から書き、書いたバイト数を返す。
    ///
    /// `out` の長さは [`Self::buffer_len`]`(data.len())` 以上。
    pub fn wrap(&mut self, mut data: &[u8], out: &mut [u8]) -> usize {
        if self.width == 0 {
            out[..data.len()].copy_from_slice(data);
            return data.len();
        }
        let mut o = 0;
        while !data.is_empty() {
            if self.column == self.width {
                out[o] = b'\n';
                o += 1;
                self.column = 0;
            }
            if self.column == 0 {
                let (used, written) = wrap_lines(data, &mut out[o..], self.width);
                if used > 0 {
                    // 最後の行の改行は次のデータで書く
                    data = &data[used..];
                    o += written - 1;
                    self.column = self.width;
                    continue;
                }
            }
            let n = (self.width - self.column).min(data.len());
            out[o..o + n].copy_from_slice(&data[..n]);
            o += n;
            self.column += n;
            data = &data[n..];
        }
        o
    }

    /// `data` を符号化し、折り返しながら `out` の先頭から書く。書いたバイト数を返す。
    ///
    /// `n` を符号化した長さ ([`Encoding::encoded_len`]) として、`out` の長さは
    /// [`Self::buffer_len`]`(n)` 以上、作業用の `tmp` の長さは `n` 以上。
    ///
    /// 幅が文字の組 (base64 なら 4 文字) の倍数なら、1 行分ずつ直接 `out` に符号化する
    /// (符号化した後で改行を挿入するためのコピーを省く)。ただし base32 を SIMD で符号化できる場合は、
    /// 行に分けずに符号化してから折り返すほうが速い。
    pub fn encode(
        &mut self,
        encoding: Encoding,
        mut data: &[u8],
        out: &mut [u8],
        tmp: &mut [u8],
    ) -> usize {
        let total = encoding.encoded_len(data.len());
        if self.width == 0 {
            encode(encoding, data, &mut out[..total]);
            return total;
        }
        let (chars, bytes) = encoding.group();
        let whole = matches!(encoding, Encoding::Base32 | Encoding::Base32Hex)
            && crate::simd::use_base32(data.len());
        if whole || self.width % chars != 0 || self.column % chars != 0 {
            let encoded = &mut tmp[..total];
            encode(encoding, data, encoded);
            return self.wrap(encoded, out);
        }
        let mut o = 0;
        let url = encoding == Encoding::Base64Url;
        while !data.is_empty() {
            if self.column == self.width {
                out[o] = b'\n';
                o += 1;
                self.column = 0;
            }
            if self.column == 0 && (url || encoding == Encoding::Base64) {
                // 行全体を SIMD でまとめて符号化する (最後の行の改行は次のデータで書く)
                let (used, written) =
                    crate::simd::encode_base64_lines(data, &mut out[o..], self.width, url);
                if used > 0 {
                    data = &data[used..];
                    o += written - 1;
                    self.column = self.width;
                    continue;
                }
            }
            let take = ((self.width - self.column) / chars * bytes).min(data.len());
            let n = encoding.encoded_len(take);
            encode(encoding, &data[..take], &mut out[o..o + n]);
            o += n;
            self.column += n;
            data = &data[take..];
        }
        o
    }

    /// 最後の行を終える改行を返す (折り返さない場合と、出力が無い場合は空)。
    pub fn finish(&mut self) -> &'static [u8] {
        if self.width != 0 && self.column > 0 {
            self.column = 0;
            b"\n"
        } else {
            b""
        }
    }
}

/// `data` の先頭から `width` バイトの行を、行ごとに改行を付けて `out` に書く。
/// 読んだバイト数と書いたバイト数を返す。
///
/// 行の長さによらない [`PAD`] バイト単位のコピーで済ませ、余分に書いた分は改行と次の行で上書きする。
/// 余分に読み書きする余裕の無い最後の数行は扱わない。幅が広ければ通常のコピーで十分に速いので、
/// 何もしない。
fn wrap_lines(data: &[u8], out: &mut [u8], width: usize) -> (usize, usize) {
    const MAX_WIDTH: usize = 256;
    if width > MAX_WIDTH {
        return (0, 0);
    }
    let copied = width.next_multiple_of(PAD);
    let (mut i, mut o) = (0, 0);
    while let (Some(src), Some(dst)) = (data.get(i..i + copied), out.get_mut(o..o + copied + 1)) {
        for (d, s) in dst.chunks_exact_mut(PAD).zip(src.chunks_exact(PAD)) {
            d.copy_from_slice(s);
        }
        dst[width] = b'\n';
        i += width;
        o += width + 1;
    }
    (i, o)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(e: Encoding, input: &[u8]) -> Vec<u8> {
        let mut out = vec![0; e.encoded_len(input.len())];
        encode(e, input, &mut out);
        out
    }

    fn enc(e: Encoding, input: &[u8]) -> String {
        String::from_utf8(encoded(e, input)).unwrap()
    }

    /// `parts` を順に渡して折り返した結果 (最後の改行を含む)。
    ///
    /// 出力先は約束した最小の長さにし、前の内容 (0xaa) が結果に混ざらないことも確かめる。
    fn encode_parts(e: Encoding, width: usize, parts: &[&[u8]]) -> Vec<u8> {
        let mut w = Wrapper::new(width);
        let mut result = Vec::new();
        for part in parts {
            let n = e.encoded_len(part.len());
            let mut out = vec![0xaa; w.buffer_len(n)];
            let mut tmp = vec![0xaa; n];
            let written = w.encode(e, part, &mut out, &mut tmp);
            result.extend_from_slice(&out[..written]);
        }
        result.extend_from_slice(w.finish());
        result
    }

    /// 1 文字ずつ折り返す素朴な実装。
    fn naive_wrap(data: &[u8], width: usize) -> Vec<u8> {
        if width == 0 {
            return data.to_vec();
        }
        let mut out = Vec::new();
        for line in data.chunks(width) {
            out.extend_from_slice(line);
            out.push(b'\n');
        }
        out
    }

    #[test]
    fn rfc4648_vectors() {
        let cases = ["", "f", "fo", "foo", "foob", "fooba", "foobar"];
        let b64 = [
            "", "Zg==", "Zm8=", "Zm9v", "Zm9vYg==", "Zm9vYmE=", "Zm9vYmFy",
        ];
        let b32 = [
            "",
            "MY======",
            "MZXQ====",
            "MZXW6===",
            "MZXW6YQ=",
            "MZXW6YTB",
            "MZXW6YTBOI======",
        ];
        let b32hex = [
            "",
            "CO======",
            "CPNG====",
            "CPNMU===",
            "CPNMUOG=",
            "CPNMUOJ1",
            "CPNMUOJ1E8======",
        ];
        let b16 = [
            "",
            "66",
            "666F",
            "666F6F",
            "666F6F62",
            "666F6F6261",
            "666F6F626172",
        ];
        for (i, c) in cases.iter().enumerate() {
            assert_eq!(enc(Encoding::Base64, c.as_bytes()), b64[i]);
            assert_eq!(enc(Encoding::Base32, c.as_bytes()), b32[i]);
            assert_eq!(enc(Encoding::Base32Hex, c.as_bytes()), b32hex[i]);
            assert_eq!(enc(Encoding::Base16, c.as_bytes()), b16[i]);
        }
    }

    #[test]
    fn other_encodings() {
        assert_eq!(enc(Encoding::Base64Url, b"\xfb\xff"), "-_8=");
        assert_eq!(enc(Encoding::Base64, b"\xfb\xff"), "+/8=");
        assert_eq!(enc(Encoding::Base2Msbf, b"\x01\x80"), "0000000110000000");
        assert_eq!(enc(Encoding::Base2Lsbf, b"\x01\x80"), "1000000000000001");
        // ZeroMQ spec 32 の例
        assert_eq!(
            enc(Encoding::Z85, b"\x86\x4F\xD2\x6F\xB5\x59\xF7\x5B"),
            "HelloWorld"
        );
        // SIMD・12 バイト単位の部分と残りの部分
        let input: Vec<u8> = (0..=255).chain(0..=255).collect();
        let long = enc(Encoding::Base64, &input);
        let mut pieces = String::new();
        for c in input.chunks(3) {
            pieces.push_str(&enc(Encoding::Base64, c));
        }
        assert_eq!(long, pieces);
        let long = enc(Encoding::Base64Url, &input);
        assert_eq!(long, pieces.replace('+', "-").replace('/', "_"));
    }

    /// 1 組ずつ符号化する素朴な base64 (パディングあり)。
    fn naive_base64(alphabet: &[u8; 64], input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for g in input.chunks(3) {
            let b = [g[0], *g.get(1).unwrap_or(&0), *g.get(2).unwrap_or(&0)];
            let v = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
            for k in 0..4 {
                if k <= g.len() {
                    out.push(alphabet[(v >> (18 - 6 * k)) as usize & 0x3f]);
                } else {
                    out.push(b'=');
                }
            }
        }
        out
    }

    /// SIMD の部分・12 バイト単位の表引き・残りの組・パディングを、ランダムな長さと
    /// 位置で素朴な実装と比べる (SIMD を使わない表引きの部分は、SIMD の範囲の後ろの
    /// 16 バイト未満と、入力の先頭をずらした場合に通る)。
    #[test]
    fn base64_matches_naive() {
        // 線形合同法による擬似乱数
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as usize
        };
        let data: Vec<u8> = (0..4096).map(|_| next() as u8).collect();
        for _ in 0..500 {
            let start = next() % 64;
            let len = next() % 300;
            let input = &data[start..start + len];
            for (e, alphabet) in [(Encoding::Base64, B64_STD), (Encoding::Base64Url, B64_URL)] {
                let out = encoded(e, input);
                assert_eq!(out, naive_base64(alphabet, input), "{e:?} {start} {len}");
                // SIMD を使わない表引きだけの場合
                let mut scalar = vec![0u8; e.encoded_len(input.len())];
                let pairs = if e == Encoding::Base64 {
                    &B64_STD_PAIRS
                } else {
                    &B64_URL_PAIRS
                };
                base64_scalar(pairs, alphabet, input, &mut scalar);
                assert_eq!(scalar, out, "{e:?} {start} {len}");
            }
        }
    }

    #[test]
    fn encode_wrapped() {
        let input: Vec<u8> = (0..=255).cycle().take(1020).collect();
        for e in [
            Encoding::Base64,
            Encoding::Base64Url,
            Encoding::Base32,
            Encoding::Base32Hex,
            Encoding::Base16,
            Encoding::Base2Msbf,
            Encoding::Base2Lsbf,
            Encoding::Z85,
        ] {
            let whole = encoded(e, &input);
            let widths = [
                0, 1, 3, 4, 5, 8, 10, 16, 31, 32, 33, 44, 48, 64, 76, 80, 100, 255, 256, 257, 1360,
            ];
            for width in widths.into_iter().chain([usize::MAX - 3, usize::MAX]) {
                let expected = naive_wrap(&whole, width);
                for split in [0, 60, 120, 960, 1020] {
                    let (a, b) = input.split_at(split);
                    let out = encode_parts(e, width, &[a, b]);
                    assert_eq!(out, expected, "{e:?} {width} {split}");
                }
            }
        }
    }

    #[test]
    fn wrapping() {
        let mut out = [0xaa; 64];
        let mut w = Wrapper::new(3);
        assert_eq!(w.wrap(b"abcd", &mut out), 5);
        assert_eq!(&out[..5], b"abc\nd");
        // 前回の内容の上に、途中の桁から続ける
        assert_eq!(w.wrap(b"ef", &mut out), 2);
        assert_eq!(&out[..2], b"ef");
        // ちょうど幅に達した行の改行は、次のデータか終わりで書く
        assert_eq!(w.wrap(b"g", &mut out), 2);
        assert_eq!(&out[..2], b"\ng");
        assert_eq!(w.finish(), b"\n");
        assert_eq!(w.finish(), b"");
        let mut w = Wrapper::new(0);
        assert_eq!(w.wrap(b"abcd", &mut out), 4);
        assert_eq!(&out[..4], b"abcd");
        assert_eq!(w.finish(), b"");
    }

    /// 行ごとのコピーと、約束した最小の長さの出力先を、いろいろな幅と長さで確かめる。
    #[test]
    fn wrap_matches_naive() {
        let data: Vec<u8> = (0..=255).cycle().take(700).collect();
        for width in (0..=70).chain([95, 96, 97, 255, 256, 257, 699, 700, 701]) {
            for len in [0, 1, 31, 32, 33, 64, 65, 300, 699, 700] {
                for split in [0, 1, 17, 64, 65, 300] {
                    let (a, b) = data[..len].split_at(split.min(len));
                    let mut w = Wrapper::new(width);
                    let mut result = Vec::new();
                    for part in [a, b] {
                        let mut out = vec![0xaa; w.buffer_len(part.len())];
                        let n = w.wrap(part, &mut out);
                        result.extend_from_slice(&out[..n]);
                    }
                    result.extend_from_slice(w.finish());
                    assert_eq!(
                        result,
                        naive_wrap(&data[..len], width),
                        "{width} {len} {split}"
                    );
                }
            }
        }
    }
}
