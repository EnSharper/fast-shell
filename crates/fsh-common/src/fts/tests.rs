use super::*;

use std::path::{Path, PathBuf};

/// テスト用の一時ディレクトリ (drop で消す)。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("fsh-common-fts-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        TempDir(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 訪問の記録 (表示用の名前は木の根からの相対名)。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Visit {
    path: String,
    kind: &'static str,
    level: usize,
}

fn kind(info: &Info) -> &'static str {
    match info {
        Info::Dir => "D",
        Info::DirPost => "DP",
        Info::File => "F",
        Info::NoStatNeeded => "NSOK",
        Info::NoStat(_) => "NS",
        Info::DirNotRead(_) => "DNR",
        Info::Error(_) => "ERR",
        Info::DanglingSymlink => "SLNONE",
        Info::Cycle => "DC",
    }
}

/// `root` を走査して訪問を記録する。`skip` に一致する名前のディレクトリへは進まない。
fn record(root: &Path, opts: &Options, skip: &str) -> Vec<Visit> {
    let prefix = format!("{}/", root.parent().unwrap().display()).replace('\\', "/");
    let mut visits = Vec::new();
    walk([root], opts, |ent| {
        let path = String::from_utf8_lossy(ent.path()).replace('\\', "/");
        let path = path.strip_prefix(&prefix).unwrap_or(&path).to_owned();
        let skipped = !skip.is_empty() && path.ends_with(skip);
        visits.push(Visit {
            path,
            kind: kind(ent.info()),
            level: ent.level(),
        });
        if skipped {
            Action::Skip
        } else {
            Action::Continue
        }
    })
    .unwrap();
    visits
}

fn v(path: &str, kind: &'static str, level: usize) -> Visit {
    Visit {
        path: path.to_owned(),
        kind,
        level,
    }
}

/// `t/{a, d/{b, e/{c}}, s/{x}}` を作る。
fn make_tree(base: &Path) -> PathBuf {
    let t = base.join("t");
    std::fs::create_dir_all(t.join("d/e")).unwrap();
    std::fs::create_dir(t.join("s")).unwrap();
    std::fs::write(t.join("a"), "").unwrap();
    std::fs::write(t.join("d/b"), "").unwrap();
    std::fs::write(t.join("d/e/c"), "").unwrap();
    std::fs::write(t.join("s/x"), "").unwrap();
    t
}

/// 訪問の順序の制約を確かめて、名前の順に並べた記録を返す (readdir の順はファイルシステムで
/// 異なるため)。
fn check_order(visits: &[Visit]) -> Vec<Visit> {
    for (i, visit) in visits.iter().enumerate() {
        // 子は親の pre-order の後、post-order の前
        if let Some((parent, _)) = visit.path.rsplit_once('/') {
            let pre = visits
                .iter()
                .position(|x| x.path == parent && x.kind == "D");
            assert!(pre.is_some_and(|p| p < i), "{visit:?} の親の D が先に無い");
            if let Some(post) = visits
                .iter()
                .position(|x| x.path == parent && x.kind == "DP")
            {
                assert!(i < post, "{visit:?} が親の DP より後");
            }
        }
    }
    let mut sorted = visits.to_vec();
    sorted.sort_by(|a, b| (&a.path, a.kind).cmp(&(&b.path, b.kind)));
    sorted
}

#[test]
fn trims_trailing_slashes() {
    assert_eq!(trim_trailing_slashes(b"d///"), b"d/");
    assert_eq!(trim_trailing_slashes(b"d/"), b"d/");
    assert_eq!(trim_trailing_slashes(b"//"), b"//");
    assert_eq!(trim_trailing_slashes(b"///"), b"/");
    assert_eq!(trim_trailing_slashes(b""), b"");
}

#[test]
fn root_warning() {
    assert_eq!(
        root_dev_ino_warning(b"/", false),
        [
            "it is dangerous to operate recursively on '/'",
            "use --no-preserve-root to override this failsafe"
        ]
    );
    assert_eq!(
        root_dev_ino_warning(b"/a/..", false)[0],
        "it is dangerous to operate recursively on '/a/..' (same as '/')"
    );
}

