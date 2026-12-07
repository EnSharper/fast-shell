//! `sync` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `sync` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_sync");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("sync-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn command(dir: &Path, args: &[&str], locale: &str) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
        .stdin(Stdio::null());
    cmd
}

/// (標準出力, 標準エラー, 終了コード)
fn result(mut cmd: Command) -> (String, String, i32) {
    let out = cmd.output().unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn run(dir: &Path, args: &[&str]) -> (String, String, i32) {
    result(command(dir, args, "C"))
}

fn ok(dir: &Path, args: &[&str]) {
    assert_eq!(
        run(dir, args),
        (String::new(), String::new(), 0),
        "{args:?}"
    );
}

/// 失敗して標準エラーに出したメッセージ。
fn fails(dir: &Path, args: &[&str]) -> String {
    let (out, err, code) = run(dir, args);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    err
}

#[test]
fn help_and_version() {
    let dir = workdir("help");
    let (out, err, code) = run(&dir, &["--help"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("Usage: sync [OPTION] [FILE]...\n"), "{out}");
    assert!(out.contains("  -f, --file-system      sync the file systems that contain the files\n"));
    let (out, err, code) = run(&dir, &["--version"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("sync (fast-shell) "), "{out}");
    // --help・--version はその後ろの誤りや -d と -f の同時指定より優先する
    assert_eq!(run(&dir, &["-df", "--help"]).2, 0);
    assert_eq!(run(&dir, &["--he", "-x"]).2, 0);
    assert!(run(&dir, &["--vers", "--help"])
        .0
        .starts_with("sync (fast-shell) "));
}

#[test]
fn usage_errors() {
    let dir = workdir("usage");
    let try_help = "Try 'sync --help' for more information.\n";
    let cases = [
        (&["-x"][..], "sync: invalid option -- 'x'\n"),
        (&["-dx"], "sync: invalid option -- 'x'\n"),
        (&["--foo"], "sync: unrecognized option '--foo'\n"),
        (
            &["--data=1"],
            "sync: option '--data' doesn't allow an argument\n",
        ),
        (
            &["--hel=1"],
            "sync: option '--help' doesn't allow an argument\n",
        ),
        (&["-x", "--help"], "sync: invalid option -- 'x'\n"),
    ];
    for (args, msg) in cases {
        assert_eq!(fails(&dir, args), format!("{msg}{try_help}"), "{args:?}");
    }
}

#[test]
fn option_conflicts() {
    let dir = workdir("conflicts");
    std::fs::write(dir.join("f"), "x").unwrap();
    let both = "sync: cannot specify both --data and --file-system\n";
    assert_eq!(fails(&dir, &["-df"]), both);
    assert_eq!(fails(&dir, &["--data", "--file-system", "f"]), both);
    assert_eq!(fails(&dir, &["-fd", "missing"]), both);
    let data = "sync: --data needs at least one argument\n";
    assert_eq!(fails(&dir, &["-d"]), data);
    assert_eq!(fails(&dir, &["--d", "--"]), data);
}

#[test]
fn no_arguments() {
    // システム全体を同期する (失敗は報告しない)
    let dir = workdir("noargs");
    ok(&dir, &[]);
    ok(&dir, &["-f"]);
}

#[test]
fn files() {
    let dir = workdir("files");
    std::fs::write(dir.join("f"), "x").unwrap();
    std::fs::write(dir.join("g"), "y").unwrap();
    std::fs::write(dir.join("-d"), "z").unwrap();
    ok(&dir, &["f"]);
    ok(&dir, &["f", "g"]);
    ok(&dir, &["-d", "f", "g"]);
    ok(&dir, &["g", "--data", "f"]);
    ok(&dir, &["-f", "f"]);
    ok(&dir, &["--file-system", "f", "g"]);
    ok(&dir, &["--", "-d"]);
}

#[cfg(unix)]
#[test]
fn missing_files() {
    let dir = workdir("missing");
    std::fs::write(dir.join("f"), "x").unwrap();
    let enoent = |name: &str| format!("sync: error opening {name}: No such file or directory\n");
    assert_eq!(fails(&dir, &["missing"]), enoent("'missing'"));
    assert_eq!(fails(&dir, &[""]), enoent("''"));
    assert_eq!(fails(&dir, &["a b"]), enoent("'a b'"));
    assert_eq!(fails(&dir, &["it's"]), enoent("\"it's\""));
    assert_eq!(fails(&dir, &["nl\nx"]), enoent("'nl'$'\\n''x'"));
    // 失敗しても残りのファイルを同期する
    assert_eq!(
        fails(&dir, &["x", "f", "y"]),
        enoent("'x'") + &enoent("'y'")
    );
    assert_eq!(fails(&dir, &["-d", "x", "f"]), enoent("'x'"));
    // syncfs のある Linux では -f でもファイルを開く。無い環境 (macOS) では GNU と同じく
    // システム全体の同期 (sync ()) になり、ファイルを開かないため失敗しない
    if cfg!(target_os = "linux") {
        assert_eq!(fails(&dir, &["-f", "f", "x"]), enoent("'x'"));
    } else {
        ok(&dir, &["-f", "f", "x"]);
    }
    assert_eq!(
        fails(&dir, &["f/"]),
        "sync: error opening 'f/': Not a directory\n"
    );
}

#[cfg(unix)]
#[test]
fn locale_quoting() {
    let dir = workdir("quoting");
    let msg = |name: &str| format!("sync: error opening {name}: No such file or directory\n");
    let utf8 = |args: &[&str]| result(command(&dir, args, "C.UTF-8"));
    assert_eq!(fails(&dir, &["\u{3042}"]), msg("''$'\\343\\201\\202'"));
    let (_, err, code) = utf8(&["\u{3042}"]);
    // C.UTF-8 が無い環境ではバイト単位のエスケープになる
    if err != msg("''$'\\343\\201\\202'") {
        assert_eq!((err, code), (msg("'\u{3042}'"), 1));
    }
}

#[cfg(unix)]
#[test]
fn posixly_correct() {
    let dir = workdir("posix");
    std::fs::write(dir.join("f"), "x").unwrap();
    let mut cmd = command(&dir, &["f", "-d"], "C");
    cmd.env("POSIXLY_CORRECT", "1");
    assert_eq!(
        result(cmd),
        (
            String::new(),
            "sync: error opening '-d': No such file or directory\n".into(),
            1
        )
    );
    // POSIXLY_CORRECT が無ければオペランドの後ろもオプション
    ok(&dir, &["f", "-d"]);
}

#[cfg(unix)]
#[test]
fn directories() {
    let dir = workdir("dirs");
    std::fs::create_dir(dir.join("d")).unwrap();
    ok(&dir, &["d"]);
    ok(&dir, &["-d", "d", "."]);
    ok(&dir, &["-f", "d/"]);
}

#[cfg(target_os = "linux")]
#[test]
fn special_files() {
    let dir = workdir("special");
    // 読み手の無い FIFO を開いても待たない (fsync は EINVAL)
    let fifo = dir.join("fifo");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    // SAFETY: c は NUL で終わる文字列
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
    assert_eq!(
        fails(&dir, &["fifo"]),
        "sync: error syncing 'fifo': Invalid argument\n"
    );
    ok(&dir, &["-f", "fifo"]);
    assert_eq!(
        fails(&dir, &["-d", "/dev/null", "fifo"]),
        "sync: error syncing '/dev/null': Invalid argument\n\
         sync: error syncing 'fifo': Invalid argument\n"
    );
    ok(&dir, &["-f", "/dev/null"]);
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let dir = workdir("full");
    let mut cmd = command(&dir, &["--help"], "C");
    cmd.stdout(std::fs::File::create("/dev/full").unwrap());
    assert_eq!(
        result(cmd),
        (
            String::new(),
            "sync: write error: No space left on device\n".into(),
            1
        )
    );
}

/// Windows の近似 (README を参照) の失敗・成功の経路。
#[cfg(windows)]
#[test]
fn windows_paths() {
    let dir = workdir("windows");
    // 存在しないファイル (原因の文は Windows のエラーの文なので前半だけ比べる)
    let err = fails(&dir, &["x"]);
    assert!(err.starts_with("sync: error opening 'x': "), "{err}");
    let err = fails(&dir, &["-d", "x"]);
    assert!(err.starts_with("sync: error opening 'x': "), "{err}");
    // ディレクトリ (FILE_FLAG_BACKUP_SEMANTICS で開く)
    std::fs::create_dir(dir.join("d")).unwrap();
    ok(&dir, &["d"]);
    ok(&dir, &["-d", "d", "."]);
    // 読み取り専用の属性のファイル: 読み書き用では開けず、読み込み用のハンドルの
    // FlushFileBuffers の ERROR_ACCESS_DENIED を成功とみなす
    let ro = dir.join("ro");
    std::fs::write(&ro, "x").unwrap();
    let mut perm = std::fs::metadata(&ro).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&ro, perm.clone()).unwrap();
    let result = run(&dir, &["ro"]);
    let result_d = run(&dir, &["-d", "ro"]);
    #[expect(
        clippy::permissions_set_readonly_false,
        reason = "後片付けのため読み取り専用の属性を外す"
    )]
    perm.set_readonly(false);
    std::fs::set_permissions(&ro, perm).unwrap();
    assert_eq!(result, (String::new(), String::new(), 0));
    assert_eq!(result_d, (String::new(), String::new(), 0));
}
