//! MD5 (RFC 1321)。
//!
//! `cksum`・`md5sum` (`-a md5`) と `sort -R` (GNU の `compare_random`) で使う。
//!
//! ```
//! use fsh_common::md5::Md5;
//!
//! let mut h = Md5::new();
//! h.update(b"a");
//! h.update(b"bc");
//! assert_eq!(h.finalize(), fsh_common::md5::digest(b"abc"));
//! ```
//!
//! RustCrypto の `md-5` (0.10) より速くするため自前で実装する。1 ラウンドの依存の連鎖
//! (直前に更新した語 `b` から次の `b` まで) を短くするのが要点で、
//!
//! - 定数・メッセージの語・古い語 `a` の和は `b` を待たずに先に計算する。
//! - 第 2 ラウンドの `G = (b & d) | (c & !d)` は 2 つの項のビットが重ならないので和で表し、
//!   `b` に依存しない `c & !d` を先に足しておく。
//!
//! これで GNU が使う OpenSSL のアセンブリ実装とほぼ同じ速さになる (`crates/cksum/README.md` と `crates/md5sum/README.md` の計測結果を参照)。

/// ブロックの大きさ (バイト)。
const BLOCK: usize = 64;

/// 各ステップの定数 (`floor(abs(sin(i + 1)) * 2^32)`)。
const K: [u32; 64] = [
    0xd76a_a478,
    0xe8c7_b756,
    0x2420_70db,
    0xc1bd_ceee,
    0xf57c_0faf,
    0x4787_c62a,
    0xa830_4613,
    0xfd46_9501,
    0x6980_98d8,
    0x8b44_f7af,
    0xffff_5bb1,
    0x895c_d7be,
    0x6b90_1122,
    0xfd98_7193,
    0xa679_438e,
    0x49b4_0821,
    0xf61e_2562,
    0xc040_b340,
    0x265e_5a51,
    0xe9b6_c7aa,
    0xd62f_105d,
    0x0244_1453,
    0xd8a1_e681,
    0xe7d3_fbc8,
    0x21e1_cde6,
    0xc337_07d6,
    0xf4d5_0d87,
    0x455a_14ed,
    0xa9e3_e905,
    0xfcef_a3f8,
    0x676f_02d9,
    0x8d2a_4c8a,
    0xfffa_3942,
    0x8771_f681,
    0x6d9d_6122,
    0xfde5_380c,
    0xa4be_ea44,
    0x4bde_cfa9,
    0xf6bb_4b60,
    0xbebf_bc70,
    0x289b_7ec6,
    0xeaa1_27fa,
    0xd4ef_3085,
    0x0488_1d05,
    0xd9d4_d039,
    0xe6db_99e5,
    0x1fa2_7cf8,
    0xc4ac_5665,
    0xf429_2244,
    0x432a_ff97,
    0xab94_23a7,
    0xfc93_a039,
    0x655b_59c3,
    0x8f0c_cc92,
    0xffef_f47d,
    0x8584_5dd1,
    0x6fa8_7e4f,
    0xfe2c_e6e0,
    0xa301_4314,
    0x4e08_11a1,
    0xf753_7e82,
    0xbd3a_f235,
    0x2ad7_d2bb,
    0xeb86_d391,
];

/// 計算途中の状態。
///
/// 複製 (`Clone`) すると、それまでの入力を処理した状態から続けて別々の入力を処理できる
/// (`sort -R` は鍵を処理した状態を複製して各行のキーを足す)。
#[derive(Clone, Debug)]
pub struct Md5 {
    state: [u32; 4],
    buf: [u8; BLOCK],
    buf_len: usize,
    /// これまでに処理したバイト数。
    total: u64,
}

impl Default for Md5 {
    fn default() -> Self {
        Self::new()
    }
}

impl Md5 {
    /// 空の入力の状態を作る。
    #[must_use]
    pub fn new() -> Md5 {
        Md5 {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            buf: [0; BLOCK],
            buf_len: 0,
            total: 0,
        }
    }

    /// `data` を続けて処理する。分割の仕方によらず、つなげて 1 回で渡した場合と同じ結果になる。
    pub fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let n = (BLOCK - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + n].copy_from_slice(&data[..n]);
            self.buf_len += n;
            data = &data[n..];
            if self.buf_len < BLOCK {
                return;
            }
            let block = self.buf;
            compress(&mut self.state, &block);
            self.buf_len = 0;
        }
        let full = data.len() / BLOCK * BLOCK;
        compress(&mut self.state, &data[..full]);
        let rest = &data[full..];
        self.buf[..rest.len()].copy_from_slice(rest);
        self.buf_len = rest.len();
    }

    /// パディングを足して、ダイジェスト (16 バイト) を返す。
    #[must_use]
    pub fn finalize(mut self) -> [u8; 16] {
        let bits = self.total.wrapping_mul(8);
        let mut pad = [0u8; 2 * BLOCK];
        pad[0] = 0x80;
        // 0x80 と長さ (8 バイト) が収まるよう、56 (mod 64) バイトまで埋める
        let pad_len = if self.buf_len < 56 {
            56 - self.buf_len
        } else {
            120 - self.buf_len
        };
        pad[pad_len..pad_len + 8].copy_from_slice(&bits.to_le_bytes());
        self.update(&pad[..pad_len + 8]);
        debug_assert_eq!(self.buf_len, 0);
        let mut out = [0u8; 16];
        for (o, s) in out.chunks_exact_mut(4).zip(self.state) {
            o.copy_from_slice(&s.to_le_bytes());
        }
        out
    }
}

