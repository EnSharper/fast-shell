//! アルゴリズムの一覧と、ストリームのダイジェスト計算。

use digest::{Digest, Update, VariableOutput};
use fsh_common::{md5, sha2, sum};
// `sha1` は 0.11 系の `digest` のトレイトを実装する (`digest` は 0.10 系で、`blake2`・`sm3` に使う)
use sha1::Digest as _;

use crate::crc;

/// `-a` で選ぶアルゴリズム (GNU の `enum Algorithm` と同じ並び)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Algo {
    Bsd,
    Sysv,
    Crc,
    Md5,
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
    Blake2b,
    Sm3,
}

/// `-a` の引数 (GNU の `algorithm_args`)。
pub const ALGORITHM_ARGS: [(&str, Algo); 11] = [
    ("bsd", Algo::Bsd),
    ("sysv", Algo::Sysv),
    ("crc", Algo::Crc),
    ("md5", Algo::Md5),
    ("sha1", Algo::Sha1),
    ("sha224", Algo::Sha224),
    ("sha256", Algo::Sha256),
    ("sha384", Algo::Sha384),
    ("sha512", Algo::Sha512),
    ("blake2b", Algo::Blake2b),
    ("sm3", Algo::Sm3),
];

/// BSD 形式の行の先頭に付ける名前 (GNU の `algorithm_tags`)。
pub const ALGORITHM_TAGS: [(&str, Algo); 11] = [
    ("BSD", Algo::Bsd),
    ("SYSV", Algo::Sysv),
    ("CRC", Algo::Crc),
    ("MD5", Algo::Md5),
    ("SHA1", Algo::Sha1),
    ("SHA224", Algo::Sha224),
    ("SHA256", Algo::Sha256),
    ("SHA384", Algo::Sha384),
    ("SHA512", Algo::Sha512),
    ("BLAKE2b", Algo::Blake2b),
    ("SM3", Algo::Sm3),
];

/// BLAKE2b のダイジェストの最大ビット数。
pub const BLAKE2B_MAX_BITS: u64 = 512;

impl Algo {
    /// 既定のダイジェストのビット数 (GNU の `algorithm_bits`)。
    pub fn bits(self) -> u64 {
        match self {
            Algo::Bsd | Algo::Sysv => 16,
            Algo::Crc => 32,
            Algo::Md5 => 128,
            Algo::Sha1 => 160,
            Algo::Sha224 => 224,
            Algo::Sha256 | Algo::Sm3 => 256,
            Algo::Sha384 => 384,
            Algo::Sha512 | Algo::Blake2b => 512,
        }
    }

    /// BSD 形式の名前 (`SHA256` 等)。
    pub fn tag(self) -> &'static str {
        ALGORITHM_TAGS[self as usize].0
    }
}

/// 計算途中の状態。
#[derive(Clone)]
pub enum Hasher {
    Bsd(u16),
    Sysv(u32),
    Crc(crc::Impl, u32),
    Md5(Box<md5::Md5>),
    Sha1(sha1::Sha1),
    Sha224(sha2::Sha224),
    Sha256(sha2::Sha256),
    Sha384(sha2::Sha384),
    Sha512(sha2::Sha512),
    Blake2b(blake2::Blake2bVar),
    Sm3(sm3::Sm3),
}

/// 計算結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    /// `bsd`・`sysv` のチェックサム。
    Sum16(u16),
    /// `crc` のチェックサム。
    Crc(u32),
    /// その他のダイジェスト (バイト列)。
    Digest(Vec<u8>),
}

impl Hasher {
    /// `digest_bits` は BLAKE2b の出力のビット数 (8 の倍数、8〜512)。他では使わない。
    pub fn new(algo: Algo, digest_bits: u64) -> Hasher {
        match algo {
            Algo::Bsd => Hasher::Bsd(0),
            Algo::Sysv => Hasher::Sysv(0),
            Algo::Crc => Hasher::Crc(crc::detect(), 0),
            Algo::Md5 => Hasher::Md5(Box::default()),
            Algo::Sha1 => Hasher::Sha1(sha1::Sha1::new()),
            Algo::Sha224 => Hasher::Sha224(sha2::Sha224::new()),
            Algo::Sha256 => Hasher::Sha256(sha2::Sha256::new()),
            Algo::Sha384 => Hasher::Sha384(sha2::Sha384::new()),
            Algo::Sha512 => Hasher::Sha512(sha2::Sha512::new()),
            Algo::Blake2b => {
                let len = usize::try_from(digest_bits / 8).unwrap_or(64).clamp(1, 64);
                // 長さは 1〜64 に収めているので失敗しない
                Hasher::Blake2b(
                    blake2::Blake2bVar::new(len).expect("BLAKE2b output length is in 1..=64"),
                )
            }
            Algo::Sm3 => Hasher::Sm3(sm3::Sm3::new()),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Bsd(c) => *c = sum::bsd_update(*c, data),
            Hasher::Sysv(s) => *s = sum::sysv_update(*s, data),
            Hasher::Crc(imp, c) => *c = crc::update(*imp, *c, data),
            Hasher::Md5(h) => h.update(data),
            Hasher::Sha1(h) => h.update(data),
            Hasher::Sha224(h) => h.update(data),
            Hasher::Sha256(h) => h.update(data),
            Hasher::Sha384(h) => h.update(data),
            Hasher::Sha512(h) => h.update(data),
            Hasher::Blake2b(h) => Update::update(h, data),
            Hasher::Sm3(h) => Update::update(h, data),
        }
    }

    /// 結果を返す。`length` は入力のバイト数 (`crc` で使う)。
    pub fn finish(self, length: u64) -> Output {
        match self {
            Hasher::Bsd(c) => Output::Sum16(c),
            Hasher::Sysv(s) => Output::Sum16(sum::sysv_finish(s)),
            Hasher::Crc(_, c) => Output::Crc(crc::finish(c, length)),
            Hasher::Md5(h) => Output::Digest(h.finalize().to_vec()),
            Hasher::Sha1(h) => Output::Digest(h.finalize().to_vec()),
            Hasher::Sha224(h) => Output::Digest(h.finalize().to_vec()),
            Hasher::Sha256(h) => Output::Digest(h.finalize().to_vec()),
            Hasher::Sha384(h) => Output::Digest(h.finalize().to_vec()),
            Hasher::Sha512(h) => Output::Digest(h.finalize().to_vec()),
            Hasher::Blake2b(h) => Output::Digest(h.finalize_boxed().into_vec()),
            Hasher::Sm3(h) => Output::Digest(h.finalize().to_vec()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(algo: Algo, bits: u64, data: &[u8]) -> String {
        let mut h = Hasher::new(algo, bits);
        h.update(data);
        match h.finish(data.len() as u64) {
            Output::Digest(d) => d.iter().map(|b| format!("{b:02x}")).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn digests_of_abc() {
        assert_eq!(
            hex(Algo::Md5, 128, b"abc"),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hex(Algo::Sha1, 160, b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(Algo::Sha256, 256, b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hex(Algo::Blake2b, 8, b"ab"), "0e");
    }

    #[test]
    fn tags_match_order() {
        for (i, (_, a)) in ALGORITHM_TAGS.iter().enumerate() {
            assert_eq!(*a as usize, i);
            assert_eq!(ALGORITHM_ARGS[i].1, *a);
        }
        assert_eq!(Algo::Blake2b.tag(), "BLAKE2b");
    }
}
