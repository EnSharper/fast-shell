//! ディレクトリの木の走査 (gnulib の fts に当たる)。
//!
//! chmod・chown・chgrp・rm・du のように、コマンドラインのファイルとその下の木を GNU と同じ順序・
//! 同じ扱いで訪れる。GNU の `fts_open`・`fts_read`・`fts_set` の組を、訪問ごとに呼ばれる
//! クロージャ ([`walk`]) で表す。
//!
//! # GNU の fts との対応
//!
//! | gnulib | ここ |
//! |---|---|
//! | `fts_open (files, flags, NULL)` と `fts_read` のループ | [`walk`] (`flags` は [`Options`]) |
//! | `FTS_PHYSICAL` / `FTS_COMFOLLOW \| FTS_PHYSICAL` / `FTS_LOGICAL` | [`Follow`] |
//! | `FTS_XDEV` | [`Options::xdev`] |
//! | `FTS_NOSTAT` | [`Options::nostat`] |
//! | `FTS_DP` を受け取る (常に返る) | [`Options::postorder`] (偽なら `FTS_DP` の訪問を省く) |
//! | `FTS_CWDFD`・`FTS_DEFER_STAT`・`FTS_TIGHT_CYCLE_CHECK` | 常に有効 (下記) |
//! | `fts_set (fts, ent, FTS_SKIP)` (と続く `fts_read` で `FTS_DP` を読み捨てる) | [`Action::Skip`] |
//! | `fts_set (fts, ent, FTS_AGAIN)` と続く `fts_read` | [`Entry::restat`] |
//! | `ent->fts_info` | [`Entry::info`] ([`Info`]) |
//! | `ent->fts_path` | [`Entry::path`] |
//! | `fts->fts_cwd_fd`・`ent->fts_accpath` | `Entry::dir_fd`・`Entry::name` (Unix)、`Entry::access_path` (Windows) |
//! | `ent->fts_level` | [`Entry::level`] |
//! | `fstatat (fd, name, 0)`・`fstatat (fd, name, AT_SYMLINK_NOFOLLOW)` | `stat_at`・`lstat_at` (Unix) |
//! | `ent->fts_statp` | [`Entry::stat`] ([`Stat`]) |
//! | `fts->fts_dev` (`FTS_XDEV` の比較に使う、コマンドラインのファイルのデバイス) | [`Entry::root_dev`] |
//! | `fts_read` が `NULL` を返して `errno` が 0 でない (`fts_read failed`) | [`walk`] の `Err` ([`WalkError`]) |
//!
//! # 走査の順序と扱い (Unix)
//!
//! - コマンドラインのファイルは指定の順に処理する。名前の末尾の 2 つ以上の `/` は 1 つにする
//!   ([`trim_trailing_slashes`]。`fts_open` と同じ)。
//! - 各ファイルを `stat` して ([`Follow`] に従ってシンボリックリンクを辿るか決める) 訪問する
//!   (pre-order)。ディレクトリ ([`Info::Dir`]) でクロージャが [`Action::Continue`] を返せば、
//!   開いて中の項目を `readdir` の順に訪れ、最後に post-order の訪問 ([`Info::DirPost`]) をする。
//! - 項目は、親ディレクトリの記述子からの相対名で `fstatat` する (`FTS_CWDFD`)。`stat` は訪問の
//!   直前に行う (`FTS_DEFER_STAT`)。
//! - 1 つのディレクトリから一度に読む項目は 100000 件まで (fts の `FTS_MAX_READDIR_ENTRIES`)。
//!   その区切りの項目を処理し終えてから続きを読む。10000 件を超える区切りは、tmpfs・NFS・CIFS 以外
//!   では i-node 番号の順に並べ替える (gnulib の `dirent_inode_sort_may_be_useful`)。
//! - サブディレクトリは `O_NOFOLLOW` で開く ([`Follow::Logical`] とコマンドラインのファイルを
//!   辿る場合を除く。fts の `fts_opendir` と同じ)。
//! - 深い木でも記述子を使い切らないよう、同時に開いておくディレクトリの数を `RLIMIT_NOFILE` の
//!   4 分の 1 (2〜64) に抑え、開けなければ (`EMFILE`・`ENFILE`) 浅いものを閉じて開き直す。閉じた
//!   祖先へ戻るときは子の記述子から `..` を開き、デバイスと i-node 番号が元と同じか確かめる。
//!   [`Follow::Logical`] でも、シンボリックリンクを辿らずに入ったディレクトリからは `..` で戻る。
//!   シンボリックリンクを辿って入ったディレクトリ (`d_type`、わからなければ `lstat` で調べる) の
//!   `..` は論理的な親ではないため、その親は (`..` が親でなかった場合も) 開いている最も近い祖先
//!   (無ければ作業ディレクトリ) から、閉じた各段を親からの相対名で 1 段ずつ開き直し、各段の
//!   デバイスと i-node 番号を確かめる (表示用の完全な名前は使わないので、`PATH_MAX` を超える
//!   深さでも開き直せる。途中の段は上限の範囲で開いたまま残す)。違えば・開けなければ走査全体を
//!   止めて [`WalkError`] を返す (GNU の `fts_read failed`)。
//! - 輪の検出は、走査中の祖先のディレクトリと同じデバイス・i-node 番号のディレクトリを
//!   [`Info::Cycle`] にする (`FTS_TIGHT_CYCLE_CHECK`・`FTS_LOGICAL` の方法。GNU の fts は
//!   `FTS_PHYSICAL` では遅れて検出する `cycle_check` を使うため、警告するディレクトリが異なりうる)。
//!   比べるのは `stat` (と [`Entry::restat`]) の結果で、`FTS_TIGHT_CYCLE_CHECK` の GNU が行う
//!   「開いた後の `fstat` し直し」(走査で自動マウントが起きた場合に備えるもの) はしない。
//! - 32bit の glibc でも、i-node 番号やサイズが 32bit を超えるファイルで `EOVERFLOW` にならないよう、
//!   `fstatat64`・`readdir64`・`fstatfs64`・`openat64` を使う。
//!
//! # 1 つのディレクトリの訪問の列
//!
//! | 場合 | 訪問 |
//! |---|---|
//! | 通常 | `Dir` → 中の項目 → `DirPost` (`postorder` のときだけ) |
//! | `Dir` で [`Action::Skip`] | `Dir` だけ (GNU では続けて `FTS_DP` が返るが、呼び出し側はいずれも読み捨てる) |
//! | 開けない・1 件も読めずに失敗 | `Dir` → `DirNotRead` (`postorder` に関わらず) |
//! | 読み込みの途中で失敗 | `Dir` → 読めた項目 → `Error` (`postorder` に関わらず。`DirPost` の代わり) |
//! | `xdev` で別のデバイス (コマンドラインのファイルを除く) | `Dir` → `DirPost` (`postorder` のときだけ。中へは進まない) |
//! | 祖先と同じ (輪) | `Cycle` だけ |
//!
//! post-order の訪問 (`DirPost`・`DirNotRead`・`Error`) では、[`Entry::stat`] は pre-order の
//! ときの `stat` の結果を返し (`du` が読めないディレクトリの大きさも数えるのに使う)、名前は
//! 親ディレクトリの記述子からの相対名のまま (`rm` が `unlinkat (AT_REMOVEDIR)` に使う)。
//! post-order の訪問でクロージャが返す [`Action`] は使わない。
//!
//! 祖先ごとの状態 (du の大きさの合計、rm の「中身を消せなかった」印など) は、[`Entry::level`] で
//! 添字付けした配列で持つとよい: `Dir` で (中へ進むなら) 積み、`DirPost`・`DirNotRead`・`Error`
//! で降ろす。[`Action::Skip`] を返したディレクトリと `Cycle`、`xdev` で中へ進まない
//! ディレクトリ (`postorder` なら `DirPost` が続く) に注意する: Skip と Cycle には post-order の
//! 訪問が無いので積まない。
//!
//! # chown・chgrp・rm・du からの使い方
//!
//! - chown・chgrp (`chown_files`): `-H` は [`Follow::CommandLine`]、`-L` は [`Follow::Logical`]、
//!   `-P` (既定) は [`Follow::Physical`]。GNU は `-R` のとき `FTS_D` では `--preserve-root` の確認
//!   だけを行い、所有者は `FTS_DP` で変える (`-R` でなければ `FTS_D` で変える) ので、`postorder` は
//!   `-R` のときだけ真。`-R` でなければ [`Action::Skip`]。`FTS_NS` の
//!   コマンドラインのファイルを 1 度だけ `FTS_AGAIN` で `stat` し直す処理は [`Entry::restat`] で
//!   書く。stat が要らないとき (`FTS_NOSTAT`) は [`Options::nostat`]。
//! - rm: [`Follow::Physical`]・`nostat`・`postorder` を真、`--one-file-system` で `xdev`。
//!   `fts_skip_tree` は [`Action::Skip`]。ディレクトリは `DirPost`・`DirNotRead` の訪問で消す。
//! - du: `nostat`・`postorder` を真、`-x` で `xdev`、`-L`・`-H` は [`Follow`]。`FTS_NSOK` の
//!   項目は [`Entry::restat`] で `stat` する。ハードリンクの重複の検出は呼び出し側で
//!   [`Stat::dev`]・[`Stat::ino`] を使って行う。
//!
//! # 未実装・GNU との違い
//!
//! - `FTS_SEEDOT` (`.`・`..` も返す)・`FTS_NOCHDIR`・`fts_children`・並べ替えの関数 (`compar`) は
//!   無い (coreutils のこれらのコマンドは使わない)。`FTS_DOT` も返さない。
//! - [`Follow::Logical`] でも記述子からの相対名で処理する (GNU は `FTS_LOGICAL` では
//!   `FTS_NOCHDIR` になり、コマンドラインからの完全な名前で `stat`・`open` する。そのため GNU は
//!   `PATH_MAX` を超える深さで `ENAMETOOLONG` になるが、ここではならない)。
//! - `FTS_AGAIN` で `stat` し直したコマンドラインのファイルがディレクトリになった場合、GNU は
//!   輪の検出の表に入れないまま中へ進むが、ここでは [`Entry::restat`] も祖先と比べて
//!   [`Info::Cycle`] を返し、通常のディレクトリと同じく扱う。
//! - Windows: [`Stat`] は `std::fs::Metadata` で、デバイス・i-node 番号が無い (0) ため、
//!   `xdev`・`--preserve-root` の判定は行わない。輪の検出は [`Follow::Logical`] のときだけ、
//!   `std::fs::canonicalize` した名前を祖先と比べて行う (ほかの `Follow` ではシンボリックリンクと
//!   ジャンクションを辿らないので輪にならない)。`nostat` は無視して常に `stat` する。走査の
//!   順序は `std::fs::read_dir` の順で、記述子の数の制限・i-node 順の並べ替えも無い。
//!
//! # プラットフォームごとの API
//!
//! | | Unix | Windows |
//! |---|---|---|
//! | 処理に使う名前 | `Entry::dir_fd`・`Entry::name` (記述子からの相対名) | `Entry::access_path` (完全な名前) |
//! | [`Stat`] の `mode` | `st_mode` | 読み込み専用の属性から近似 (`rw-rw-rw-` 等) |
//! | `dev`・`ino`・`uid`・`gid` | `stat` の値 | 0 |
//! | `nlink` | `st_nlink` | 1 |
//! | `blocks` | `st_blocks` | 大きさを 512 で切り上げた近似 |
//! | 構造体そのもの | `Stat::as_raw` (`RawStat`) | `Stat::metadata` (`std::fs::Metadata`) |
//! | 単独の `stat` | `stat_at`・`lstat_at` | (`std::fs::metadata` を使う) |
//!
//! # 例
//!
//! ```no_run
//! use fsh_common::fts::{self, Action, Follow, Info, Options};
//!
//! // `chmod -R` と同じく、コマンドラインのリンクだけ辿って木を表示する
//! let opts = Options {
//!     follow: Follow::CommandLine,
//!     ..Options::default()
//! };
//! let mut names = Vec::new();
//! let mut ok = true;
//! let result = fts::walk(["dir"], &opts, |ent| {
//!     match ent.info() {
//!         Info::Dir | Info::File => names.push(ent.path().to_vec()),
//!         Info::NoStat(_) | Info::DirNotRead(_) | Info::Error(_) => ok = false,
//!         _ => {}
//!     }
//!     Action::Continue
//! });
//! if let Err(e) = result {
//!     fsh_common::report_error("prog", format!("fts_read failed: {}", e.error));
//! }
//! ```

