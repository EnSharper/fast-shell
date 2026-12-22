//! POSIX `cksum` の CRC (多項式 0x04C11DB7、上位ビットから処理、初期値 0)。
//!
//! GNU coreutils 9.4 の `cksum.c` / `cksum_pclmul.c` と同じ値を計算する。
//!
//! - 既定は 16 バイトずつ処理するテーブル (slice-by-16)。GNU は slice-by-8。
//! - x86 / x86-64 で PCLMULQDQ・SSSE3 が使えれば、GNU と同じ 128 ビットの
//!   畳み込み (Intel のホワイトペーパー "Fast CRC Computation for Generic Polynomials
//!   Using PCLMULQDQ Instruction" の方法) を使う。定数も GNU と同じ。
//! - aarch64 で PMULL が使えれば、同じ畳み込みを `vmull_p64` で行う。
//!
//! CPU の機能は実行時に一度だけ判定する。

use std::sync::OnceLock;

const POLY: u32 = 0x04C1_1DB7;

/// `TABLES[k][b]` は、バイト `b` の後ろに `k` 個の 0 バイトが続く列の CRC (初期値 0)。
static TABLES: [[u32; 256]; 16] = make_tables();

const fn make_tables() -> [[u32; 256]; 16] {
    let mut t = [[0u32; 256]; 16];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ POLY
            } else {
                c << 1
            };
            bit += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut k = 1;
    while k < 16 {
        let mut i = 0;
        while i < 256 {
            let prev = t[k - 1][i];
            t[k][i] = (prev << 8) ^ t[0][(prev >> 24) as usize];
            i += 1;
        }
        k += 1;
    }
    t
}

/// 1 バイトずつ CRC を更新する (GNU の `crctab[0]` を使う処理と同じ)。
#[inline]
fn update_bytes(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc = (crc << 8) ^ TABLES[0][((crc >> 24) ^ u32::from(b)) as usize];
    }
    crc
}

/// テーブルで CRC を更新する (16 バイトずつ)。
pub fn update_table(mut crc: u32, data: &[u8]) -> u32 {
    let mut chunks = data.chunks_exact(16);
    for c in &mut chunks {
        let a = crc ^ u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        crc = TABLES[15][(a >> 24) as usize]
            ^ TABLES[14][((a >> 16) & 0xff) as usize]
            ^ TABLES[13][((a >> 8) & 0xff) as usize]
            ^ TABLES[12][(a & 0xff) as usize]
            ^ TABLES[11][c[4] as usize]
            ^ TABLES[10][c[5] as usize]
            ^ TABLES[9][c[6] as usize]
            ^ TABLES[8][c[7] as usize]
            ^ TABLES[7][c[8] as usize]
            ^ TABLES[6][c[9] as usize]
            ^ TABLES[5][c[10] as usize]
            ^ TABLES[4][c[11] as usize]
            ^ TABLES[3][c[12] as usize]
            ^ TABLES[2][c[13] as usize]
            ^ TABLES[1][c[14] as usize]
            ^ TABLES[0][c[15] as usize];
    }
    update_bytes(crc, chunks.remainder())
}

/// 畳み込みの定数 (GNU の `four_mult_constant` / `single_mult_constant`)。
/// 上位 64 ビットに掛ける値と下位 64 ビットに掛ける値の組。
const FOUR_MULT: (u64, u64) = (0x8833_794C, 0xE622_8B11);
const SINGLE_MULT: (u64, u64) = (0xC5B9_CD4C, 0xE8A4_5605);

