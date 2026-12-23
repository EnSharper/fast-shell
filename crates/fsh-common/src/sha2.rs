//! SHA-2 (FIPS 180-4) の SHA-224・SHA-256・SHA-384・SHA-512。
//!
//! `cksum -a sha224` などと `sha224sum`・`sha256sum`・`sha384sum`・`sha512sum` で使う。
//!
//! ```
//! use fsh_common::sha2::Sha256;
//!
//! let mut h = Sha256::new();
//! h.update(b"a");
//! h.update(b"bc");
//! assert_eq!(h.finalize(), Sha256::digest(b"abc"));
//! ```
//!
//! 状態・バッファ・パディングはここで持ち、圧縮関数 (ブロックの処理) は CPU に合わせて次から選ぶ
//! (選ぶのは状態を作るとき。実行時に CPU の機能を判定する)。
//!
//! - x86_64 の SHA-512・SHA-384: AVX2・BMI1・BMI2 があれば自前の版 (`sha2/x86_64.rs`)。ラウンドを `asm!` で書き、
//!   メッセージのスケジュールは AVX-512VL があればそれを、無ければ AVX2 を使う。圧縮関数の速さは、GNU が使う
//!   OpenSSL のアセンブリ実装の 1.03〜1.06 倍 (AVX-512VL) と 1.01〜1.03 倍 (AVX2)。RustCrypto の `sha2` (0.10) の
//!   AVX2 版は 0.80〜0.85 倍にとどまる (同じ実行の中で交互に計測した値。`crates/cksum/README.md` を参照)。
//! - aarch64: SHA-256・SHA-224 は SHA2 拡張、SHA-512・SHA-384 は SHA3 拡張 (FEAT_SHA512) の命令を使う版
//!   (`sha2/aarch64.rs`)。`sha2` 0.10 は `asm` feature が無いと aarch64 でソフトウェア実装になり、
//!   `asm` feature は C コンパイラでアセンブリをビルドする (他のターゲットからの `cargo check` が通らない) ため、
//!   自前で用意する。
//! - それ以外 (x86・x86_64 の SHA-256・SHA-224 を含む): `sha2` の `compress256`・`compress512`。
//!   x86・x86_64 の SHA-256 は `sha2` が SHA-NI を判定して使い、OpenSSL と同じ速さになる。

#[cfg(target_arch = "aarch64")]
mod aarch64;
#[cfg(target_arch = "x86_64")]
mod x86_64;

use ::sha2::digest::generic_array::GenericArray;
use ::sha2::digest::typenum::{U128, U64};