use std::io;

#[cfg(unix)]
mod unix;
#[cfg(target_os = "linux")]
pub(crate) use unix::stat_fd;
#[cfg(unix)]
pub use unix::{lstat_at, stat_at, walk, Entry, RawStat, Stat};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{walk, Entry, Stat};

/// シンボリックリンクを辿るか (fts の `FTS_PHYSICAL`・`FTS_COMFOLLOW`・`FTS_LOGICAL`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Follow {
    /// 辿らない (`FTS_PHYSICAL`。chown・du の `-P`、rm)。コマンドラインのシンボリックリンクも
    /// リンク自体を訪れる。
    #[default]
    Physical,
    /// コマンドラインのファイルだけ辿る (`FTS_COMFOLLOW | FTS_PHYSICAL`。chmod、chown・du の `-H`)。
    CommandLine,
    /// すべて辿る (`FTS_LOGICAL`。chown・du の `-L`)。参照先の無いリンクは
    /// [`Info::DanglingSymlink`] になる。
    Logical,
}

/// 走査のオプション (`fts_open` のフラグ)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub follow: Follow,
    /// コマンドラインのファイルと別のデバイスのディレクトリの中へ進まない (`FTS_XDEV`)。
    /// そのディレクトリ自体は訪れる (pre-order の後、すぐ post-order)。
    pub xdev: bool,
    /// ディレクトリを post-order でも訪れる ([`Info::DirPost`]。`FTS_DP`)。偽なら省く
    /// (chmod のように `FTS_DP` を読み捨てるコマンド用。chown・chgrp は `-R` のとき真)。エラーの訪問
    /// ([`Info::DirNotRead`]・[`Info::Error`]) はこれに関わらず行う。
    pub postorder: bool,
    /// ディレクトリの中の項目で、`d_type` からディレクトリでないとわかるものは `stat` しない
    /// (`FTS_NOSTAT`。[`Info::NoStatNeeded`] になる)。[`Follow::Logical`] ではシンボリック
    /// リンクも `stat` する。コマンドラインのファイルとディレクトリは常に `stat` する。
    pub nostat: bool,
}

