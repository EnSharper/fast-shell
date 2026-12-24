//! `uniq` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `uniq` の出力に合わせている。

use fsh_testutil::{stderr_of, workdir};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_uniq");

/// 共通の入力 (グループ: a×2, b, c×3, a, d×2)。
const BASIC: &[u8] = b"a\na\nb\nc\nc\nc\na\nd\nd\n";

fn uniq_env(dir: &Path, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("LC_CTYPE")
        .env_remove("LANG")
        .env_remove("POSIXLY_CORRECT")
        .env_remove("_POSIX2_VERSION")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let data = stdin.to_vec();
    // 出力が大きくても詰まらないよう、別スレッドで書き込む。
    // 標準入力を読まない場合に書き込みが EPIPE になっても無視する
    let writer = std::thread::spawn(move || {
        let _ = pipe.write_all(&data);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn uniq_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    uniq_env(dir, args, stdin, &[])
}

/// 標準入力から読み、標準出力を返す (終了コード 0 を確認する)。
fn uniq(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = uniq_in(Path::new("."), args, stdin);
    assert_eq!(out.status.code(), Some(0), "{:?}", stderr_of(&out));
    assert!(out.stderr.is_empty(), "{:?}", stderr_of(&out));
    out.stdout
}

/// 終了コード 1 と標準エラーの内容を確認する。
fn assert_fails(out: &Output, stderr: &str) {
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert_eq!(stderr_of(out), stderr);
}

const TRY: &str = "Try 'uniq --help' for more information.\n";

#[test]
fn default_merges_adjacent_lines() {
    assert_eq!(uniq(&[], BASIC), b"a\nb\nc\na\nd\n");
    assert_eq!(uniq(&[], b""), b"");
}

#[test]
fn missing_final_newline_is_added() {
    assert_eq!(uniq(&[], b"a\na\nb\nb"), b"a\nb\n");
    assert_eq!(uniq(&[], b"x\nx"), b"x\n");
    assert_eq!(uniq(&["-c"], b"abc"), b"      1 abc\n");
}

#[test]
fn count_repeated_unique() {
    assert_eq!(
        uniq(&["-c"], BASIC),
        b"      2 a\n      1 b\n      3 c\n      1 a\n      2 d\n"
    );
    assert_eq!(uniq(&["-d"], BASIC), b"a\nc\nd\n");
    assert_eq!(uniq(&["-u"], BASIC), b"b\na\n");
    assert_eq!(uniq(&["-cd"], BASIC), b"      2 a\n      3 c\n      2 d\n");
    assert_eq!(uniq(&["-du"], BASIC), b"");
}

#[test]
fn all_repeated() {
    assert_eq!(uniq(&["-D"], BASIC), b"a\na\nc\nc\nc\nd\nd\n");
    assert_eq!(
        uniq(&["--all-repeated=none"], BASIC),
        b"a\na\nc\nc\nc\nd\nd\n"
    );
    assert_eq!(
        uniq(&["--all-repeated=prepend"], BASIC),
        b"\na\na\n\nc\nc\nc\n\nd\nd\n"
    );
    assert_eq!(
        uniq(&["--all-repeated=separate"], BASIC),
        b"a\na\n\nc\nc\nc\n\nd\nd\n"
    );
    // -D と -u を併用すると各グループの 2 行目以降だけになる
    assert_eq!(uniq(&["-Du"], BASIC), b"a\nc\nc\nd\n");
}

#[test]
fn group() {
    let groups = b"a\na\n\nb\n\nc\nc\nc\n\na\n\nd\nd\n";
    assert_eq!(uniq(&["--group"], BASIC), groups);
    assert_eq!(uniq(&["--group=separate"], BASIC), groups);
    assert_eq!(
        uniq(&["--group=prepend"], BASIC),
        [b"\n", &groups[..]].concat()
    );
    assert_eq!(
        uniq(&["--group=append"], BASIC),
        [&groups[..], b"\n"].concat()
    );
    assert_eq!(
        uniq(&["--group=both"], BASIC),
        [b"\n", &groups[..], b"\n"].concat()
    );
    // 空の入力では区切りも出力しない
    assert_eq!(uniq(&["--group=both"], b""), b"");
}

#[test]
fn skip_fields_chars_and_check_chars() {
    let input = b"1 a b\n2 a b\n3  a b\n4\ta  b\n5 a c\n";
    assert_eq!(
        uniq(&["-c", "-f1"], input),
        b"      2 1 a b\n      1 3  a b\n      1 4\ta  b\n      1 5 a c\n"
    );
    // 旧形式 -N
    assert_eq!(uniq(&["-1", "-c"], input), uniq(&["-f1", "-c"], input));
    let input = b"xxabc\nyyabc\nzzabd\nabd\n";
    assert_eq!(uniq(&["-s2"], input), b"xxabc\nzzabd\nabd\n");
    assert_eq!(uniq(&["-s2", "-w2"], input), b"xxabc\nabd\n");
    // 旧形式 +N
    assert_eq!(uniq(&["+2"], input), uniq(&["-s2"], input));
    // -w 0 ならすべて同じ
    assert_eq!(uniq(&["-w0", "-c"], input), b"      4 xxabc\n");
    // \v や 0xA0 はフィールドの区切りではない
    assert_eq!(
        uniq(&["-c", "-f1"], b"a\x0bb\nc\x0bb\n a\xa0b\n"),
        b"      3 a\x0bb\n"
    );
}

#[test]
fn ignore_case_is_ascii_only() {
    let input = "abc\nABC\nAbc\n\u{e9}\n\u{c9}\n".as_bytes();
    for locale in ["C", "C.UTF-8"] {
        let out = uniq_env(Path::new("."), &["-ic"], input, &[("LC_ALL", locale)]);
        assert_eq!(
            out.stdout,
            "      3 abc\n      1 \u{e9}\n      1 \u{c9}\n".as_bytes()
        );
    }
}

#[test]
fn zero_terminated() {
    assert_eq!(uniq(&["-z"], b"a\nb\0a\nb\0c\0c"), b"a\nb\0c\0");
    // -z でも改行はフィールドの区切り
    assert_eq!(
        uniq(&["-z", "-f1", "-s1", "-c"], b"x\ny\0z y\0"),
        b"      2 x\ny\0"
    );
    // 改行区切りでは NUL は普通の文字
    assert_eq!(uniq(&[], b"a\0b\na\0b\na\0c\n"), b"a\0b\na\0c\n");
}

#[test]
fn long_lines_across_buffers() {
    let big = vec![b'x'; 700_000];
    let input = [&big[..], b"\n", &big, b"\n", &big, b"y\n"].concat();
    let out = uniq(&["-c"], &input);
    let expected = [b"      2 ", &big[..], b"\n      1 ", &big, b"y\n"].concat();
    assert_eq!(out, expected);
}

#[test]
fn long_line_from_pipe() {
    // パイプから数 MiB の 1 行を読む (補充のたびに先頭から探し直すと遅くなる)
    let big = vec![b'z'; 8 << 20];
    let input = [&big[..], b"\n", &big].concat();
    assert_eq!(uniq(&[], &input), [&big[..], b"\n"].concat());
    let zin: Vec<u8> = (0..200_000u32)
        .flat_map(|i| format!("{i}\n").into_bytes())
        .collect();
    let mut expected = zin.clone();
    expected.push(0);
    assert_eq!(uniq(&["-z"], &zin), expected);
}

#[test]
fn input_and_output_files() {
    let dir = workdir!("files");
    std::fs::write(dir.join("in"), BASIC).unwrap();
    let out = uniq_in(&dir, &["-d", "in", "out"], b"");
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty());
    assert_eq!(std::fs::read(dir.join("out")).unwrap(), b"a\nc\nd\n");
    // `-` は標準入力・標準出力
    let out = uniq_in(&dir, &["-", "-"], b"q\nq\n");
    assert_eq!(out.stdout, b"q\n");
}

#[test]
fn file_errors() {
    let dir = workdir!("errors");
    // strerror の文言は OS によって異なる
    #[cfg(unix)]
    assert_fails(
        &uniq_in(&dir, &["nonexist"], b""),
        "uniq: nonexist: No such file or directory\n",
    );
    #[cfg(windows)]
    assert!(stderr_of(&uniq_in(&dir, &["nonexist"], b"")).starts_with("uniq: nonexist: "));
    std::fs::create_dir(dir.join("d")).unwrap();
    assert_fails(
        &uniq_in(&dir, &["d"], b""),
        "uniq: error reading 'd': Is a directory\n",
    );
    #[cfg(unix)]
    assert_fails(
        &uniq_in(&dir, &["-", "d"], b"x\n"),
        "uniq: d: Is a directory\n",
    );
}

#[test]
fn usage_errors() {
    let dot = Path::new(".");
    assert_fails(
        &uniq_in(dot, &["a", "b", "c"], b""),
        &format!("uniq: extra operand 'c'\n{TRY}"),
    );
    assert_fails(
        &uniq_in(dot, &["--group", "-c"], b""),
        &format!("uniq: --group is mutually exclusive with -c/-d/-D/-u\n{TRY}"),
    );
    assert_fails(
        &uniq_in(dot, &["-cD"], b""),
        &format!("uniq: printing all duplicated lines and repeat counts is meaningless\n{TRY}"),
    );
    assert_fails(
        &uniq_in(dot, &["--all-repeated=x"], b""),
        &format!(
            "uniq: invalid argument 'x' for '--all-repeated'\nValid arguments are:\n  - 'none'\n  - 'prepend'\n  - 'separate'\n{TRY}"
        ),
    );
    assert_fails(
        &uniq_in(dot, &["-f", "x"], b""),
        "uniq: x: invalid number of fields to skip\n",
    );
    assert_fails(
        &uniq_in(dot, &["-s", "-1"], b""),
        "uniq: -1: invalid number of bytes to skip\n",
    );
    assert_fails(
        &uniq_in(dot, &["-w", "1k"], b""),
        "uniq: 1k: invalid number of bytes to compare\n",
    );
    assert_fails(
        &uniq_in(dot, &["-x"], b""),
        &format!("uniq: invalid option -- 'x'\n{TRY}"),
    );
}

#[test]
fn posix_environment() {
    let dir = workdir!("posix");
    std::fs::write(dir.join("in"), BASIC).unwrap();
    // POSIXLY_CORRECT では最初のファイル名より後ろはすべてファイル名
    let out = uniq_env(&dir, &["in", "-c"], b"", &[("POSIXLY_CORRECT", "1")]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read(dir.join("-c")).unwrap(), b"a\nb\nc\na\nd\n");
    // _POSIX2_VERSION=200112 では +N はファイル名
    std::fs::write(dir.join("+1"), b"x\ny\n").unwrap();
    let out = uniq_env(&dir, &["+1"], b"", &[("_POSIX2_VERSION", "200112")]);
    assert_eq!(out.stdout, b"x\ny\n");
    // 既定 (POSIX 1003.1-2008) では -s 1 と同じ (ファイルがあっても標準入力を読む)
    let out = uniq_env(&dir, &["+1"], b"x\ny\n", &[]);
    assert_eq!(out.stdout, b"x\n");
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(
        BIN,
        &["--help"],
        "Usage: uniq [OPTION]... [INPUT [OUTPUT]]\n",
    );
    fsh_testutil::assert_version(BIN, &["--version"], "uniq");
}

/// 書き込みは成功し、`close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("close_errors");
    let input: Vec<u8> = (0..30000)
        .flat_map(|i| format!("{i}\n").into_bytes())
        .collect();
    std::fs::write(dir.join("in"), input).unwrap();
    let args = &["in", "out"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "out", None) else {
        return;
    };
    assert_eq!(out.stderr, "uniq: write error: Input/output error\n");
    assert_eq!(out.code, Some(1));
}

/// 大きな入出力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn large_transfers_grow_the_pipes() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.env("LC_ALL", "C");
        cmd
    };
    let input = (0..900_000)
        .flat_map(|i| format!("{i:07}\n").into_bytes())
        .collect::<Vec<u8>>();
    let Some((stdin, stdout, out)) = fsh_testutil::pipe_capacities(cmd(), &input) else {
        return;
    };
    assert_eq!((stdin, stdout), (256 << 10, 256 << 10));
    assert!(out.len() >= input.len());
    // 小さい入力では変えない
    let small = &input[..10_000];
    let got = fsh_testutil::pipe_capacities(cmd(), small).map(|g| (g.0, g.1));
    assert_eq!(got.unwrap_or((64 << 10, 64 << 10)), (64 << 10, 64 << 10));
}