/// SHA-256 の各ラウンドの定数。
#[cfg_attr(
    not(target_arch = "aarch64"),
    expect(dead_code, reason = "aarch64 の版だけが使う")
)]
const K256: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// SHA-512 の各ラウンドの定数。
#[cfg_attr(
    not(any(target_arch = "x86_64", target_arch = "aarch64")),
    expect(dead_code, reason = "x86_64・aarch64 の版だけが使う")
)]
const K512: [u64; 80] = [
    0x428a_2f98_d728_ae22,
    0x7137_4491_23ef_65cd,
    0xb5c0_fbcf_ec4d_3b2f,
    0xe9b5_dba5_8189_dbbc,
    0x3956_c25b_f348_b538,
    0x59f1_11f1_b605_d019,
    0x923f_82a4_af19_4f9b,
    0xab1c_5ed5_da6d_8118,
    0xd807_aa98_a303_0242,
    0x1283_5b01_4570_6fbe,
    0x2431_85be_4ee4_b28c,
    0x550c_7dc3_d5ff_b4e2,
    0x72be_5d74_f27b_896f,
    0x80de_b1fe_3b16_96b1,
    0x9bdc_06a7_25c7_1235,
    0xc19b_f174_cf69_2694,
    0xe49b_69c1_9ef1_4ad2,
    0xefbe_4786_384f_25e3,
    0x0fc1_9dc6_8b8c_d5b5,
    0x240c_a1cc_77ac_9c65,
    0x2de9_2c6f_592b_0275,
    0x4a74_84aa_6ea6_e483,
    0x5cb0_a9dc_bd41_fbd4,
    0x76f9_88da_8311_53b5,
    0x983e_5152_ee66_dfab,
    0xa831_c66d_2db4_3210,
    0xb003_27c8_98fb_213f,
    0xbf59_7fc7_beef_0ee4,
    0xc6e0_0bf3_3da8_8fc2,
    0xd5a7_9147_930a_a725,
    0x06ca_6351_e003_826f,
    0x1429_2967_0a0e_6e70,
    0x27b7_0a85_46d2_2ffc,
    0x2e1b_2138_5c26_c926,
    0x4d2c_6dfc_5ac4_2aed,
    0x5338_0d13_9d95_b3df,
    0x650a_7354_8baf_63de,
    0x766a_0abb_3c77_b2a8,
    0x81c2_c92e_47ed_aee6,
    0x9272_2c85_1482_353b,
    0xa2bf_e8a1_4cf1_0364,
    0xa81a_664b_bc42_3001,
    0xc24b_8b70_d0f8_9791,
    0xc76c_51a3_0654_be30,
    0xd192_e819_d6ef_5218,
    0xd699_0624_5565_a910,
    0xf40e_3585_5771_202a,
    0x106a_a070_32bb_d1b8,
    0x19a4_c116_b8d2_d0c8,
    0x1e37_6c08_5141_ab53,
    0x2748_774c_df8e_eb99,
    0x34b0_bcb5_e19b_48a8,
    0x391c_0cb3_c5c9_5a63,
    0x4ed8_aa4a_e341_8acb,
    0x5b9c_ca4f_7763_e373,
    0x682e_6ff3_d6b2_b8a3,
    0x748f_82ee_5def_b2fc,
    0x78a5_636f_4317_2f60,
    0x84c8_7814_a1f0_ab72,
    0x8cc7_0208_1a64_39ec,
    0x90be_fffa_2363_1e28,
    0xa450_6ceb_de82_bde9,
    0xbef9_a3f7_b2c6_7915,
    0xc671_78f2_e372_532b,
    0xca27_3ece_ea26_619c,
    0xd186_b8c7_21c0_c207,
    0xeada_7dd6_cde0_eb1e,
    0xf57d_4f7f_ee6e_d178,
    0x06f0_67aa_7217_6fba,
    0x0a63_7dc5_a2c8_98a6,
    0x113f_9804_bef9_0dae,
    0x1b71_0b35_131c_471b,
    0x28db_77f5_2304_7d84,
    0x32ca_ab7b_40c7_2493,
    0x3c9e_be0a_15c9_bebc,
    0x431d_67c4_9c10_0d4c,
    0x4cc5_d4be_cb3e_42b6,
    0x597f_299c_fc65_7e2a,
    0x5fcb_6fab_3ad6_faec,
    0x6c44_198c_4a47_5817,
];

/// SHA-256 の圧縮関数 (64 バイトのブロックを順に処理する)。
///
/// `unsafe` なのは、CPU の機能を要る版があるため。その版は機能を判定してから選ぶ。
type Compress256 = unsafe fn(&mut [u32; 8], &[[u8; 64]]);
/// SHA-512 の圧縮関数 (128 バイトのブロックを順に処理する)。`unsafe` の理由は [`Compress256`] と同じ。
type Compress512 = unsafe fn(&mut [u64; 8], &[[u8; 128]]);

/// `sha2` クレートの SHA-256 の圧縮関数 (どの CPU でも使える。x86・x86_64 では SHA-NI を判定して使う)。
fn portable256(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    // SAFETY: `GenericArray<u8, U64>` は `#[repr(transparent)]` で、中身は 64 個の u8 の並び
    // (大きさ 64・境界 1) なので、`[u8; 64]` と同じ配置になる。要素数も同じ。
    let blocks = unsafe {
        core::slice::from_raw_parts(
            blocks.as_ptr().cast::<GenericArray<u8, U64>>(),
            blocks.len(),
        )
    };
    ::sha2::compress256(state, blocks);
}