/// クロージャの戻り値 (`fts_set` の指示)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Action {
    /// そのまま続ける (pre-order のディレクトリなら中へ進む)。
    #[default]
    Continue,
    /// ディレクトリの中へ進まない (`FTS_SKIP`)。post-order の訪問もしない。
    Skip,
}

/// 訪問した項目の種類 (fts の `fts_info`)。
#[derive(Debug)]
pub enum Info {
    /// pre-order のディレクトリ (`FTS_D`)。
    Dir,
    /// post-order のディレクトリ (`FTS_DP`。[`Options::postorder`] のときだけ)。
    DirPost,
    /// `stat` できたディレクトリ以外のファイル (`FTS_F`・`FTS_SL`・`FTS_DEFAULT`。種類は
    /// [`Stat::mode`] で区別する)。
    File,
    /// `stat` を省いた (`FTS_NSOK`。[`Options::nostat`] のときだけ)。種類は
    /// [`Entry::file_type`] でわかる。必要なら [`Entry::restat`] で `stat` する。
    NoStatNeeded,
    /// `stat` できなかった (`FTS_NS`)。
    NoStat(io::Error),
    /// ディレクトリを開けなかった・1 件も読めずに失敗した (`FTS_DNR`。post-order の訪問)。
    DirNotRead(io::Error),
    /// ディレクトリの読み込みの途中で失敗した (`FTS_ERR`。読めた項目を訪れた後の post-order の
    /// 訪問)。
    Error(io::Error),
    /// シンボリックリンクの参照先が無い (`FTS_SLNONE`。リンクを辿る場合だけ)。
    /// [`Entry::stat`] はリンク自体の `stat` の結果。
    DanglingSymlink,
    /// 走査中の祖先と同じディレクトリ (`FTS_DC`。バインドマウントや、辿ったシンボリックリンク
    /// による輪)。中へは進まない。
    Cycle,
}