#[test]
fn preorder_and_postorder() {
    let tmp = TempDir::new("order");
    let t = make_tree(tmp.path());
    let opts = Options::default();
    let visits = record(&t, &opts, "/s");
    assert_eq!(visits[0], v("t", "D", 0));
    assert_eq!(
        check_order(&visits),
        [
            v("t", "D", 0),
            v("t/a", "F", 1),
            v("t/d", "D", 1),
            v("t/d/b", "F", 2),
            v("t/d/e", "D", 2),
            v("t/d/e/c", "F", 3),
            v("t/s", "D", 1),
        ]
    );
    let opts = Options {
        postorder: true,
        ..Options::default()
    };
    let visits = record(&t, &opts, "/s");
    assert_eq!(visits.last().unwrap(), &v("t", "DP", 0));
    // 中へ進まなかったディレクトリ (s) は post-order でも訪れない
    assert_eq!(
        check_order(&visits),
        [
            v("t", "D", 0),
            v("t", "DP", 0),
            v("t/a", "F", 1),
            v("t/d", "D", 1),
            v("t/d", "DP", 1),
            v("t/d/b", "F", 2),
            v("t/d/e", "D", 2),
            v("t/d/e", "DP", 2),
            v("t/d/e/c", "F", 3),
            v("t/s", "D", 1),
        ]
    );
}

#[test]
fn missing_root() {
    let tmp = TempDir::new("missing");
    let visits = record(&tmp.path().join("none"), &Options::default(), "");
    assert_eq!(visits, [v("none", "NS", 0)]);
}

#[cfg(unix)]
#[test]
fn trailing_slashes_in_paths() {
    let tmp = TempDir::new("slash");
    let t = make_tree(tmp.path());
    let root = format!("{}///", t.display());
    let mut paths = Vec::new();
    walk([&root], &Options::default(), |ent| {
        paths.push(String::from_utf8_lossy(ent.path()).into_owned());
        Action::Skip
    })
    .unwrap();
    assert_eq!(paths, [format!("{}/", t.display())]);
    let mut children = Vec::new();
    walk([&root], &Options::default(), |ent| {
        if ent.level() == 1 {
            children.push(String::from_utf8_lossy(ent.path()).into_owned());
            return Action::Skip;
        }
        Action::Continue
    })
    .unwrap();
    // 末尾の `/` は 1 つだけ残し、子は `t/a` の形 (`t//a` にしない)
    assert!(children.contains(&format!("{}/a", t.display())));
}

#[cfg(unix)]
#[test]
fn symlinks_and_follow_modes() {
    let tmp = TempDir::new("follow");
    let t = make_tree(tmp.path());
    std::os::unix::fs::symlink("d", t.join("ld")).unwrap();
    std::os::unix::fs::symlink("none", t.join("dangling")).unwrap();
    let link = tmp.path().join("lt");
    std::os::unix::fs::symlink("t", &link).unwrap();

    // Physical: コマンドラインのリンクも辿らない
    let visits = record(&link, &Options::default(), "");
    assert_eq!(visits, [v("lt", "F", 0)]);

    // CommandLine: コマンドラインのリンクだけ辿る
    let opts = Options {
        follow: Follow::CommandLine,
        ..Options::default()
    };
    let visits = check_order(&record(&link, &opts, ""));
    assert!(visits.contains(&v("lt/ld", "F", 1)), "{visits:?}");
    assert!(visits.contains(&v("lt/dangling", "F", 1)));
    assert!(visits.contains(&v("lt/d/e/c", "F", 3)));

    // Logical: すべて辿る。参照先の無いリンクは SLNONE
    let opts = Options {
        follow: Follow::Logical,
        ..Options::default()
    };
    let visits = check_order(&record(&link, &opts, ""));
    assert!(visits.contains(&v("lt/ld", "D", 1)));
    assert!(visits.contains(&v("lt/ld/e/c", "F", 3)));
    assert!(visits.contains(&v("lt/dangling", "SLNONE", 1)));

    // コマンドラインの参照先の無いリンク
    let opts = Options {
        follow: Follow::CommandLine,
        ..Options::default()
    };
    let visits = record(&t.join("dangling"), &opts, "");
    assert_eq!(visits, [v("dangling", "SLNONE", 0)]);
}

