//! ローカルのマウントポイントのデバイスと i-node 番号 (GNU du の `fill_mount_table`)。
//!
//! 輪 (`FTS_DC`) を見つけたとき、輪の中にマウントポイント (バインドマウント) があれば警告しない
//! ために使う。マウントの一覧は gnulib の `read_file_system_list`
//! ([`fsh_common::mountlist::read_file_system_list`]) から読み、リモートとダミーの
//! ファイルシステムを除いて各マウントポイントを `stat` する (失敗は無視する)。

use std::collections::HashSet;

use fsh_common::fts::DevIno;

/// ローカルで、ダミーでないファイルシステムのマウントポイントのデバイスと i-node 番号の集まり。
/// 一覧を読めなければ空 (GNU と同じく誤りは表示しない)。
#[cfg(unix)]
pub fn mount_points() -> HashSet<DevIno> {
    use std::os::unix::fs::MetadataExt;
    let mut set = HashSet::new();
    let list = fsh_common::mountlist::read_file_system_list(&mut None).unwrap_or_default();
    for me in list {
        if me.remote || me.dummy {
            continue;
        }
        if let Ok(m) = std::fs::metadata(fsh_common::osstr::from_bytes(&me.mountdir)) {
            set.insert(DevIno {
                dev: m.dev(),
                ino: m.ino(),
            });
        }
    }
    set
}

/// Windows ではデバイス・i-node 番号が無いため空。
#[cfg(not(unix))]
pub fn mount_points() -> HashSet<DevIno> {
    HashSet::new()
}