/// `sha2` クレートの SHA-512 の圧縮関数 (どの CPU でも使える。x86・x86_64 では AVX2 を判定して使う)。
fn portable512(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
    // SAFETY: `portable256` と同じ (`GenericArray<u8, U128>` は `[u8; 128]` と同じ配置)。
    let blocks = unsafe {
        core::slice::from_raw_parts(
            blocks.as_ptr().cast::<GenericArray<u8, U128>>(),
            blocks.len(),
        )
    };
    ::sha2::compress512(state, blocks);
}

/// この CPU で最も速い SHA-256 の圧縮関数を選ぶ。
fn select256() -> Compress256 {
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("sha2") {
        return aarch64::compress256;
    }
    portable256
}

/// この CPU で最も速い SHA-512 の圧縮関数を選ぶ。
fn select512() -> Compress512 {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2")
        && std::arch::is_x86_feature_detected!("bmi1")
        && std::arch::is_x86_feature_detected!("bmi2")
    {
        // 判定の結果は初回にまとめて調べて保存されるので、機能を増やしても `cpuid` は増えない。
        // AVX-512 の判定は、OS が ZMM などのレジスタを保存するか (XCR0) も含む。
        if std::arch::is_x86_feature_detected!("avx512f")
            && std::arch::is_x86_feature_detected!("avx512vl")
        {
            return x86_64::compress512::<true>;
        }
        return x86_64::compress512::<false>;
    }
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("sha3") {
        return aarch64::compress512;
    }
    portable512
}

/// `data` を `N` バイトのブロックの並びとして見る (端数は呼び出し側で除く)。
fn as_blocks<const N: usize>(data: &[u8]) -> &[[u8; N]] {
    debug_assert_eq!(data.len() % N, 0);
    // SAFETY: `[u8; N]` は大きさ N・境界 1 なので、`data` の先頭から `data.len() / N` 個を
    // 並びとして読める (範囲は `data` の中に収まり、寿命も `data` と同じ)。
    unsafe { core::slice::from_raw_parts(data.as_ptr().cast::<[u8; N]>(), data.len() / N) }
}

/// SHA-256 系と SHA-512 系の状態・バッファ・パディングを作る。
macro_rules! engine {
    (
        $name:ident, word = $word:ty, block = $block:literal, total = $total:ty,
        compress = $compress:ty, select = $select:path
    ) => {
        #[derive(Clone, Debug)]
        struct $name {
            state: [$word; 8],
            buf: [u8; $block],
            buf_len: usize,
            /// これまでに処理したバイト数。
            total: $total,
            compress: $compress,
        }

        impl $name {
            fn new(iv: [$word; 8]) -> Self {
                Self::with_compress(iv, $select())
            }

            fn with_compress(iv: [$word; 8], compress: $compress) -> Self {
                $name {
                    state: iv,
                    buf: [0; $block],
                    buf_len: 0,
                    total: 0,
                    compress,
                }
            }

            fn blocks(&mut self, data: &[u8]) {
                if !data.is_empty() {
                    // SAFETY: `compress` は `$select` が CPU の機能を判定して選んだもの
                    // (テストでは判定した上で渡したもの) なので、この CPU で実行できる。
                    unsafe { (self.compress)(&mut self.state, as_blocks::<$block>(data)) };
                }
            }

            fn update(&mut self, mut data: &[u8]) {
                self.total = self.total.wrapping_add(data.len() as $total);
                if self.buf_len > 0 {
                    let n = ($block - self.buf_len).min(data.len());
                    self.buf[self.buf_len..self.buf_len + n].copy_from_slice(&data[..n]);
                    self.buf_len += n;
                    data = &data[n..];
                    if self.buf_len < $block {
                        return;
                    }
                    let block = self.buf;
                    self.blocks(&block);
                    self.buf_len = 0;
                }
                let full = data.len() / $block * $block;
                self.blocks(&data[..full]);
                let rest = &data[full..];
                self.buf[..rest.len()].copy_from_slice(rest);
                self.buf_len = rest.len();
            }

            /// パディングを足して、最後の状態を返す。
            fn finish(mut self) -> [$word; 8] {
                const LEN: usize = core::mem::size_of::<$total>();
                let bits = self.total.wrapping_mul(8);
                let mut pad = [0u8; 2 * $block];
                pad[0] = 0x80;
                // 0x80 と長さが収まるよう、`$block - LEN` (mod `$block`) バイトまで埋める
                let pad_len = if self.buf_len < $block - LEN {
                    $block - LEN - self.buf_len
                } else {
                    2 * $block - LEN - self.buf_len
                };
                pad[pad_len..pad_len + LEN].copy_from_slice(&bits.to_be_bytes());
                self.update(&pad[..pad_len + LEN]);
                debug_assert_eq!(self.buf_len, 0);
                self.state
            }
        }
    };
}