#[cfg(unix)]
#[test]
fn logical_cycle() {
    let tmp = TempDir::new("cycle");
    let t = make_tree(tmp.path());
    // t/d/up -> .. (t)
    std::os::unix::fs::symlink("..", t.join("d/up")).unwrap();
    let opts = Options {
        follow: Follow::Logical,
        postorder: true,
        ..Options::default()
    };
    let visits = check_order(&record(&t, &opts, ""));
    assert!(visits.contains(&v("t/d/up", "DC", 2)), "{visits:?}");
    // 輪のディレクトリの中へは進まない
    assert!(!visits.iter().any(|x| x.path.starts_with("t/d/up/")));
}

#[cfg(unix)]
#[test]
fn nostat_and_restat() {
    let tmp = TempDir::new("nostat");
    let t = make_tree(tmp.path());
    std::os::unix::fs::symlink("a", t.join("l")).unwrap();
    let opts = Options {
        nostat: true,
        ..Options::default()
    };
    let mut seen = Vec::new();
    walk([&t], &opts, |ent| {
        let name = String::from_utf8_lossy(ent.name().to_bytes()).into_owned();
        let before = kind(ent.info());
        let ty = ent.file_type();
        if matches!(ent.info(), Info::NoStatNeeded) {
            ent.restat();
        }
        seen.push((name, before, ty, kind(ent.info()), ent.stat().is_some()));
        Action::Continue
    })
    .unwrap();
    let find = |n: &str| seen.iter().find(|s| s.0 == n).unwrap().clone();
    // ディレクトリは常に stat する
    let d = find("d");
    assert_eq!((d.1, d.2), ("D", Some(crate::filemode::S_IFDIR)));
    // d_type がわかるファイルシステムでは stat を省き、restat で stat する
    let a = find("a");
    if a.1 == "NSOK" {
        assert_eq!(a.2, Some(crate::filemode::S_IFREG));
        let l = find("l");
        assert_eq!((l.1, l.2), ("NSOK", Some(crate::filemode::S_IFLNK)));
    }
    assert_eq!((a.3, a.4), ("F", true));
}

#[cfg(unix)]
#[test]
fn entry_names_are_relative_to_dir_fd() {
    let tmp = TempDir::new("relative");
    let t = make_tree(tmp.path());
    let opts = Options {
        postorder: true,
        ..Options::default()
    };
    let mut checked = 0;
    walk([&t], &opts, |ent| {
        // 記述子からの相対名で stat でき、post-order でも (親の記述子から) 同じものを指す
        let st = lstat_at(ent.dir_fd(), ent.name()).unwrap();
        assert_eq!(st.dev_ino(), ent.stat().unwrap().dev_ino());
        if ent.level() == 0 {
            assert_eq!(ent.dir_fd(), libc::AT_FDCWD);
        }
        checked += 1;
        Action::Continue
    })
    .unwrap();
    assert_eq!(checked, 12);
}

#[cfg(unix)]
#[test]
fn xdev_root_dev() {
    let tmp = TempDir::new("xdev");
    let t = make_tree(tmp.path());
    let opts = Options {
        xdev: true,
        postorder: true,
        ..Options::default()
    };
    let root_dev = std::os::unix::fs::MetadataExt::dev(&std::fs::metadata(&t).unwrap());
    let mut n = 0;
    walk([&t], &opts, |ent| {
        assert_eq!(ent.root_dev(), root_dev);
        n += 1;
        Action::Continue
    })
    .unwrap();
    // 同じデバイスの中はすべて訪れる
    assert_eq!(n, 12);
}