/// 128 ビットの畳み込みによる CRC の更新 (キャリーレス乗算 `clmul` を引数に取る汎用版)。
///
/// 16 バイトのブロックを大きい桁から並べた 128 ビットの値として扱う。aarch64 の実装と、
/// テスト (ソフトウェアのキャリーレス乗算) で使う。
#[cfg_attr(
    not(any(test, target_arch = "aarch64")),
    expect(dead_code, reason = "aarch64 とテストだけで使う")
)]
#[inline(always)]
fn update_fold_generic(crc: u32, data: &[u8], clmul: impl Fn(u64, u64) -> u128) -> u32 {
    let fold = |x: u128, k: (u64, u64)| clmul((x >> 64) as u64, k.0) ^ clmul(x as u64, k.1);
    let block = |i: usize| {
        let mut b = [0u8; 16];
        b.copy_from_slice(&data[i..i + 16]);
        u128::from_be_bytes(b)
    };
    if data.len() < 32 {
        return update_table(crc, data);
    }
    let mut pos;
    let mut acc;
    if data.len() >= 128 {
        let mut a = [block(0), block(16), block(32), block(48)];
        a[0] ^= u128::from(crc) << 96;
        pos = 64;
        while data.len() - pos >= 64 {
            for (j, x) in a.iter_mut().enumerate() {
                *x = fold(*x, FOUR_MULT) ^ block(pos + 16 * j);
            }
            pos += 64;
        }
        acc = a[0];
        for x in &a[1..] {
            acc = fold(acc, SINGLE_MULT) ^ *x;
        }
    } else {
        acc = block(0) ^ (u128::from(crc) << 96);
        pos = 16;
    }
    while data.len() - pos >= 16 {
        acc = fold(acc, SINGLE_MULT) ^ block(pos);
        pos += 16;
    }
    let crc = update_table(0, &acc.to_be_bytes());
    update_bytes(crc, &data[pos..])
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod x86 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    use fsh_common::bytes::prefetch_ahead;

    use super::{update_bytes, update_table, FOUR_MULT, SINGLE_MULT};

    pub fn supported() -> bool {
        is_x86_feature_detected!("pclmulqdq") && is_x86_feature_detected!("ssse3")
    }

    /// PCLMULQDQ による CRC の更新 (GNU の `cksum_pclmul` と同じ処理)。
    ///
    /// # Safety
    ///
    /// CPU が PCLMULQDQ・SSSE3 に対応していること ([`supported`] で確認する)。
    #[target_feature(enable = "pclmulqdq,sse2,ssse3")]
    pub unsafe fn update(crc: u32, data: &[u8]) -> u32 {
        if data.len() < 32 {
            return update_table(crc, data);
        }
        let ptr = data.as_ptr();
        // SAFETY: 読み込みはすべて `data` の範囲内 (`pos + 16 <= data.len()` を確認してから読む)。
        // 呼び出し元が CPU の対応を保証している。
        unsafe {
            let shuffle = _mm_set_epi8(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15);
            // クロージャは古い Rust では target_feature を引き継がず、組み込み関数が
            // インライン展開されないため、マクロで書く
            macro_rules! load {
                ($i:expr) => {
                    _mm_shuffle_epi8(_mm_loadu_si128(ptr.add($i).cast()), shuffle)
                };
            }
            let k4 = _mm_set_epi64x(FOUR_MULT.0 as i64, FOUR_MULT.1 as i64);
            let k1 = _mm_set_epi64x(SINGLE_MULT.0 as i64, SINGLE_MULT.1 as i64);
            let xor_crc = _mm_set_epi32(crc as i32, 0, 0, 0);
            let mut pos;
            let mut acc;
            if data.len() >= 128 {
                let mut a0 = _mm_xor_si128(load!(0), xor_crc);
                let mut a1 = load!(16);
                let mut a2 = load!(32);
                let mut a3 = load!(48);
                pos = 64;
                while data.len() - pos >= 64 {
                    prefetch_ahead(&data[pos..]);
                    let f0 = _mm_xor_si128(
                        _mm_clmulepi64_si128(a0, k4, 0x11),
                        _mm_clmulepi64_si128(a0, k4, 0x00),
                    );
                    let f1 = _mm_xor_si128(
                        _mm_clmulepi64_si128(a1, k4, 0x11),
                        _mm_clmulepi64_si128(a1, k4, 0x00),
                    );
                    let f2 = _mm_xor_si128(
                        _mm_clmulepi64_si128(a2, k4, 0x11),
                        _mm_clmulepi64_si128(a2, k4, 0x00),
                    );
                    let f3 = _mm_xor_si128(
                        _mm_clmulepi64_si128(a3, k4, 0x11),
                        _mm_clmulepi64_si128(a3, k4, 0x00),
                    );
                    a0 = _mm_xor_si128(f0, load!(pos));
                    a1 = _mm_xor_si128(f1, load!(pos + 16));
                    a2 = _mm_xor_si128(f2, load!(pos + 32));
                    a3 = _mm_xor_si128(f3, load!(pos + 48));
                    pos += 64;
                }
                acc = a0;
                for x in [a1, a2, a3] {
                    acc = _mm_xor_si128(
                        _mm_xor_si128(
                            _mm_clmulepi64_si128(acc, k1, 0x11),
                            _mm_clmulepi64_si128(acc, k1, 0x00),
                        ),
                        x,
                    );
                }
            } else {
                acc = _mm_xor_si128(load!(0), xor_crc);
                pos = 16;
            }
            while data.len() - pos >= 16 {
                acc = _mm_xor_si128(
                    _mm_xor_si128(
                        _mm_clmulepi64_si128(acc, k1, 0x11),
                        _mm_clmulepi64_si128(acc, k1, 0x00),
                    ),
                    load!(pos),
                );
                pos += 16;
            }
            let mut bytes = [0u8; 16];
            _mm_storeu_si128(bytes.as_mut_ptr().cast(), _mm_shuffle_epi8(acc, shuffle));
            let crc = update_table(0, &bytes);
            update_bytes(crc, &data[pos..])
        }
    }
}

#[cfg(target_arch = "aarch64")]
mod arm {
    use std::arch::aarch64::vmull_p64;

    pub fn supported() -> bool {
        // PMULL (`vmull_p64`) は `aes` 機能に含まれる。`update` で有効にする機能と揃える
        std::arch::is_aarch64_feature_detected!("neon")
            && std::arch::is_aarch64_feature_detected!("aes")
    }