/// 走査を続けられなくなった (GNU で `fts_read` が `NULL` を返し `errno` が 0 でない場合。
/// `fts_read failed`)。
#[derive(Debug)]
pub struct WalkError {
    /// 失敗したときの表示用の名前 (GNU の `fts->fts_path`。du が表示に使う)。
    pub path: Vec<u8>,
    pub error: io::Error,
}

/// デバイスと i-node 番号の組 (gnulib の `struct dev_ino`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DevIno {
    pub dev: u64,
    pub ino: u64,
}

/// `--preserve-root` で比べる `/` のデバイスと i-node 番号 (gnulib の `get_root_dev_ino`)。
///
/// `/` を `stat` できなければそのエラー (GNU は `failed to get attributes of '/'` を表示して
/// 終了する)。Windows ではデバイス・i-node 番号が無いため、`stat` できれば `Ok (None)`
/// (判定しない)。
///
/// # Errors
///
/// `/` の `stat` が失敗した場合。
pub fn root_dev_ino() -> io::Result<Option<DevIno>> {
    let m = std::fs::metadata("/")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // std の metadata は statx・stat64 を使うため、32bit でも EOVERFLOW にならない
        Ok(Some(DevIno {
            dev: m.dev(),
            ino: m.ino(),
        }))
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        Ok(None)
    }
}