/// `base/deep` の下に、`name_len` 文字の名前のディレクトリを `depth` 段作る (各段にファイル `f`)。
/// 名前の合計は `PATH_MAX` を超えうるので、記述子からの相対名で作る。`deep/l` は 1 段目への
/// シンボリックリンク (Logical ではリンクを辿ってもう 1 度同じ鎖を訪れる)。
#[cfg(unix)]
fn make_deep(base: &Path, depth: usize, name_len: usize) -> PathBuf {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let root = base.join("deep");
    std::fs::create_dir(&root).unwrap();
    let name = std::ffi::CString::new("d".repeat(name_len)).unwrap();
    std::os::unix::fs::symlink("d".repeat(name_len), root.join("l")).unwrap();
    let open = |dirfd: libc::c_int, name: &std::ffi::CStr| {
        // SAFETY: name は NUL で終わる有効な文字列。
        let fd = unsafe { libc::openat(dirfd, name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY) };
        assert!(fd >= 0, "{}", io::Error::last_os_error());
        // SAFETY: fd は直前に開いた有効な記述子で、ほかに所有者はいない。
        unsafe { OwnedFd::from_raw_fd(fd) }
    };
    let croot = std::ffi::CString::new(root.as_os_str().to_str().unwrap()).unwrap();
    let mut fd = open(libc::AT_FDCWD, &croot);
    for _ in 0..depth {
        // SAFETY: name は NUL で終わる有効な文字列。
        assert_eq!(
            unsafe { libc::mkdirat(fd.as_raw_fd(), name.as_ptr(), 0o755) },
            0
        );
        // SAFETY: 同上。
        let f = unsafe {
            libc::openat(
                fd.as_raw_fd(),
                c"f".as_ptr(),
                libc::O_CREAT | libc::O_WRONLY,
                0o644,
            )
        };
        assert!(f >= 0);
        // SAFETY: f は直前に開いた記述子。
        unsafe { libc::close(f) };
        fd = open(fd.as_raw_fd(), &name);
    }
    root
}

/// テストの間だけ、開いておくディレクトリの数の上限を `n` にする。
#[cfg(unix)]
struct MaxOpen;

#[cfg(unix)]
impl MaxOpen {
    fn set(n: usize) -> MaxOpen {
        unix::TEST_MAX_OPEN.with(|c| c.set(Some(n)));
        MaxOpen
    }
}

#[cfg(unix)]
impl Drop for MaxOpen {
    fn drop(&mut self) {
        unix::TEST_MAX_OPEN.with(|c| c.set(None));
    }
}

/// 記述子を閉じて開き直す深い木を post-order 付きで走査し、post-order の訪問の
/// (記述子, 相対名) が pre-order と同じディレクトリを指すことを確かめる。訪れた
/// (ディレクトリ, post-order の訪問) の数を返す。
#[cfg(unix)]
fn walk_deep(root: &Path, follow: Follow) -> (usize, usize) {
    let _guard = MaxOpen::set(2);
    let opts = Options {
        follow,
        postorder: true,
        ..Options::default()
    };
    let mut stack: Vec<DevIno> = Vec::new();
    let (mut dirs, mut posts) = (0, 0);
    walk([root], &opts, |ent| {
        match ent.info() {
            Info::Dir => {
                dirs += 1;
                stack.truncate(ent.level());
                stack.push(ent.stat().unwrap().dev_ino());
            }
            Info::DirPost => {
                posts += 1;
                let st = if follow == Follow::Logical {
                    stat_at(ent.dir_fd(), ent.name())
                } else {
                    lstat_at(ent.dir_fd(), ent.name())
                }
                .unwrap();
                assert_eq!(st.dev_ino(), stack[ent.level()]);
                assert_eq!(ent.stat().unwrap().dev_ino(), stack[ent.level()]);
                stack.truncate(ent.level());
            }
            Info::File => {}
            other => panic!("{other:?}: {}", String::from_utf8_lossy(ent.path())),
        }
        Action::Continue
    })
    .unwrap();
    (dirs, posts)
}

