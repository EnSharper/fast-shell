//! ファイルごとのモードの変更 (Windows)。
//!
//! Windows にはモードのビットが無いため、読み込み専用の属性で近似する (README の「GNU との差異」)。
//! 現在のモードは走査 ([`fsh_common::fts`]) の [`fsh_common::fts::Stat::mode`] (読み込み専用の
//! 属性から近似したもの)。新しいモードに所有者の書き込み (`u+w`) が無ければ読み込み専用にし、
//! あれば外す。走査はシンボリックリンク (とジャンクション) を辿らず、`--preserve-root` の `/` の
//! 判定と、輪の検出は行わない。

use std::ffi::OsStr;
use std::io;

use fsh_common::filemode::S_IWUSR;
use fsh_common::fts::{Entry, Stat};

use crate::EntryOps;

/// `name` を辿って `stat` したモード (`--reference`)。
pub fn stat_mode_follow(name: &OsStr) -> io::Result<u32> {
    std::fs::metadata(name).map(|m| Stat::from(m).mode())
}

impl EntryOps for Entry<'_> {
    /// 属性の読み書きを同じハンドルで行う。名前で読み書きすると、読み (`metadata`) は
    /// シンボリックリンクを辿るのに書き (`SetFileAttributesW`) はリンク自体に効くため、
    /// コマンドラインのリンクの参照先を変えられない。ハンドルは参照先を開く。
    fn chmod(&mut self, mode: u32) -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        // ディレクトリも開けるようにする
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let file = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(self.access_path())?;
        let mut perm = file.metadata()?.permissions();
        perm.set_readonly(mode & S_IWUSR == 0);
        file.set_permissions(perm)
    }

    fn stat_mode(&mut self) -> io::Result<u32> {
        std::fs::metadata(self.access_path()).map(|m| Stat::from(m).mode())
    }
}
