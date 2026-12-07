//! 組み込みの既定のデータベース。
//!
//! `src/dircolors.hin` は GNU coreutils 9.4 の `src/dircolors.hin` をそのまま写したもの。
//! ビルド時に `build.rs` が GNU の `dcgen` と同じ規則で変換する (空白の並びを 1 つにし、空の行を
//! 捨てる)。各行は改行で終わり、`dircolors --print-database` の出力と同じ内容になる。

/// 変換済みのデータベース (各行は改行で終わる)。
pub const DATABASE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/dircolors.db"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_lines() {
        assert!(DATABASE.ends_with(b"\n"));
        for line in DATABASE.split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
            assert!(!line.windows(2).any(|w| w == b"  "), "{line:?}");
            assert!(!line.contains(&b'\t') && !line.contains(&b'\r'));
        }
        assert!(DATABASE.starts_with(b"# Configuration file for dircolors,"));
    }
}