#[cfg(unix)]
#[test]
fn reopens_closed_ancestors_with_postorder() {
    let tmp = TempDir::new("deep");
    // 100 文字 × 100 段 (表示用の名前は PATH_MAX を超える)
    let root = make_deep(tmp.path(), 100, 100);
    assert_eq!(walk_deep(&root, Follow::Physical), (101, 101));
    assert_eq!(walk_deep(&root, Follow::CommandLine), (101, 101));
    // Logical ではリンク `l` からも同じ鎖を訪れる
    assert_eq!(walk_deep(&root, Follow::Logical), (201, 201));
}

#[cfg(unix)]
#[test]
fn logical_reopen_beyond_path_max() {
    let tmp = TempDir::new("longname");
    // 200 文字 × 40 段 (8000 バイトを超える)
    let root = make_deep(tmp.path(), 40, 200);
    assert_eq!(walk_deep(&root, Follow::Logical), (81, 81));
}

#[cfg(unix)]
#[test]
fn restat_detects_cycles() {
    let tmp = TempDir::new("restat-cycle");
    let t = make_tree(tmp.path());
    std::os::unix::fs::symlink("..", t.join("d/up")).unwrap();
    let opts = Options {
        follow: Follow::Logical,
        ..Options::default()
    };
    let mut visits = Vec::new();
    walk([&t], &opts, |ent| {
        // stat し直しても輪は輪のまま (中へ進んで祖先の記録を壊さない)
        ent.restat();
        visits.push((
            String::from_utf8_lossy(ent.path()).into_owned(),
            kind(ent.info()),
        ));
        Action::Continue
    })
    .unwrap();
    let up = format!("{}/d/up", t.display());
    assert!(visits.contains(&(up.clone(), "DC")), "{visits:?}");
    assert!(!visits.iter().any(|(p, _)| p.starts_with(&format!("{up}/"))));
}

/// `base/other` に `c` の鎖を `depth` 段作り、`base/root/l` をその 1 段目へのリンク
/// (`../other/c`) にする。`root/l` の `..` は `other` で、root ではない。
#[cfg(unix)]
fn make_linked_chain(base: &Path, depth: usize) -> PathBuf {
    let mut d = base.join("other");
    for _ in 0..depth {
        d.push("c");
    }
    std::fs::create_dir_all(&d).unwrap();
    let root = base.join("root");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("f"), "").unwrap();
    std::os::unix::fs::symlink("../other/c", root.join("l")).unwrap();
    root
}

#[cfg(unix)]
#[test]
fn logical_reopens_with_dotdot_except_through_links() {
    let tmp = TempDir::new("linked");
    let root = make_linked_chain(tmp.path(), 100);
    unix::TEST_REOPEN.with(|c| c.set(unix::ReopenCounts::default()));
    assert_eq!(walk_deep(&root, Follow::Logical), (101, 101));
    let counts = unix::TEST_REOPEN.with(std::cell::Cell::get);
    // リンクを辿らずに入った段は `..` で開き直し、`..` が親でないことは無い。開いておく数の
    // 上限が 2 なので、潜る間に浅い段から閉じ、戻るときは浅い数段を除くほぼすべての段 (100 段の
    // うち 90 以上) で親を開き直す
    assert!(counts.dotdot >= 90, "{counts:?}");
    assert_eq!(counts.fallback, 0, "{counts:?}");
    // リンク経由の段 (root/l) の親 (root) だけを名前で開き直す
    assert!(counts.by_name <= 1, "{counts:?}");

    // リンクを含まない深い木では、名前で開き直さない
    let deep = make_deep(&tmp.path().join("other"), 100, 10);
    std::fs::remove_file(deep.join("l")).unwrap();
    unix::TEST_REOPEN.with(|c| c.set(unix::ReopenCounts::default()));
    assert_eq!(walk_deep(&deep, Follow::Logical), (101, 101));
    let counts = unix::TEST_REOPEN.with(std::cell::Cell::get);
    assert_eq!((counts.by_name, counts.fallback), (0, 0), "{counts:?}");
    // 上と同じく、浅い数段を除くほぼすべての段で `..` から開き直す
    assert!(counts.dotdot >= 90, "{counts:?}");
}