engine!(
    Engine256,
    word = u32,
    block = 64,
    total = u64,
    compress = Compress256,
    select = select256
);
engine!(
    Engine512,
    word = u64,
    block = 128,
    total = u128,
    compress = Compress512,
    select = select512
);

/// 各アルゴリズムの公開の型を作る。
macro_rules! hasher {
    ($(#[$doc:meta])* $name:ident, $engine:ident, $out:literal, $iv:expr) => {
        $(#[$doc])*
        ///
        /// 複製 (`Clone`) すると、それまでの入力を処理した状態から続けて別々の入力を処理できる。
        #[derive(Clone, Debug)]
        pub struct $name($engine);

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl $name {
            /// 空の入力の状態を作る (この CPU で最も速い圧縮関数を選ぶ)。
            #[must_use]
            pub fn new() -> Self {
                $name($engine::new($iv))
            }

            /// `data` を続けて処理する。分割の仕方によらず、つなげて 1 回で渡した場合と同じ結果になる。
            pub fn update(&mut self, data: &[u8]) {
                self.0.update(data);
            }

            /// パディングを足して、ダイジェストを返す。
            #[must_use]
            pub fn finalize(self) -> [u8; $out] {
                let state = self.0.finish();
                let mut full = [0u8; 64];
                let word = core::mem::size_of_val(&state[0]);
                for (o, s) in full.chunks_exact_mut(word).zip(state) {
                    o.copy_from_slice(&s.to_be_bytes());
                }
                let mut out = [0u8; $out];
                out.copy_from_slice(&full[..$out]);
                out
            }

            /// `data` のダイジェストを返す。
            #[must_use]
            pub fn digest(data: &[u8]) -> [u8; $out] {
                let mut h = Self::new();
                h.update(data);
                h.finalize()
            }

            #[cfg(test)]
            fn with_engine(engine: $engine) -> Self {
                $name(engine)
            }
        }
    };
}

const IV224: [u32; 8] = [
    0xc105_9ed8,
    0x367c_d507,
    0x3070_dd17,
    0xf70e_5939,
    0xffc0_0b31,
    0x6858_1511,
    0x64f9_8fa7,
    0xbefa_4fa4,
];
const IV256: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];
const IV384: [u64; 8] = [
    0xcbbb_9d5d_c105_9ed8,
    0x629a_292a_367c_d507,
    0x9159_015a_3070_dd17,
    0x152f_ecd8_f70e_5939,
    0x6733_2667_ffc0_0b31,
    0x8eb4_4a87_6858_1511,
    0xdb0c_2e0d_64f9_8fa7,
    0x47b5_481d_befa_4fa4,
];
const IV512: [u64; 8] = [
    0x6a09_e667_f3bc_c908,
    0xbb67_ae85_84ca_a73b,
    0x3c6e_f372_fe94_f82b,
    0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1,
    0x9b05_688c_2b3e_6c1f,
    0x1f83_d9ab_fb41_bd6b,
    0x5be0_cd19_137e_2179,
];

// rustfmt の版によって引数の並べ方が変わるため、`{}` で呼ぶ (rustfmt は中身を整形しない)
hasher! {
    /// SHA-224 の計算途中の状態。
    Sha224,
    Engine256,
    28,
    IV224
}
hasher! {
    /// SHA-256 の計算途中の状態。
    Sha256,
    Engine256,
    32,
    IV256
}
hasher! {
    /// SHA-384 の計算途中の状態。
    Sha384,
    Engine512,
    48,
    IV384
}
hasher! {
    /// SHA-512 の計算途中の状態。
    Sha512,
    Engine512,
    64,
    IV512
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 環境変数 `FSH_REQUIRE_SHA2_SIMD` が `1` のとき、
    /// このターゲットに自前の版がある (`has_simd`) のに CPU が対応しておらず、自前の版 (`sha2` への委譲以外) が
    /// 1 つも無ければ失敗させる (CPU が機能を持たないと
    /// 自前の版のテストが黙って省かれるため。CI では自前の版があるはずのターゲットで設定する)。
    ///
    /// x86_64 の AVX-512VL の版は必須にしない (CI のランナーの CPU は一定でない)。無い CPU では AVX2 の版だけで
    /// 条件を満たし、AVX-512VL の版のテストは省かれる。CI はそのことを通知に出す。
    fn checked<F>(algo: &str, has_simd: bool, v: Vec<(&'static str, F)>) -> Vec<(&'static str, F)> {
        let names: Vec<&str> = v.iter().map(|(n, _)| *n).collect();
        if has_simd && std::env::var_os("FSH_REQUIRE_SHA2_SIMD").is_some_and(|x| x == "1") {
            assert!(
                v.len() > 1,
                "FSH_REQUIRE_SHA2_SIMD=1 but no {algo} SIMD backend is available: {names:?}"
            );
        }
        v
    }

    /// この CPU で使える SHA-256 の圧縮関数をすべて返す (選ばれない `sha2` への委譲も含む)。
    #[cfg_attr(
        not(target_arch = "aarch64"),
        expect(unused_mut, reason = "自前の版が無いターゲットでは追加しない")
    )]
    fn backends256() -> Vec<(&'static str, Compress256)> {
        let mut v: Vec<(&'static str, Compress256)> = vec![("portable", portable256)];
        #[cfg(target_arch = "aarch64")]
        if std::arch::is_aarch64_feature_detected!("sha2") {
            v.push(("aarch64-sha2", aarch64::compress256));
        }
        checked("SHA-256", cfg!(target_arch = "aarch64"), v)
    }

    /// この CPU で使える SHA-512 の圧縮関数をすべて返す。
    #[cfg_attr(
        not(any(target_arch = "x86_64", target_arch = "aarch64")),
        expect(unused_mut, reason = "自前の版が無いターゲットでは追加しない")
    )]
    fn backends512() -> Vec<(&'static str, Compress512)> {
        let mut v: Vec<(&'static str, Compress512)> = vec![("portable", portable512)];
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("bmi1")
            && std::arch::is_x86_feature_detected!("bmi2")
        {
            v.push(("x86_64-avx2", x86_64::compress512::<false>));
            if std::arch::is_x86_feature_detected!("avx512f")
                && std::arch::is_x86_feature_detected!("avx512vl")
            {
                v.push(("x86_64-avx512vl", x86_64::compress512::<true>));
            }
        }
        #[cfg(target_arch = "aarch64")]
        if std::arch::is_aarch64_feature_detected!("sha3") {
            v.push(("aarch64-sha3", aarch64::compress512));
        }
        checked(
            "SHA-512",
            cfg!(any(target_arch = "x86_64", target_arch = "aarch64")),
            v,
        )
    }

    fn hex(d: &[u8]) -> String {
        d.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// 各アルゴリズム・各圧縮関数で `data` を `chunk` バイトずつ処理したダイジェスト (16 進)。
    fn all_digests(data: &[u8], chunk: usize) -> Vec<(String, [String; 4])> {
        let mut out = Vec::new();
        for (n256, c256) in backends256() {
            for (n512, c512) in backends512() {
                let mut h224 = Sha224::with_engine(Engine256::with_compress(IV224, c256));
                let mut h256 = Sha256::with_engine(Engine256::with_compress(IV256, c256));
                let mut h384 = Sha384::with_engine(Engine512::with_compress(IV384, c512));
                let mut h512 = Sha512::with_engine(Engine512::with_compress(IV512, c512));
                for c in data.chunks(chunk.max(1)) {
                    h224.update(c);
                    h256.update(c);
                    h384.update(c);
                    h512.update(c);
                }
                out.push((
                    format!("{n256}/{n512}"),
                    [
                        hex(&h224.finalize()),
                        hex(&h256.finalize()),
                        hex(&h384.finalize()),
                        hex(&h512.finalize()),
                    ],
                ));
            }
        }
        out
    }

    /// テストで使う圧縮関数の名前を表示する (`cargo test -- --nocapture` で見える)。
    #[test]
    #[expect(clippy::disallowed_macros, reason = "テストで使う圧縮関数を表示する")]
    fn report_backends() {
        let n256: Vec<&str> = backends256().iter().map(|(n, _)| *n).collect();
        let n512: Vec<&str> = backends512().iter().map(|(n, _)| *n).collect();
        eprintln!("sha2 backends: SHA-256 {n256:?}, SHA-512 {n512:?}");
    }

    /// NIST (FIPS 180-4 の例と CAVP) のテストベクトル。
    #[test]
    fn nist_vectors() {
        let million_a = vec![b'a'; 1_000_000];
        let cases: [(&[u8], [&str; 4]); 5] = [
            (
                b"",
                [
                    "d14a028c2a3a2bc9476102bb288234c415a2b01f828ea62ac5b3e42f",
                    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                    "38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da\
                     274edebfe76f65fbd51ad2f14898b95b",
                    "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce\
                     47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e",
                ],
            ),
            (
                b"abc",
                [
                    "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7",
                    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                    "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed\
                     8086072ba1e7cc2358baeca134c825a7",
                    "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
                     2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
                ],
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                [
                    "75388b16512776cc5dba5da1fd890150b0c6455cb4f58b1952522525",
                    "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
                    "3391fdddfc8dc7393707a65b1b4709397cf8b1d162af05abfe8f450de5f36bc6\
                     b0455a8520bc4e6f5fe95b1fe3c8452b",
                    "204a8fc6dda82f0a0ced7beb8e08a41657c16ef468b228a8279be331a703c335\
                     96fd15c13b1b07f9aa1d3bea57789ca031ad85c7a71dd70354ec631238ca3445",
                ],
            ),
            (
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmno\
                  ijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
                [
                    "c97ca9a559850ce97a04a96def6d99a9e0e0e2ab14e6b8df265fc0b3",
                    "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
                    "09330c33f71147e83d192fc782cd1b4753111b173b3b05d22fa08086e3b0f712\
                     fcc7c71a557e2db966c3e9fa91746039",
                    "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018\
                     501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909",
                ],
            ),
            (
                &million_a,
                [
                    "20794655980c91d8bbb4c1ea97618a4bf03f42581948b2ee4ee7ad67",
                    "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
                    "9d0e1809716474cb086e834e310a4a1ced149e9c00f248527972cec5704c2a5b\
                     07b8b3dc38ecc4ebae97ddd87f3d8985",
                    "e718483d0ce769644e2e42c7bc15b4638e1f98b13b2044285632a803afa973eb\
                     de0ff244877ea60a4cb0432ce577c31beb009c5c2c49aa2e4eadb217ad8cc09b",
                ],
            ),
        ];
        for (input, want) in &cases {
            for chunk in [input.len(), 1, 1000] {
                for (name, got) in all_digests(input, chunk) {
                    assert_eq!(
                        got,
                        want.map(String::from),
                        "{name} len {} chunk {chunk}",
                        input.len()
                    );
                }
            }
            assert_eq!(hex(&Sha224::digest(input)), want[0]);
            assert_eq!(hex(&Sha256::digest(input)), want[1]);
            assert_eq!(hex(&Sha384::digest(input)), want[2]);
            assert_eq!(hex(&Sha512::digest(input)), want[3]);
        }
    }

    /// 長さ・分割の仕方を変えて `sha2` クレートと比べる (パディングの境界と、圧縮関数に渡すブロック数の
    /// 偶奇を含む)。
    #[test]
    fn matches_reference() {
        use ::sha2::Digest;
        let data: Vec<u8> = (0..2000u32).map(|i| (i * 31 + i / 7) as u8).collect();
        for len in (0..=600).chain([1023, 1024, 1025, 2000]) {
            let input = &data[..len];
            let want = [
                hex(&::sha2::Sha224::digest(input)),
                hex(&::sha2::Sha256::digest(input)),
                hex(&::sha2::Sha384::digest(input)),
                hex(&::sha2::Sha512::digest(input)),
            ];
            for split in [0, 1, 55, 56, 64, 111, 112, 128, 129, 256, 384] {
                let split = split.min(len);
                for (n256, c256) in backends256() {
                    let mut h = Engine256::with_compress(IV256, c256);
                    h.update(&input[..split]);
                    h.update(&input[split..]);
                    assert_eq!(
                        hex(&Sha256::with_engine(h).finalize()),
                        want[1],
                        "{n256} len {len} split {split}"
                    );
                }
                for (n512, c512) in backends512() {
                    let mut h = Engine512::with_compress(IV512, c512);
                    h.update(&input[..split]);
                    h.update(&input[split..]);
                    assert_eq!(
                        hex(&Sha512::with_engine(h).finalize()),
                        want[3],
                        "{n512} len {len} split {split}"
                    );
                }
            }
            for chunk in [7, 128, 300] {
                for (name, got) in all_digests(input, chunk) {
                    assert_eq!(got, want, "{name} len {len} chunk {chunk}");
                }
            }
        }
    }

    /// 圧縮関数に一度に渡すブロック数 (1〜9) を変えても、1 ブロックずつ渡した場合と同じ状態になる
    /// (x86_64 の自前の版は 2 ブロックずつ処理し、奇数個の端では 2 つ目を省く)。
    #[test]
    fn block_counts() {
        let data: Vec<u8> = (0..9 * 128u32).map(|i| (i * 131 + 17) as u8).collect();
        for n in 1..=9 {
            let mut want = IV512;
            for block in as_blocks::<128>(&data[..n * 128]) {
                portable512(&mut want, core::slice::from_ref(block));
            }
            for (name, c) in backends512() {
                let mut got = IV512;
                // SAFETY: `backends512` は CPU の機能を判定した上で圧縮関数を返す。
                unsafe { c(&mut got, as_blocks::<128>(&data[..n * 128])) };
                assert_eq!(got, want, "{name} blocks {n}");
            }
        }
        for n in 1..=9 {
            let mut want = IV256;
            for block in as_blocks::<64>(&data[..n * 64]) {
                portable256(&mut want, core::slice::from_ref(block));
            }
            for (name, c) in backends256() {
                let mut got = IV256;
                // SAFETY: `backends256` は CPU の機能を判定した上で圧縮関数を返す。
                unsafe { c(&mut got, as_blocks::<64>(&data[..n * 64])) };
                assert_eq!(got, want, "{name} blocks {n}");
            }
        }
    }

    /// 乱数の状態とブロックで、使える圧縮関数の結果が `sha2` への委譲と一致する (AVX2 版と AVX-512VL 版は
    /// 桁上がりや論理演算の誤りが固定の入力では表れないことがあるため、多くの値で確かめる)。
    #[test]
    fn random_blocks() {
        // SplitMix64 (値の質は問わないので、依存を増やさず固定の種で作る)
        let mut seed = 0x5348_4135_3132_u64;
        let mut next = || {
            seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        };
        for round in 0..2000 {
            let state: [u64; 8] = core::array::from_fn(|_| next());
            // 先頭を 0〜7 バイトずらし、境界に合わない入力も確かめる
            let data: Vec<u8> = (0..(5 * 16 + 1))
                .flat_map(|_| next().to_le_bytes())
                .collect();
            let offset = round % 8;
            let blocks = as_blocks::<128>(&data[offset..offset + (round % 5 + 1) * 128]);
            let mut want = state;
            portable512(&mut want, blocks);
            for (name, c) in backends512() {
                let mut got = state;
                // SAFETY: `backends512` は CPU の機能を判定した上で圧縮関数を返す。
                unsafe { c(&mut got, blocks) };
                assert_eq!(got, want, "{name} round {round}");
            }
        }
    }

    /// 複製した状態から別々の入力を続けても、互いに影響しない。
    #[test]
    fn clone_continues_independently() {
        let mut base = Sha512::new();
        base.update(&[0x5a; 200]);
        for tail in [&b""[..], b"x", &[0u8; 300]] {
            let mut h = base.clone();
            h.update(tail);
            let mut whole = vec![0x5a; 200];
            whole.extend_from_slice(tail);
            assert_eq!(h.finalize(), Sha512::digest(&whole));
        }
        assert_eq!(base.finalize(), Sha512::digest(&[0x5a; 200]));
    }
}