/// `data` のダイジェストを返す。
#[must_use]
pub fn digest(data: &[u8]) -> [u8; 16] {
    let mut h = Md5::new();
    h.update(data);
    h.finalize()
}

/// 最適化の壁。LLVM は整数の和を並べ替えて定数を最後に足すため (依存の連鎖が 1 命令長くなる)、
/// `a + m + k` を先に計算した値として固定する。
///
/// x86・x86_64・aarch64 以外では何もしない関数になる (結果は変わらず、速くならないだけ)。
#[inline(always)]
fn opaque(mut x: u32) -> u32 {
    // SAFETY: 命令は無く (コメントだけ)、レジスタの値をそのまま返す (メモリ・フラグ・スタックに触れない)。
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    unsafe {
        core::arch::asm!("/* {0:e} */", inout(reg) x, options(pure, nomem, nostack, preserves_flags));
    }
    // SAFETY: 同上。
    #[cfg(target_arch = "aarch64")]
    unsafe {
        core::arch::asm!("/* {0:w} */", inout(reg) x, options(pure, nomem, nostack, preserves_flags));
    }
    x
}

macro_rules! step {
    // 第 1 ラウンド: F = d ^ (b & (c ^ d))
    (F, $a:ident, $b:ident, $c:ident, $d:ident, $m:expr, $k:expr, $s:expr) => {
        $a = opaque($a.wrapping_add($m).wrapping_add($k));
        $a = $a
            .wrapping_add($d ^ ($b & ($c ^ $d)))
            .rotate_left($s)
            .wrapping_add($b);
    };
    // 第 2 ラウンド: G = (b & d) + (c & !d) (2 つの項は重ならない)
    (G, $a:ident, $b:ident, $c:ident, $d:ident, $m:expr, $k:expr, $s:expr) => {
        $a = opaque($a.wrapping_add($m).wrapping_add($k).wrapping_add($c & !$d));
        $a = $a.wrapping_add($b & $d).rotate_left($s).wrapping_add($b);
    };
    // 第 3 ラウンド: H = b ^ c ^ d
    (H, $a:ident, $b:ident, $c:ident, $d:ident, $m:expr, $k:expr, $s:expr) => {
        $a = opaque($a.wrapping_add($m).wrapping_add($k));
        $a = $a
            .wrapping_add($b ^ $c ^ $d)
            .rotate_left($s)
            .wrapping_add($b);
    };
    // 第 4 ラウンド: I = c ^ (b | !d)
    (I, $a:ident, $b:ident, $c:ident, $d:ident, $m:expr, $k:expr, $s:expr) => {
        $a = opaque($a.wrapping_add($m).wrapping_add($k));
        $a = $a
            .wrapping_add($c ^ ($b | !$d))
            .rotate_left($s)
            .wrapping_add($b);
    };
}