/// `base/store/{0..=depth}` を作り、`store/i/l` を `../(i+1)` へのリンクにする (全段がリンクを
/// 辿る鎖)。根は `store/0`。
#[cfg(unix)]
fn make_link_chain(base: &Path, depth: usize) -> PathBuf {
    let store = base.join("store");
    for i in 0..=depth {
        std::fs::create_dir_all(store.join(i.to_string())).unwrap();
        if i < depth {
            std::os::unix::fs::symlink(format!("../{}", i + 1), store.join(format!("{i}/l")))
                .unwrap();
        }
    }
    store.join("0")
}

#[cfg(unix)]
#[test]
fn logical_link_chain_reopens_near_linearly() {
    let tmp = TempDir::new("linkchain");
    let depth = 200;
    let root = make_link_chain(tmp.path(), depth);
    let _guard = MaxOpen::set(4);
    unix::TEST_REOPEN.with(|c| c.set(unix::ReopenCounts::default()));
    let opts = Options {
        follow: Follow::Logical,
        postorder: true,
        ..Options::default()
    };
    let (mut dirs, mut posts) = (0, 0);
    walk([&root], &opts, |ent| {
        match ent.info() {
            Info::Dir => dirs += 1,
            Info::DirPost => posts += 1,
            other => panic!("{other:?}"),
        }
        Action::Continue
    })
    .unwrap();
    assert_eq!((dirs, posts), (depth + 1, depth + 1));
    let counts = unix::TEST_REOPEN.with(std::cell::Cell::get);
    // 全段がリンク経由なので `..` は使わない
    assert_eq!((counts.dotdot, counts.fallback), (0, 0), "{counts:?}");
    // 開き直した途中の段を等間隔に残すので、名前で開く回数は深さの数倍に収まる (上限 4 で
    // 200 段なら 1500 程度。親に近い側だけを残すと 5000 程度、根元に近い側だけだと 20000 程度)
    assert!(counts.by_name <= 10 * depth, "{counts:?}");
}

/// 深い段の祖先のディレクトリを走査の途中で別の親へ移し、閉じた親へ `..` で戻れなくする。
/// 走査の結果と、開き直しの回数を返す。
#[cfg(unix)]
fn walk_with_rename(follow: Follow) -> (Result<(), WalkError>, unix::ReopenCounts) {
    let tmp = TempDir::new(&format!("rename-{follow:?}"));
    let t = tmp.path().join("t");
    let mut deep = t.join("a/b/x");
    for i in 0..20 {
        deep.push(format!("d{i}"));
    }
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("trigger"), "").unwrap();
    std::fs::create_dir(tmp.path().join("elsewhere")).unwrap();
    let (from, to) = (t.join("a/b/x"), tmp.path().join("elsewhere/x"));
    let _guard = MaxOpen::set(2);
    unix::TEST_REOPEN.with(|c| c.set(unix::ReopenCounts::default()));
    let opts = Options {
        follow,
        postorder: true,
        ..Options::default()
    };
    let mut moved = false;
    let r = walk([&t], &opts, |ent| {
        if !moved && ent.path().ends_with(b"/trigger") {
            // x の親 (b) は閉じているので、x から戻るときに開き直す
            std::fs::rename(&from, &to).unwrap();
            moved = true;
        }
        Action::Continue
    });
    assert!(moved);
    (r, unix::TEST_REOPEN.with(std::cell::Cell::get))
}

#[cfg(unix)]
#[test]
fn reopen_after_rename() {
    // Logical: `..` が親でなくなったら名前で開き直して最後まで走査する
    let (r, counts) = walk_with_rename(Follow::Logical);
    assert!(r.is_ok(), "{r:?}");
    assert!(counts.fallback >= 1, "{counts:?}");
    // Physical: GNU と同じく fts_read failed で止まる
    let (r, _) = walk_with_rename(Follow::Physical);
    assert_eq!(r.unwrap_err().error.raw_os_error(), Some(libc::ENOENT));
}
