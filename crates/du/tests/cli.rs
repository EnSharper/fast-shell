//! `du` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `du` の出力に合わせている。ブロック数はファイルシステムに
//! よって異なるため、大きさは `--apparent-size`・`-b`・`--inodes` で確かめる。readdir の順序も
//! 決まらないため、複数の行は並べ替えて比べる。

use fsh_testutil::{stderr_of, stdout_of, workdir};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_du");

fn write(path: &Path, size: usize) {
    fs::write(path, vec![b'x'; size]).unwrap();
}

/// `dir` の中に、`a/f1` (100 バイト)・`a/b/f2` (2000 バイト)・`a/b/c/` (空) を作る。
fn sample(name: &str) -> PathBuf {
    let dir = workdir!(name);
    fs::create_dir_all(dir.join("a/b/c")).unwrap();
    write(&dir.join("a/f1"), 100);
    write(&dir.join("a/b/f2"), 2000);
    dir
}

fn du_env(dir: &Path, args: &[&str], env: &[(&str, &str)], stdin: &[u8]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("LC_CTYPE")
        .env_remove("LANG")
        .env_remove("POSIXLY_CORRECT")
        .env_remove("DU_BLOCK_SIZE")
        .env_remove("BLOCK_SIZE")
        .env_remove("BLOCKSIZE")
        .env_remove("TIME_STYLE")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().unwrap()
}

fn du(dir: &Path, args: &[&str]) -> Output {
    du_env(dir, args, &[], b"")
}

/// 標準出力の行を並べ替えたもの (区切りは `/` にそろえる)。
fn sorted_lines(out: &Output) -> Vec<String> {
    let mut v: Vec<String> = stdout_of(out)
        .lines()
        .map(|l| l.replace('\\', "/"))
        .collect();
    v.sort();
    v
}

#[test]
fn apparent_sizes_of_directories() {
    let dir = sample("apparent");
    let out = du(&dir, &["-b", "a"]);
    assert_eq!(out.status.code(), Some(0));
    // ディレクトリ自体の見かけの大きさは 0 として数える
    assert_eq!(sorted_lines(&out), ["0\ta/b/c", "2000\ta/b", "2100\ta"]);
    let out = du(&dir, &["-ab", "a"]);
    assert_eq!(
        sorted_lines(&out),
        [
            "0\ta/b/c",
            "100\ta/f1",
            "2000\ta/b",
            "2000\ta/b/f2",
            "2100\ta"
        ]
    );
    // -S はサブディレクトリを含めない
    let out = du(&dir, &["-Sb", "a"]);
    assert_eq!(sorted_lines(&out), ["0\ta/b/c", "100\ta", "2000\ta/b"]);
}

#[test]
fn summarize_total_and_depth() {
    let dir = sample("summarize");
    let out = du(&dir, &["-sbc", "a/f1", "a/b"]);
    assert_eq!(
        stdout_of(&out).replace('\\', "/"),
        "100\ta/f1\n2000\ta/b\n2100\ttotal\n"
    );
    let out = du(&dir, &["-b", "-d", "1", "a"]);
    assert_eq!(sorted_lines(&out), ["2000\ta/b", "2100\ta"]);
    let out = du(&dir, &["-b", "--max-depth=0", "a"]);
    assert_eq!(stdout_of(&out), "2100\ta\n");
}

#[test]
fn block_sizes_and_human_readable() {
    let dir = workdir!("human");
    write(&dir.join("f"), 2048);
    write(&dir.join("g"), 1_500_000);
    let run = |args: &[&str]| stdout_of(&du(&dir, args));
    assert_eq!(run(&["--apparent-size", "-h", "f"]), "2.0K\tf\n");
    assert_eq!(run(&["--apparent-size", "--si", "g"]), "1.5M\tg\n");
    assert_eq!(run(&["--apparent-size", "-h", "g"]), "1.5M\tg\n");
    assert_eq!(run(&["--apparent-size", "-BK", "g"]), "1465K\tg\n");
    assert_eq!(run(&["--apparent-size", "-B1KB", "g"]), "1500\tg\n");
    assert_eq!(run(&["--apparent-size", "-k", "f"]), "2\tf\n");
    assert_eq!(run(&["--apparent-size", "-m", "g"]), "2\tg\n");
    let out = du_env(&dir, &["--apparent-size", "f"], &[("BLOCK_SIZE", "1")], b"");
    assert_eq!(stdout_of(&out), "2048\tf\n");
    let out = du_env(
        &dir,
        &["--apparent-size", "f"],
        &[("POSIXLY_CORRECT", "1")],
        b"",
    );
    assert_eq!(stdout_of(&out), "4\tf\n");
}

#[test]
fn inodes_and_threshold() {
    let dir = sample("inodes");
    let out = du(&dir, &["--inodes", "-s", "a"]);
    assert_eq!(stdout_of(&out), "5\ta\n");
    let out = du(&dir, &["-ab", "-t", "1000", "a"]);
    assert_eq!(sorted_lines(&out), ["2000\ta/b", "2000\ta/b/f2", "2100\ta"]);
    let out = du(&dir, &["-ab", "-t", "-100", "a"]);
    assert_eq!(sorted_lines(&out), ["0\ta/b/c", "100\ta/f1"]);
    let out = du(&dir, &["--inodes", "-b", "-s", "a"]);
    assert_eq!(
        stderr_of(&out),
        "du: warning: options --apparent-size and -b are ineffective with --inodes\n"
    );
}

