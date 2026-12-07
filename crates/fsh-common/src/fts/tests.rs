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
        let st = stat_at(ent.dir_fd(), ent.name(), false).unwrap();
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