/// `blocks` (長さは 64 の倍数) を順に処理する。
fn compress(state: &mut [u32; 4], blocks: &[u8]) {
    let [mut a, mut b, mut c, mut d] = *state;
    for block in blocks.chunks_exact(BLOCK) {
        let mut m = [0u32; 16];
        for (w, bytes) in m.iter_mut().zip(block.chunks_exact(4)) {
            *w = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        let (aa, bb, cc, dd) = (a, b, c, d);

        step!(F, a, b, c, d, m[0], K[0], 7);
        step!(F, d, a, b, c, m[1], K[1], 12);
        step!(F, c, d, a, b, m[2], K[2], 17);
        step!(F, b, c, d, a, m[3], K[3], 22);
        step!(F, a, b, c, d, m[4], K[4], 7);
        step!(F, d, a, b, c, m[5], K[5], 12);
        step!(F, c, d, a, b, m[6], K[6], 17);
        step!(F, b, c, d, a, m[7], K[7], 22);
        step!(F, a, b, c, d, m[8], K[8], 7);
        step!(F, d, a, b, c, m[9], K[9], 12);
        step!(F, c, d, a, b, m[10], K[10], 17);
        step!(F, b, c, d, a, m[11], K[11], 22);
        step!(F, a, b, c, d, m[12], K[12], 7);
        step!(F, d, a, b, c, m[13], K[13], 12);
        step!(F, c, d, a, b, m[14], K[14], 17);
        step!(F, b, c, d, a, m[15], K[15], 22);

        step!(G, a, b, c, d, m[1], K[16], 5);
        step!(G, d, a, b, c, m[6], K[17], 9);
        step!(G, c, d, a, b, m[11], K[18], 14);
        step!(G, b, c, d, a, m[0], K[19], 20);
        step!(G, a, b, c, d, m[5], K[20], 5);
        step!(G, d, a, b, c, m[10], K[21], 9);
        step!(G, c, d, a, b, m[15], K[22], 14);
        step!(G, b, c, d, a, m[4], K[23], 20);
        step!(G, a, b, c, d, m[9], K[24], 5);
        step!(G, d, a, b, c, m[14], K[25], 9);
        step!(G, c, d, a, b, m[3], K[26], 14);
        step!(G, b, c, d, a, m[8], K[27], 20);
        step!(G, a, b, c, d, m[13], K[28], 5);
        step!(G, d, a, b, c, m[2], K[29], 9);
        step!(G, c, d, a, b, m[7], K[30], 14);
        step!(G, b, c, d, a, m[12], K[31], 20);

        step!(H, a, b, c, d, m[5], K[32], 4);
        step!(H, d, a, b, c, m[8], K[33], 11);
        step!(H, c, d, a, b, m[11], K[34], 16);
        step!(H, b, c, d, a, m[14], K[35], 23);
        step!(H, a, b, c, d, m[1], K[36], 4);
        step!(H, d, a, b, c, m[4], K[37], 11);
        step!(H, c, d, a, b, m[7], K[38], 16);
        step!(H, b, c, d, a, m[10], K[39], 23);
        step!(H, a, b, c, d, m[13], K[40], 4);
        step!(H, d, a, b, c, m[0], K[41], 11);
        step!(H, c, d, a, b, m[3], K[42], 16);
        step!(H, b, c, d, a, m[6], K[43], 23);
        step!(H, a, b, c, d, m[9], K[44], 4);
        step!(H, d, a, b, c, m[12], K[45], 11);
        step!(H, c, d, a, b, m[15], K[46], 16);
        step!(H, b, c, d, a, m[2], K[47], 23);

        step!(I, a, b, c, d, m[0], K[48], 6);
        step!(I, d, a, b, c, m[7], K[49], 10);
        step!(I, c, d, a, b, m[14], K[50], 15);
        step!(I, b, c, d, a, m[5], K[51], 21);
        step!(I, a, b, c, d, m[12], K[52], 6);
        step!(I, d, a, b, c, m[3], K[53], 10);
        step!(I, c, d, a, b, m[10], K[54], 15);
        step!(I, b, c, d, a, m[1], K[55], 21);
        step!(I, a, b, c, d, m[8], K[56], 6);
        step!(I, d, a, b, c, m[15], K[57], 10);
        step!(I, c, d, a, b, m[6], K[58], 15);
        step!(I, b, c, d, a, m[13], K[59], 21);
        step!(I, a, b, c, d, m[4], K[60], 6);
        step!(I, d, a, b, c, m[11], K[61], 10);
        step!(I, c, d, a, b, m[2], K[62], 15);
        step!(I, b, c, d, a, m[9], K[63], 21);

        a = a.wrapping_add(aa);
        b = b.wrapping_add(bb);
        c = c.wrapping_add(cc);
        d = d.wrapping_add(dd);
    }
    *state = [a, b, c, d];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(data: &[u8]) -> String {
        digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn rfc1321_test_suite() {
        let cases = [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(hex(input.as_bytes()), want, "{input:?}");
        }
    }

    /// 長さ・分割の仕方を変えて md-5 クレートと比べる (パディングの境界 55・56・63・64 バイトを含む)。
    #[test]
    fn matches_reference() {
        use md5_ref::Digest;
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 31 + i / 7) as u8).collect();
        for len in (0..200).chain([511, 512, 513, 1000]) {
            let input = &data[..len];
            let want = md5_ref::Md5::digest(input);
            for split in [0, 1, 7, 63, 64, 65] {
                let split = split.min(len);
                let mut h = Md5::new();
                h.update(&input[..split]);
                h.update(&input[split..]);
                assert_eq!(h.finalize()[..], want[..], "len {len} split {split}");
            }
            assert_eq!(digest(input)[..], want[..], "len {len}");
        }
    }

    /// 複製した状態から別々の入力を続けても、互いに影響しない (`sort -R` の使い方)。
    #[test]
    fn clone_continues_independently() {
        let mut base = Md5::new();
        base.update(b"0123456789abcdef");
        for tail in [&b""[..], b"x", b"line\n", &[0u8; 100]] {
            let mut h = base.clone();
            h.update(tail);
            let mut whole = b"0123456789abcdef".to_vec();
            whole.extend_from_slice(tail);
            assert_eq!(h.finalize(), digest(&whole));
        }
        assert_eq!(base.finalize(), digest(b"0123456789abcdef"));
    }
}