#[test]
fn null_terminated_output() {
    let dir = sample("null");
    let out = du(&dir, &["-0sb", "a/f1", "a/b/f2"]);
    assert_eq!(out.stdout, b"100\ta/f1\x002000\ta/b/f2\x00");
}

#[test]
fn exclude_patterns() {
    let dir = sample("exclude");
    let out = du(&dir, &["-ab", "--exclude=f*", "a"]);
    assert_eq!(sorted_lines(&out), ["0\ta", "0\ta/b", "0\ta/b/c"]);
    let out = du(&dir, &["-ab", "--exclude=b", "a"]);
    assert_eq!(sorted_lines(&out), ["100\ta", "100\ta/f1"]);
    fs::write(dir.join("pats"), "f1  \n\n?/b\n").unwrap();
    let out = du(&dir, &["-ab", "-X", "pats", "a"]);
    assert_eq!(sorted_lines(&out), ["0\ta"]);
    let out = du(&dir, &["-X", "nope", "a"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr_of(&out).ends_with("Try 'du --help' for more information.\n"));
}

#[test]
fn time_styles() {
    let dir = workdir!("time");
    let f = dir.join("f");
    write(&f, 10);
    // 2001-02-03 04:05:06.5 UTC
    let t = std::time::UNIX_EPOCH + std::time::Duration::new(981_173_106, 500_000_000);
    fs::File::options()
        .write(true)
        .open(&f)
        .unwrap()
        .set_modified(t)
        .unwrap();
    let run = |args: &[&str]| stdout_of(&du(&dir, args));
    assert_eq!(run(&["-b", "--time", "f"]), "10\t2001-02-03 04:05\tf\n");
    assert_eq!(
        run(&["-b", "--time", "--time-style=full-iso", "f"]),
        "10\t2001-02-03 04:05:06.500000000 +0000\tf\n"
    );
    assert_eq!(
        run(&["-b", "--time", "--time-style=iso", "f"]),
        "10\t2001-02-03\tf\n"
    );
    assert_eq!(
        run(&["-b", "--time", "--time-style=+%s", "f"]),
        "10\t981173106\tf\n"
    );
    let out = du_env(
        &dir,
        &["-b", "--time", "f"],
        &[("TIME_STYLE", "posix-iso")],
        b"",
    );
    assert_eq!(stdout_of(&out), "10\t2001-02-03\tf\n");
    let out = du(&dir, &["--time=bogus", "f"]);
    assert_eq!(
        stderr_of(&out),
        "du: invalid argument 'bogus' for '--time'\n\
         Valid arguments are:\n  - 'atime', 'access', 'use'\n  - 'ctime', 'status'\n\
         Try 'du --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn option_errors() {
    let dir = workdir!("errors");
    let check = |args: &[&str], err: &str| {
        let out = du(&dir, args);
        assert_eq!(stderr_of(&out), err, "{args:?}");
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(out.stdout.is_empty());
    };
    let try_help = "Try 'du --help' for more information.\n";
    check(
        &["-d", "x"],
        &format!("du: invalid maximum depth 'x'\n{try_help}"),
    );
    check(&["-t", "x"], "du: invalid -t argument 'x'\n");
    check(
        &["--threshold=-0"],
        "du: invalid --threshold argument '-0'\n",
    );
    check(&["-B", "1X"], "du: invalid suffix in -B argument '1X'\n");
    check(
        &["--block-size=0"],
        "du: invalid --block-size argument '0'\n",
    );
    check(
        &["-sa"],
        &format!("du: cannot both summarize and show all entries\n{try_help}"),
    );
    check(
        &["-s", "-d", "2"],
        &format!("du: warning: summarizing conflicts with --max-depth=2\n{try_help}"),
    );
    check(
        &["-QZ"],
        &format!("du: invalid option -- 'Q'\ndu: invalid option -- 'Z'\n{try_help}"),
    );
    check(
        &["--files0-from=x", "y"],
        &format!(
            "du: extra operand 'y'\nfile operands cannot be combined with --files0-from\n{try_help}"
        ),
    );
    check(
        &["--time", "--time-style=x"],
        &format!(
            "du: invalid argument 'x' for 'time style'\nValid arguments are:\n  - 'full-iso'\n  - 'long-iso'\n  - 'iso'\n{try_help}"
        ),
    );
    let out = du(&dir, &["-s", "-d0", "."]);
    assert_eq!(
        stderr_of(&out),
        "du: warning: summarizing is the same as using --max-depth=0\n"
    );
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn files0_from() {
    let dir = sample("files0");
    fs::write(dir.join("list"), b"a/f1\0\0a/b/f2").unwrap();
    let out = du(&dir, &["-b", "--files0-from=list"]);
    assert_eq!(
        stdout_of(&out).replace('\\', "/"),
        "100\ta/f1\n2000\ta/b/f2\n"
    );
    assert_eq!(
        stderr_of(&out),
        "du: list:2: invalid zero-length file name\n"
    );
    assert_eq!(out.status.code(), Some(1));
    let out = du_env(&dir, &["-b", "--files0-from=-"], &[], b"a/f1\0-\0");
    assert_eq!(stdout_of(&out).replace('\\', "/"), "100\ta/f1\n");
    assert_eq!(
        stderr_of(&out),
        "du: when reading file names from stdin, no file name of '-' allowed\n"
    );
    let out = du(&dir, &[""]);
    assert_eq!(stderr_of(&out), "du: invalid zero-length file name\n");
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn missing_files_and_unreadable() {
    let dir = sample("missing");
    let out = du(&dir, &["-sb", "nope", "a"]);
    assert_eq!(stdout_of(&out), "2100\ta\n");
    assert_eq!(
        stderr_of(&out),
        "du: cannot access 'nope': No such file or directory\n"
    );
    assert_eq!(out.status.code(), Some(1));
    let out = du(&dir, &["--files0-from=nope"]);
    assert_eq!(
        stderr_of(&out),
        "du: cannot open 'nope' for reading: No such file or directory\n"
    );
}

/// 引数の間の重複 (Windows ではデバイス・i-node 番号が無いので見分けない)。
#[cfg(unix)]
#[test]
fn repeated_arguments_are_counted_once() {
    let dir = sample("repeated");
    let out = du(&dir, &["-sb", "a", "a/b"]);
    // 2 つ目の引数は 1 つ目の中で数え済みなので表示しない
    assert_eq!(stdout_of(&out), "2100\ta\n");
    let out = du(&dir, &["-sbc", "a/b", "a"]);
    assert_eq!(stdout_of(&out), "2000\ta/b\n100\ta\n2100\ttotal\n");
}

#[cfg(unix)]
#[test]
fn hard_links_are_counted_once() {
    let dir = sample("hardlinks");
    fs::hard_link(dir.join("a/b/f2"), dir.join("a/link")).unwrap();
    fs::hard_link(dir.join("a/b/f2"), dir.join("outside")).unwrap();
    let out = du(&dir, &["-sb", "a"]);
    assert_eq!(stdout_of(&out), "2100\ta\n");
    let out = du(&dir, &["-slb", "a"]);
    assert_eq!(stdout_of(&out), "4100\ta\n");
    // 引数の間でも重複を数えない
    let out = du(&dir, &["-sb", "outside", "a"]);
    assert_eq!(stdout_of(&out), "2000\toutside\n100\ta\n");
}

#[cfg(unix)]
#[test]
fn symlinks() {
    use std::os::unix::fs::symlink;
    let dir = sample("symlinks");
    symlink("a", dir.join("dl")).unwrap();
    symlink("nowhere", dir.join("dang")).unwrap();
    // -P (既定) はリンク自体 (見かけの大きさはリンク先の名前の長さ)
    assert_eq!(stdout_of(&du(&dir, &["-b", "dl"])), "1\tdl\n");
    assert_eq!(stdout_of(&du(&dir, &["-sbH", "dl"])), "2100\tdl\n");
    assert_eq!(stdout_of(&du(&dir, &["-sbL", "dl"])), "2100\tdl\n");
    let out = du(&dir, &["-L", "dang"]);
    assert_eq!(stderr_of(&out), "du: cannot access 'dang'\n");
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: du [OPTION]... [FILE]...\n");
    // 誤りの後でも --help はヘルプを表示して成功する
    let dir = workdir!("help");
    let out = du(&dir, &["-Q", "--help"]);
    assert_eq!(stderr_of(&out), "du: invalid option -- 'Q'\n");
    assert!(stdout_of(&out).starts_with("Usage: du [OPTION]... [FILE]...\n"));
    assert_eq!(out.status.code(), Some(0));
    fsh_testutil::assert_version(BIN, &["--version"], "du");
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    let dir = workdir!("y2038");
    write(&dir.join("f"), 10);
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(dir.join("f"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    let out = Command::new(BIN)
        .args(["--apparent-size", "-b", "--time", "--time-style=+%s", "f"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(stderr_of(&out), "");
    assert_eq!(stdout_of(&out), "10\t2300000000\tf\n");
}

/// 標準入力を閉じるときのエラーを、GNU と同じ場合にだけ報告する (`-X -` では閉じない)。
#[test]
fn stdin_close_error() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stdin_close_error"),
    );
    let cases: &[(&[&str], &str, i32, &str)] = &[
        (&["-X", "-", "f"], "", 0, ""),
        (&["--files0-from=-"], "f\0", 1, "du: error reading '-'\n"),
    ];
    for &(args, input, code, stderr) in cases {
        let Some(r) = fsh_testutil::run_with_stdin_close_failure(BIN, args, &dir, input) else {
            return;
        };
        assert_eq!(
            (r.code, r.stderr.as_str()),
            (Some(code), stderr),
            "{args:?}"
        );
    }
}