    /// PMULL による CRC の更新。
    ///
    /// # Safety
    ///
    /// CPU が `neon`・`aes` 機能 (PMULL を含む) に対応していること ([`supported`] で確認する)。
    #[target_feature(enable = "neon,aes")]
    // Rust 1.87 以降では target_feature の関数内で `vmull_p64` が安全な関数になり、
    // MSRV (1.85) では unsafe が必要になるため、バージョンによって警告が出る
    // TODO: MSRV を 1.87 以上に上げたらこの allow と下の unsafe ブロックを外す
    #[allow(unused_unsafe, reason = "unsafe が必要かは Rust のバージョンによる")]
    pub unsafe fn update(crc: u32, data: &[u8]) -> u32 {
        // SAFETY: 呼び出し元が CPU の対応を保証している。`vmull_p64` はメモリを読み書きしない。
        super::update_fold_generic(crc, data, |a, b| unsafe { vmull_p64(a, b) })
    }
}

/// 使う実装の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Table,
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    Pclmul,
    #[cfg(target_arch = "aarch64")]
    Pmull,
}

/// 使う実装。
///
/// 中身は非公開で、値を作れるのは [`detect`] (とテスト用の [`Impl::TABLE`]) だけにする。
/// CPU が対応していない命令の実装を安全なコードから選べないようにするため。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Impl(Kind);

impl Impl {
    /// テーブルによる実装 (どの CPU でも使える)。
    #[cfg(test)]
    pub const TABLE: Impl = Impl(Kind::Table);

    /// PCLMULQDQ による実装か (`--debug` の表示に使う)。
    #[cfg_attr(
        not(any(target_arch = "x86", target_arch = "x86_64")),
        expect(dead_code, reason = "--debug の表示は x86 系だけ")
    )]
    pub fn is_pclmul(self) -> bool {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        {
            self.0 == Kind::Pclmul
        }
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        {
            false
        }
    }
}

/// 実行時の CPU に合った実装 (一度だけ判定する)。
pub fn detect() -> Impl {
    static IMPL: OnceLock<Impl> = OnceLock::new();
    *IMPL.get_or_init(|| {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if x86::supported() {
            return Impl(Kind::Pclmul);
        }
        #[cfg(target_arch = "aarch64")]
        if arm::supported() {
            return Impl(Kind::Pmull);
        }
        Impl(Kind::Table)
    })
}

/// `imp` で CRC を更新する。
#[inline]
pub fn update(imp: Impl, crc: u32, data: &[u8]) -> u32 {
    match imp.0 {
        Kind::Table => update_table(crc, data),
        // SAFETY: `Kind::Pclmul` の `Impl` は `detect` が CPU の対応を確認したときだけ作られる
        // (`Impl` の中身は非公開)。
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        Kind::Pclmul => unsafe { x86::update(crc, data) },
        // SAFETY: `Kind::Pmull` の `Impl` は `detect` が CPU の対応を確認したときだけ作られる
        // (`Impl` の中身は非公開)。
        #[cfg(target_arch = "aarch64")]
        Kind::Pmull => unsafe { arm::update(crc, data) },
    }
}

/// データの CRC にバイト数を加えて仕上げる (GNU の `crc_sum_stream` の後半)。
pub fn finish(mut crc: u32, length: u64) -> u32 {
    let mut n = length;
    while n != 0 {
        crc = (crc << 8) ^ TABLES[0][((crc >> 24) ^ (n as u32 & 0xff)) as usize];
        n >>= 8;
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soft_clmul(a: u64, b: u64) -> u128 {
        let mut r = 0u128;
        for i in 0..64 {
            if b >> i & 1 != 0 {
                r ^= u128::from(a) << i;
            }
        }
        r
    }

    fn data(n: usize) -> Vec<u8> {
        let mut x = 0x1234_5678_u32;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    fn cksum(imp: Impl, data: &[u8]) -> u32 {
        finish(update(imp, 0, data), data.len() as u64)
    }

    #[test]
    fn known_values() {
        assert_eq!(cksum(Impl::TABLE, b""), 4_294_967_295);
        assert_eq!(cksum(Impl::TABLE, b"abc"), 1_219_131_554);
        assert_eq!(cksum(Impl::TABLE, b"hello\n"), 3_015_617_425);
    }

    #[test]
    fn all_impls_agree() {
        let buf = data(5000);
        for len in (0..300).chain([1000, 4095, 4096, 4097, 5000]) {
            for start in [0, 1, 7] {
                if start > len {
                    continue;
                }
                let d = &buf[start..len];
                let init = 0xdead_beef;
                let bytes = update_bytes(init, d);
                assert_eq!(update_table(init, d), bytes, "len {len}");
                assert_eq!(update_fold_generic(init, d, soft_clmul), bytes, "len {len}");
                assert_eq!(update(detect(), init, d), bytes, "len {len}");
            }
        }
    }

    /// CI の aarch64 のランナーはどれも PMULL を持つので、畳み込みの経路を必ず通す。
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn aarch64_uses_pmull() {
        assert_eq!(detect().0, Kind::Pmull);
    }

    #[test]
    fn split_updates() {
        let buf = data(10_000);
        let imp = detect();
        let whole = update(imp, 0, &buf);
        let part = update(imp, update(imp, 0, &buf[..3333]), &buf[3333..]);
        assert_eq!(whole, part);
    }
}