/// `--preserve-root` で `/` (と同じディレクトリ) を処理しようとしたときの 2 行の警告
/// (GNU の `ROOT_DEV_INO_WARN`)。呼び出し側はそれぞれを `prog: ` を付けて表示する。
///
/// `path` は表示用の名前 ([`Entry::path`])、`utf8` は引用符を UTF-8 の形にするか。
#[must_use]
pub fn root_dev_ino_warning(path: &[u8], utf8: bool) -> [String; 2] {
    use crate::quote::{shell_quote, Style};
    let first = if path == b"/" {
        format!(
            "it is dangerous to operate recursively on {}",
            shell_quote(path, Style::Always, utf8)
        )
    } else {
        format!(
            "it is dangerous to operate recursively on {} (same as {})",
            shell_quote(path, Style::Always, utf8),
            shell_quote(b"/", Style::Always, utf8)
        )
    };
    [
        first,
        "use --no-preserve-root to override this failsafe".to_owned(),
    ]
}

/// コマンドラインの名前の末尾の 2 つ以上の `/` を 1 つにする (`fts_open` と同じく、`//` は
/// そのまま、`///` は `/` にする)。[`walk`] は各ファイルにこれを適用してから処理する。
#[must_use]
pub fn trim_trailing_slashes(name: &[u8]) -> &[u8] {
    let mut len = name.len();
    if len > 2 && name[len - 1] == b'/' {
        while len > 1 && name[len - 2] == b'/' {
            len -= 1;
        }
    }
    &name[..len]
}

#[cfg(test)]
mod tests;
