//! `tee` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `tee` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_tee");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("tee-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// 標準入力に `stdin` を与えて実行する。
fn tee_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = command(dir, args).stdin(Stdio::piped()).spawn().unwrap();
    // 出力が大きい場合に詰まらないよう、標準入力は別スレッドで書く
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).unwrap()
}

fn read(path: PathBuf) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

#[test]
fn copies_stdin_to_stdout_and_files() {
    let dir = workdir("copy");
    let data: Vec<u8> = (0..=255u8).cycle().take(1_000_000).collect();
    let out = tee_in(&dir, &["a", "b"], &data);
    assert_eq!(out.stdout, data);
    assert_eq!(stderr_of(&out), "");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("a")), data);
    assert_eq!(read(dir.join("b")), data);

    // ファイル無し・空の入力
    let out = tee_in(&dir, &[], b"");
    assert_eq!(
        (out.stdout.as_slice(), out.status.code()),
        (&b""[..], Some(0))
    );
}

#[test]
fn truncates_or_appends() {
    let dir = workdir("append");
    std::fs::write(dir.join("f"), b"old\n").unwrap();
    let out = tee_in(&dir, &["f"], b"new\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"new\n");

    let out = tee_in(&dir, &["-a", "f", "--append"], b"more");
    assert_eq!(out.stdout, b"more");
    assert_eq!(read(dir.join("f")), b"new\nmore");

    // 同じファイルを 2 回指定すると、追記ではそれぞれが書き込む
    let out = tee_in(&dir, &["-a", "f", "f"], b"x");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"new\nmorexx");
    // 切り詰める場合は同じ位置に書くので 1 回分になる
    let out = tee_in(&dir, &["f", "f"], b"y");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"y");
}

#[test]
fn dash_is_a_file() {
    let dir = workdir("dash");
    let out = tee_in(&dir, &["-"], b"data");
    assert_eq!(out.stdout, b"data");
    assert_eq!(read(dir.join("-")), b"data");
}

