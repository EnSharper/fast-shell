//! 環境に依存する処理 (マウントの一覧・ファイルシステムの使用量・`stat` 等)。
//!
//! パスはすべてバイト列で扱う (Unix ではそのまま、Windows では UTF-8)。

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows::*;

/// `stat` の結果のうち df が使うもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    /// 装置番号 (`st_dev`)。
    pub dev: u64,
    /// i ノード番号 (`st_ino`)。
    pub ino: u64,
    /// ディレクトリか。
    pub is_dir: bool,
    /// ブロック型・キャラクタ型の装置ファイルか。
    pub is_device: bool,
}

/// ファイルシステムの使用量 (gnulib の `struct fs_usage`)。値が不明なら `u64::MAX`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FsUsage {
    /// ブロックの大きさ (バイト)。
    pub blocksize: u64,
    /// 全体のブロック数。
    pub blocks: u64,
    /// 空きブロック数 (特権ユーザー向けを含む)。
    pub bfree: u64,
    /// 一般ユーザーが使える空きブロック数 (負なら 2 の補数)。
    pub bavail: u64,
    /// `bavail` が負か。
    pub bavail_top_bit_set: bool,
    /// i ノードの総数。
    pub files: u64,
    /// 空き i ノード数。
    pub ffree: u64,
}

/// `PROPAGATE_ALL_ONES`: 型の全ビットが 1 なら (不明の値) `u64::MAX` にする。
#[cfg_attr(
    all(windows, not(test)),
    expect(dead_code, reason = "Windows の使用量は 64 ビットの値で得る")
)]
fn propagate_all_ones(x: u64, bits: u32) -> u64 {
    if bits < 64 && x == (1u64 << bits) - 1 {
        u64::MAX
    } else {
        x
    }
}

/// `PROPAGATE_TOP_BIT`: 最上位ビットが立っていれば負の値とみなして 64 ビットに符号拡張する。
#[cfg_attr(
    all(windows, not(test)),
    expect(dead_code, reason = "Windows の使用量は 64 ビットの値で得る")
)]
fn propagate_top_bit(x: u64, bits: u32) -> (u64, bool) {
    let top = 1u64 << (bits - 1);
    if x & top != 0 {
        (x | !(top - 1), true)
    } else {
        (x, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn propagate() {
        assert_eq!(propagate_all_ones(0xffff_ffff, 32), u64::MAX);
        assert_eq!(propagate_all_ones(5, 32), 5);
        assert_eq!(propagate_all_ones(u64::MAX, 64), u64::MAX);
        assert_eq!(propagate_top_bit(0xffff_fffe, 32), (u64::MAX - 1, true));
        assert_eq!(propagate_top_bit(5, 64), (5, false));
        assert_eq!(propagate_top_bit(u64::MAX, 64), (u64::MAX, true));
    }
}
