//! `realpath` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `realpath` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_realpath");

/// (標準出力, 標準エラー, 終了コード)
type Res = (String, String, i32);

/// `cwd` で実行する。
fn run_in(cwd: &Path, args: &[&str], posixly_correct: bool) -> Res {
    let mut cmd = Command::new(BIN);
    cmd.args(args).current_dir(cwd).env("LC_ALL", "C");
    if posixly_correct {
        cmd.env("POSIXLY_CORRECT", "1");
    } else {
        cmd.env_remove("POSIXLY_CORRECT");
    }
    let out = cmd.output().unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

/// テストごとの作業ディレクトリ (シンボリックリンクを含まない絶対パス)。
/// `d/sub/g`・`f` を作る。
fn work_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("realpath-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("d/sub")).unwrap();
    std::fs::write(dir.join("f"), "").unwrap();
    std::fs::write(dir.join("d/sub/g"), "").unwrap();
    std::fs::canonicalize(dir).unwrap()
}

#[cfg(unix)]
/// 出力の中の `T` を作業ディレクトリに置き換える。
fn expand(dir: &Path, s: &str) -> String {
    s.replace('T', dir.to_str().unwrap())
}

#[test]
fn usage_errors() {
    let dir = work_dir("usage");
    let try_help = "Try 'realpath --help' for more information.\n";
    let err = |args: &[&str]| {
        let (out, err, code) = run_in(&dir, args, false);
        assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
        err
    };
    assert_eq!(err(&[]), format!("realpath: missing operand\n{try_help}"));
    assert_eq!(
        err(&["-q"]),
        format!("realpath: missing operand\n{try_help}")
    );
    assert_eq!(
        err(&["-x", "f"]),
        format!("realpath: invalid option -- 'x'\n{try_help}")
    );
    assert_eq!(
        err(&["--rel", "f"]),
        format!(
            "realpath: option '--rel' is ambiguous; possibilities: '--relative-to' '--relative-base'\n{try_help}"
        )
    );
    assert_eq!(
        err(&["f", "--relative-to"]),
        format!("realpath: option '--relative-to' requires an argument\n{try_help}")
    );
    let (out, _, code) = run_in(&dir, &["f", "--help"], false);
    assert!(out.starts_with("Usage: realpath [OPTION]... FILE...\n"));
    assert_eq!(code, 0);
    let (out, _, code) = run_in(&dir, &["--version"], false);
    assert!(out.starts_with("realpath (fast-shell) "));
    assert_eq!(code, 0);
}

// 出力のパスの形 (区切り等) は Unix のもの
#[cfg(unix)]
#[test]
fn canonicalize_modes() {
    let dir = work_dir("modes");
    let run = |args: &[&str]| run_in(&dir, args, false);
    let ok = |s: &str| (expand(&dir, s), String::new(), 0);
    assert_eq!(
        run(&["f", "d/../f", ".", "x", "x/"]),
        ok("T/f\nT/f\nT\nT/x\nT/x\n")
    );
    assert_eq!(
        run(&["/", "//", "///", "/..", "//./"]),
        ok("/\n/\n/\n/\n/\n")
    );
    assert_eq!(
        run(&["x/y", "f"]),
        (
            expand(&dir, "T/f\n"),
            "realpath: x/y: No such file or directory\n".into(),
            1
        )
    );
    assert_eq!(
        run(&["f/", "f/.", "x/."]),
        (
            String::new(),
            "realpath: f/: Not a directory\nrealpath: f/.: Not a directory\n\
             realpath: x/.: No such file or directory\n"
                .into(),
            1
        )
    );
    assert_eq!(
        run(&["-e", "x", "d/sub/g"]),
        (
            expand(&dir, "T/d/sub/g\n"),
            "realpath: x: No such file or directory\n".into(),
            1
        )
    );
    assert_eq!(run(&["-m", "x/y/../z", "f/x/.."]), ok("T/x/z\nT/f\n"));
    assert_eq!(
        run(&[""]),
        (
            String::new(),
            "realpath: '': No such file or directory\n".into(),
            1
        )
    );
    // -q はファイルのエラーメッセージを表示しない
    assert_eq!(
        run(&["-q", "x/y", "f"]),
        (expand(&dir, "T/f\n"), String::new(), 1)
    );
    // -z
    assert_eq!(run(&["-z", "f", "d"]), ok("T/f\0T/d\0"));
    // ファイル名の引用
    assert_eq!(
        run(&["a b/c", "it's/x"]).1,
        "realpath: 'a b/c': No such file or directory\n\
         realpath: \"it's/x\": No such file or directory\n"
    );
    // POSIXLY_CORRECT ならオペランドの後ろのオプションもオペランド
    let (out, _, code) = run_in(&dir, &["f", "-e"], true);
    assert_eq!((out, code), (expand(&dir, "T/f\nT/-e\n"), 0));
}

#[cfg(unix)]
#[test]
fn symlinks() {
    use std::os::unix::fs::symlink;
    let dir = work_dir("symlinks");
    symlink("d/sub", dir.join("l_sub")).unwrap();
    symlink("nowhere", dir.join("dangling")).unwrap();
    symlink("loop2", dir.join("loop1")).unwrap();
    symlink("loop1", dir.join("loop2")).unwrap();
    symlink("f", dir.join("l_f")).unwrap();
    let run = |args: &[&str]| run_in(&dir, args, false);
    let ok = |s: &str| (expand(&dir, s), String::new(), 0);
    assert_eq!(
        run(&["l_sub", "l_sub/g", "l_sub/.."]),
        ok("T/d/sub\nT/d/sub/g\nT/d\n")
    );
    // -L は `..` を先に字面で解決する。-s はシンボリックリンクを解決しない
    assert_eq!(run(&["-L", "l_sub/..", "l_sub/g"]), ok("T\nT/d/sub/g\n"));
    assert_eq!(run(&["-s", "l_sub/..", "l_sub/g"]), ok("T\nT/l_sub/g\n"));
    assert_eq!(run(&["-s", "-P", "l_sub/.."]), ok("T/d\n"));
    assert_eq!(
        run(&["dangling", "-m", "dangling/x"]),
        ok("T/nowhere\nT/nowhere/x\n")
    );
    assert_eq!(
        run(&["-e", "dangling"]),
        (
            String::new(),
            "realpath: dangling: No such file or directory\n".into(),
            1
        )
    );
    assert_eq!(
        run(&["l_f/", "loop1"]),
        (
            String::new(),
            "realpath: l_f/: Not a directory\n\
             realpath: loop1: Too many levels of symbolic links\n"
                .into(),
            1
        )
    );
    assert_eq!(run(&["-m", "loop1", "loop1/x"]), ok("T/loop1\nT/loop1/x\n"));
    assert_eq!(run(&["-s", "loop1"]).2, 1);
    assert_eq!(run(&["-sm", "loop1"]), ok("T/loop1\n"));
}

#[cfg(unix)]
#[test]
fn relative_to_and_base() {
    let dir = work_dir("relative");
    let run = |args: &[&str]| run_in(&dir, args, false);
    let ok = |s: &str| (expand(&dir, s), String::new(), 0);
    let files = ["f", "d", "d/sub/g", "/"];
    let with = |opts: &[&str]| {
        let mut a = opts.to_vec();
        a.extend_from_slice(&files);
        run(&a)
    };
    assert_eq!(
        with(&["--relative-to=d"]),
        ok(&rel_root(&dir, "../f\n.\nsub/g\n", 1))
    );
    assert_eq!(
        with(&["--relative-to", "d/sub"]),
        ok(&rel_root(&dir, "../../f\n..\ng\n", 2))
    );
    // --relative-base だけなら、その下のファイルだけを相対パスにする
    assert_eq!(with(&["--relative-base=d"]), ok("T/f\n.\nsub/g\n/\n"));
    assert_eq!(
        with(&["--relative-to=d/sub", "--relative-base=d"]),
        ok("T/f\n..\ng\n/\n")
    );
    // --relative-to が --relative-base の下に無ければ、どちらも使わない
    assert_eq!(
        with(&["--relative-to=/", "--relative-base=d"]),
        ok("T/f\nT/d\nT/d/sub/g\n/\n")
    );
    assert_eq!(
        run(&["-e", "--relative-to=f", "d"]),
        (String::new(), "realpath: f: Not a directory\n".into(), 1)
    );
    assert_eq!(
        run(&["--relative-to=x/y", "d"]),
        (
            String::new(),
            "realpath: x/y: No such file or directory\n".into(),
            1
        )
    );
    // -q でも --relative-to のエラーは表示する
    assert_eq!(
        run(&["-q", "--relative-base=", "d"]).1,
        "realpath: '': No such file or directory\n"
    );
}

#[cfg(unix)]
/// 作業ディレクトリから根までの `..` の列 (`/` を `dir` の `depth` 階層下から見た相対パス)。
fn rel_root(dir: &Path, head: &str, depth: usize) -> String {
    let n = dir.components().count() - 1 + depth;
    let up = vec![".."; n].join("/");
    format!("{head}{up}\n")
}

/// 既存のディレクトリの下の、存在しない長さ 4095 バイトのパス (`/` を足すと PATH_MAX に届く)。
#[cfg(target_os = "linux")]
fn path_of_4095_bytes(dir: &Path) -> String {
    let mut p = dir.to_str().unwrap().to_owned();
    while 4095 - p.len() - 1 > 255 {
        p.push('/');
        p.push_str(&"x".repeat(200));
    }
    std::fs::create_dir_all(&p).unwrap();
    let rest = 4095 - p.len() - 1;
    format!("{p}/{}", "q".repeat(rest))
}

/// `readlink` が ENOENT でも、`/` を足した dir_check は ENAMETOOLONG になる (GNU と同じく失敗する)。
#[cfg(target_os = "linux")]
#[test]
fn dir_check_at_path_max() {
    let dir = work_dir("pathmax");
    let q = path_of_4095_bytes(&dir);
    assert_eq!(q.len(), 4095);
    for args in [
        vec![format!("{q}/")],
        vec![format!("{q}/.")],
        vec!["-e".to_owned(), format!("{q}/")],
        vec!["-e".to_owned(), format!("{q}/.")],
    ] {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (out, err, code) = run_in(&dir, &args, false);
        assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
        assert!(err.ends_with(": File name too long\n"), "{args:?}: {err}");
    }
    // -m は存在を問わない
    let (out, _, code) = run_in(&dir, &["-m", &format!("{q}/")], false);
    assert_eq!((out, code), (format!("{q}\n"), 0));
}