#[test]
fn open_failure_continues_with_other_outputs() {
    let dir = workdir("open-fail");
    let out = tee_in(&dir, &["a", "nodir/x", "b"], b"data");
    assert_eq!(out.stdout, b"data");
    assert_eq!(stderr_of(&out), "tee: nodir/x: No such file or directory\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(dir.join("a")), b"data");
    assert_eq!(read(dir.join("b")), b"data");
}

#[test]
fn open_failure_exits_in_exit_mode() {
    let dir = workdir("open-exit");
    for mode in ["--output-error=exit", "--output-error=exit-nopipe"] {
        let out = tee_in(&dir, &[mode, "a", "nodir/x", "b"], b"data");
        assert_eq!(out.stdout, b"");
        assert_eq!(stderr_of(&out), "tee: nodir/x: No such file or directory\n");
        assert_eq!(out.status.code(), Some(1));
        // それより前のファイルは作成済み、後のファイルは開かない
        assert_eq!(read(dir.join("a")), b"");
        assert!(!dir.join("b").exists());
    }
}

#[test]
fn directory_output() {
    let dir = workdir("dir-out");
    std::fs::create_dir(dir.join("d")).unwrap();
    let out = tee_in(&dir, &["d"], b"data");
    assert_eq!(out.stdout, b"data");
    assert_eq!(stderr_of(&out), "tee: d: Is a directory\n");
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn read_error() {
    let dir = workdir("read-error");
    let out = command(&dir, &["f"])
        .stdin(std::fs::File::open(&dir).unwrap())
        .output()
        .unwrap();
    assert_eq!(stderr_of(&out), "tee: read error: Is a directory\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(dir.join("f")), b"");
}

#[cfg(target_os = "linux")]
#[test]
fn write_error_continues() {
    let dir = workdir("write-error");
    for (args, rc) in [
        (&["/dev/full", "f"][..], 1),
        (&["-p", "/dev/full", "f"][..], 1),
        (&["--output-error=warn", "/dev/full", "f"][..], 1),
    ] {
        let out = tee_in(&dir, args, b"data\n");
        assert_eq!(out.stdout, b"data\n");
        assert_eq!(stderr_of(&out), "tee: /dev/full: No space left on device\n");
        assert_eq!(out.status.code(), Some(rc));
        assert_eq!(read(dir.join("f")), b"data\n");
    }
    // exit モードでは直ちに終了する (標準出力は先に書き込まれる)
    let out = tee_in(&dir, &["--output-error=exit", "/dev/full", "g"], b"data\n");
    assert_eq!(out.stdout, b"data\n");
    assert_eq!(stderr_of(&out), "tee: /dev/full: No space left on device\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(dir.join("g")), b"");
}

/// 標準出力の読み手が先に終了した場合の動作を、モードごとに確認する。
#[test]
fn broken_stdout_pipe() {
    let dir = workdir("broken-pipe");
    let data: Vec<u8> = (0..=255u8).cycle().take(4_000_000).collect();
    // (引数, 終了コード, 標準エラー, ファイルに全部書くか)
    let cases: [(&str, i32, &str, bool); 6] = [
        // GNU は SIGPIPE で終了する。本実装は静かに終了コード 0 で終了する
        ("", 0, "", false),
        ("-p", 0, "", true),
        ("--output-error=warn-nopipe", 0, "", true),
        ("--output-error=exit-nopipe", 0, "", true),
        (
            "--output-error=warn",
            1,
            "tee: 'standard output': Broken pipe\n",
            true,
        ),
        (
            "--output-error=exit",
            1,
            "tee: 'standard output': Broken pipe\n",
            false,
        ),
    ];
    for (opt, rc, err, all) in cases {
        let file = dir.join("f");
        let _ = std::fs::remove_file(&file);
        let mut args = vec!["f"];
        if !opt.is_empty() {
            args.insert(0, opt);
        }
        let mut child = command(&dir, &args).stdin(Stdio::piped()).spawn().unwrap();
        drop(child.stdout.take());
        let mut child_stdin = child.stdin.take().unwrap();
        let input = data.clone();
        let writer = std::thread::spawn(move || {
            let _ = child_stdin.write_all(&input);
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap();
        assert_eq!(stderr_of(&out), err, "{opt}");
        assert_eq!(out.status.code(), Some(rc), "{opt}");
        let written = read(file).len();
        if all {
            assert_eq!(written, data.len(), "{opt}");
        } else {
            assert!(written < data.len(), "{opt}");
        }
    }
}

#[test]
fn usage_errors() {
    let dir = workdir("usage");
    let out = tee_in(&dir, &["-x"], b"");
    assert_eq!(
        stderr_of(&out),
        "tee: invalid option -- 'x'\nTry 'tee --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));

    let out = tee_in(&dir, &["--output-error=e"], b"");
    assert_eq!(
        stderr_of(&out),
        "tee: ambiguous argument 'e' for '--output-error'\n\
         Valid arguments are:\n  - 'warn'\n  - 'warn-nopipe'\n  - 'exit'\n  - 'exit-nopipe'\n\
         Try 'tee --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));

    let out = tee_in(&dir, &["-pwarn"], b"");
    assert_eq!(
        stderr_of(&out),
        "tee: invalid option -- 'w'\nTry 'tee --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    let dir = workdir("help");
    let out = tee_in(&dir, &["--help", "--output-error=x"], b"");
    assert!(out
        .stdout
        .starts_with(b"Usage: tee [OPTION]... [FILE]...\n"));
    assert_eq!(out.status.code(), Some(0));
    let out = tee_in(&dir, &["--version"], b"");
    assert!(out.stdout.starts_with(b"tee (fast-shell) "));
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn options_after_operands() {
    let dir = workdir("permute");
    std::fs::write(dir.join("f"), b"old\n").unwrap();
    let out = tee_in(&dir, &["f", "-a"], b"new\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"old\nnew\n");

    // POSIXLY_CORRECT では最初のオペランド以降はすべてファイル名
    let out = command(&dir, &["f", "-a"])
        .env("POSIXLY_CORRECT", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"");
    assert_eq!(read(dir.join("-a")), b"");
}

#[cfg(unix)]
#[test]
fn quotes_file_names() {
    let dir = workdir("quote");
    let out = tee_in(&dir, &["nodir/a b"], b"");
    assert_eq!(
        stderr_of(&out),
        "tee: 'nodir/a b': No such file or directory\n"
    );
    let out = command(&dir, &["nodir/\u{e9}"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        stderr_of(&out),
        "tee: nodir/\u{e9}: No such file or directory\n"
    );
}

/// 標準入力が通常ファイルの場合 (Linux ではファイルが無ければカーネル内コピーを使う)。
#[test]
fn regular_file_input() {
    let dir = workdir("file-input");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("in"), &data).unwrap();
    for args in [&[][..], &["a"][..], &["a", "b"][..]] {
        let out = command(&dir, args)
            .stdin(std::fs::File::open(dir.join("in")).unwrap())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(out.stdout, data);
        for name in args {
            assert_eq!(read(dir.join(name)), data);
        }
    }
}
