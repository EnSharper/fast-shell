//! `pr` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `pr` の出力 (`LC_ALL=C`) に合わせている。ヘッダーの日付は
//! 実行時刻やタイムゾーンで変わるため、`-D` で固定の書式を指定するか `-t`・`-T` で省く。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pr");

/// 標準入力をパイプで与えて実行する。
fn run_in(dir: &Path, args: &[&str], stdin: &[u8], locale: &str) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn run(args: &[&str], stdin: &[u8]) -> Output {
    let locale = if args.contains(&"\u{65e5}") {
        "C.UTF-8"
    } else {
        "C"
    };
    run_in(Path::new("."), args, stdin, locale)
}

/// `-m` のテスト用のファイル (`a`・`b`・`c`) を置いた作業ディレクトリ。
fn merge_dir(name: &str) -> PathBuf {
    let dir = fsh_testutil::workdir!(name);
    std::fs::write(dir.join("a"), b"a1\na2\na3\n").unwrap();
    std::fs::write(dir.join("b"), b"b1\n").unwrap();
    std::fs::write(dir.join("c"), b"c1\n\x0cc2\nc3\n").unwrap();
    dir
}

/// 終了コード 1 で終わり、標準出力が空で標準エラーが `stderr` であることを確認する。
fn fails(args: &[&str], stderr: &str) {
    let out = run(args, b"x\n");
    assert_eq!(out.status.code(), Some(1), "{args:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{args:?}");
    assert!(out.stdout.is_empty(), "{args:?}");
}

#[test]
fn argument_errors() {
    let try_help = "Try 'pr --help' for more information.\n";
    fails(&["-x"], &format!("pr: invalid option -- 'x'\n{try_help}"));
    fails(
        &["-l", "0"],
        "pr: '-l PAGE_LENGTH' invalid number of lines: '0': Numerical result out of range\n",
    );
    fails(
        &["-w", "99999999999"],
        "pr: '-w PAGE_WIDTH' invalid number of characters: '99999999999': \
         Value too large for defined data type\n",
    );
    fails(
        &["-N", "x"],
        "pr: '-N NUMBER' invalid starting line number: 'x'\n",
    );
    fails(
        &["-0"],
        "pr: invalid number of columns: '0': Numerical result out of range\n",
    );
    fails(
        &["-e0"],
        &format!("pr: '-e' extra characters or invalid number in the argument: '0'\n{try_help}"),
    );
    fails(
        &["--number-lines="],
        &format!("pr: '-n': Invalid argument: ''\n{try_help}"),
    );
    fails(&["+x"], "pr: invalid + argument 'x'\n");
    fails(&["--pages=x"], "pr: invalid --pages argument 'x'\n");
    fails(&["--pages=3:1"], "pr: invalid page range '3:1'\n");
    fails(
        &["-m", "-2"],
        "pr: cannot specify number of columns when printing in parallel\n",
    );
    fails(
        &["-m", "-a"],
        "pr: cannot specify both printing across and printing in parallel\n",
    );
    fails(&["-w", "4", "-3"], "pr: page width too narrow\n");
}

#[test]
fn file_errors() {
    let dir = merge_dir("file_errors");
    let out = run_in(&dir, &["-t", "missing", "a"], b"", "C");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("pr: missing: "));
    assert_eq!(out.stdout, b"a1\na2\na3\n");
    // -r はメッセージを出さないが、終了コードは 1
    let out = run_in(&dir, &["-t", "-r", "missing", "a"], b"", "C");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stderr.is_empty());
    // ディレクトリは読み込みエラーで、その場で終了する
    std::fs::create_dir_all(dir.join("d")).unwrap();
    let out = run_in(&dir, &["-t", "a", "d", "b"], b"", "C");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"a1\na2\na3\n");
    assert_eq!(out.stderr, b"pr: d: Is a directory\n");
}

#[test]
fn plus_operand_is_file_when_not_a_page_range() {
    let dir = merge_dir("plus_operand");
    std::fs::write(dir.join("+5x"), b"plus\n").unwrap();
    let out = run_in(&dir, &["-t", "+5x", "--", "a"], b"", "C");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"plus\na1\na2\na3\n");
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(BIN, &["--help"], "Usage: pr [OPTION]... [FILE]...\n");
    assert!(help.contains("  -W, --page-width=PAGE_WIDTH\n"), "{help}");
    fsh_testutil::assert_version(BIN, &["--vers"], "pr");
}

#[test]
fn default_header() {
    let out = run(&["-D", "DATE", "-h", "TITLE", "-l", "15"], b"a\nb\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"\n\nDATE                            TITLE                             Page 1\n\n\na\nb\n\n\n\n\n\n\n\n\n".to_vec());
}

#[test]
fn omit_header() {
    let out = run(
        &["-t"],
        b"one\ttwo\nthree\x07\nfour\x08\x08xx\n\xe3\x81\x82\nfive\n",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout,
        b"one\ttwo\nthree\x07\nfour\x08\x08xx\n\xe3\x81\x82\nfive\n".to_vec()
    );
}

#[test]
fn columns_down() {
    let out = run(&["-3", "-t"], b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n17\n18\n19\n20\n21\n22\n23\n24\n25\n26\n27\n28\n29\n30\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"1\t\t\t11\t\t\t21\n2\t\t\t12\t\t\t22\n3\t\t\t13\t\t\t23\n4\t\t\t14\t\t\t24\n5\t\t\t15\t\t\t25\n6\t\t\t16\t\t\t26\n7\t\t\t17\t\t\t27\n8\t\t\t18\t\t\t28\n9\t\t\t19\t\t\t29\n10\t\t\t20\t\t\t30\n".to_vec());
}

#[test]
fn columns_across() {
    let out = run(&["-3", "-a", "-t", "-w", "30"], b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n17\n18\n19\n20\n21\n22\n23\n24\n25\n26\n27\n28\n29\n30\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"1\t  2\t    3\n4\t  5\t    6\n7\t  8\t    9\n10\t  11\t    12\n13\t  14\t    15\n16\t  17\t    18\n19\t  20\t    21\n22\t  23\t    24\n25\t  26\t    27\n28\t  29\t    30\n".to_vec());
}

#[test]
fn columns_short_page() {
    let out = run(&["-2", "-l", "12", "-D", "D"], b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n17\n18\n19\n20\n21\n22\n23\n24\n25\n26\n27\n28\n29\n30\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"\n\nD                                                                 Page 1\n\n\n1\t\t\t\t    3\n2\t\t\t\t    4\n\n\n\n\n\n\n\nD                                                                 Page 2\n\n\n5\t\t\t\t    7\n6\t\t\t\t    8\n\n\n\n\n\n\n\nD                                                                 Page 3\n\n\n9\t\t\t\t    11\n10\t\t\t\t    12\n\n\n\n\n\n\n\nD                                                                 Page 4\n\n\n13\t\t\t\t    15\n14\t\t\t\t    16\n\n\n\n\n\n\n\nD                                                                 Page 5\n\n\n17\t\t\t\t    19\n18\t\t\t\t    20\n\n\n\n\n\n\n\nD                                                                 Page 6\n\n\n21\t\t\t\t    23\n22\t\t\t\t    24\n\n\n\n\n\n\n\nD                                                                 Page 7\n\n\n25\t\t\t\t    27\n26\t\t\t\t    28\n\n\n\n\n\n\n\nD                                                                 Page 8\n\n\n29\t\t\t\t    30\n\n\n\n\n\n\n".to_vec());
}

#[test]
fn double_space() {
    let out = run(&["-d", "-t"], b"a\nb\nc\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"a\n\nb\n\nc\n\n".to_vec());
}

#[test]
fn number_lines() {
    let out = run(&["-n", "-t"], b"a\nb\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"    1\ta\n    2\tb\n".to_vec());
}

#[test]
fn number_lines_sep() {
    let out = run(&["-n:3", "-N", "98", "-t"], b"a\nb\nc\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b" 98:a\n 99:b\n100:c\n".to_vec());
}

#[test]
fn number_columns() {
    let out = run(
        &["-2", "-n", "-t", "-w", "40"],
        b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"    1\t1\t    \t6   6\n    2\t2\t    \t7   7\n    3\t3\t    \t8   8\n    4\t4\t    \t9   9\n    5\t5\t       10   10\n".to_vec());
}

#[test]
fn indent() {
    let out = run(&["-o", "3", "-t"], b"a\n\tb\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"   a\n   \tb\n".to_vec());
}

#[test]
fn expand_tabs() {
    let out = run(&["-e:4", "-t"], b"a:b\tc\n::x\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"a   b   c\n        x\n".to_vec());
}

#[test]
fn output_tabs() {
    let out = run(&["-i", "-t"], b"a               b\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"a\t\tb\n".to_vec());
}

#[test]
fn show_control() {
    let out = run(
        &["-c", "-t"],
        b"one\ttwo\nthree\x07\nfour\x08\x08xx\n\xe3\x81\x82\nfive\n",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout,
        b"one\ttwo\nthree^G\nfour^H^Hxx\n\\343\\201\\202\nfive\n".to_vec()
    );
}

#[test]
fn show_nonprinting() {
    let out = run(
        &["-v", "-t"],
        b"one\ttwo\nthree\x07\nfour\x08\x08xx\n\xe3\x81\x82\nfive\n",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout,
        b"one\ttwo\nthree\\007\nfour\\010\\010xx\n\\343\\201\\202\nfive\n".to_vec()
    );
}

#[test]
fn form_feed() {
    let out = run(&["-f", "-D", "D", "-l", "20"], b"a\n\x0cb\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"\n\nD                                                                 Page 1\n\n\na\n\x0c\n\nD                                                                 Page 2\n\n\nb\n\x0c".to_vec());
}

#[test]
fn input_ff_omit_header() {
    let out = run(&["-t"], b"a\n\x0cb\n\x0c");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"a\n\x0cb\n\x0c".to_vec());
}

#[test]
fn input_ff_omit_pagination() {
    let out = run(&["-T"], b"a\n\x0cb\n\x0c");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"a\nb\n".to_vec());
}

#[test]
fn pages() {
    let out = run(&["+2:3", "-l", "13", "-D", "D"], b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n17\n18\n19\n20\n21\n22\n23\n24\n25\n26\n27\n28\n29\n30\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"\n\nD                                                                 Page 2\n\n\n4\n5\n6\n\n\n\n\n\n\n\nD                                                                 Page 3\n\n\n7\n8\n9\n\n\n\n\n\n".to_vec());
}

#[test]
fn pages_long() {
    let out = run(&["--pages=4", "-l", "13", "-D", "D"], b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n17\n18\n19\n20\n21\n22\n23\n24\n25\n26\n27\n28\n29\n30\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"\n\nD                                                                 Page 4\n\n\n10\n11\n12\n\n\n\n\n\n\n\nD                                                                 Page 5\n\n\n13\n14\n15\n\n\n\n\n\n\n\nD                                                                 Page 6\n\n\n16\n17\n18\n\n\n\n\n\n\n\nD                                                                 Page 7\n\n\n19\n20\n21\n\n\n\n\n\n\n\nD                                                                 Page 8\n\n\n22\n23\n24\n\n\n\n\n\n\n\nD                                                                 Page 9\n\n\n25\n26\n27\n\n\n\n\n\n\n\nD                                                                Page 10\n\n\n28\n29\n30\n\n\n\n\n\n".to_vec());
}

#[test]
fn page_count_exceeded() {
    let out = run(&["+20", "-l", "13"], b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n17\n18\n19\n20\n21\n22\n23\n24\n25\n26\n27\n28\n29\n30\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"pr: starting page number 20 exceeds page count 11\n".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"".to_vec());
}

#[test]
fn sep_string() {
    let out = run(&["-3", "-S | ", "-t", "-w", "30"], b"1\n2\n3\n4\n5\n6\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"1\t | 3\t    | 5\n2\t | 4\t    | 6\n".to_vec());
}

#[test]
fn join_lines() {
    let out = run(
        &["-3", "-J", "-t"],
        b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nb\nc\nd\n",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout,
        b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\tc\td\nb\n".to_vec()
    );
}

#[test]
fn old_s() {
    let out = run(&["-2", "-s", "-t"], b"a\nb\nc\nd\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"a\tc\nb\td\n".to_vec());
}

#[test]
fn old_s_char_w() {
    let out = run(&["-2", "-s:", "-w", "10", "-t"], b"abcdefghij\nb\nc\nd\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"abcd:c\nb   :d\n".to_vec());
}

#[test]
fn old_w() {
    let out = run(&["-w", "5", "-t"], b"abcdefghij\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"abcdefghij\n".to_vec());
}

#[test]
fn page_width() {
    let out = run(&["-W", "5", "-t"], b"abcdefghij\nxy\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"abcde\nxy\n".to_vec());
}

#[test]
fn short_length() {
    let out = run(&["-l", "5"], b"a\nb\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"a\nb\n".to_vec());
}

#[test]
fn nonl_nul() {
    let out = run(&["-t"], b"a\x00b\nlast");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"a\x00b\nlast\n".to_vec());
}

#[test]
fn header_utf8() {
    let out = run(&["-h", "日本", "-D", "日", "-l", "11"], b"x\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stderr,
        b"".to_vec(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"\n\n\xe6\x97\xa5                              \xe6\x97\xa5\xe6\x9c\xac                              Page 1\n\n\nx\n\n\n\n\n\n".to_vec());
}

#[test]
fn merge() {
    let dir = merge_dir("merge");
    let out = run_in(&dir, &["-m", "-t", "a", "b"], b"", "C");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stdout,
        b"a1\t\t\t\t    b1\na2\t\t\t\t    \na3\t\t\t\t    \n".to_vec()
    );
}

#[test]
fn merge_numbered() {
    let dir = merge_dir("merge_numbered");
    let out = run_in(&dir, &["-m", "-n", "-t", "-S:", "a", "b"], b"", "C");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stdout,
        b"    1\ta1\t\t\t       :b1\n    2\ta2\t\t\t       :\n    3\ta3\t\t\t       :\n".to_vec()
    );
}

#[test]
fn merge_ff() {
    let dir = merge_dir("merge_ff");
    let out = run_in(&dir, &["-m", "-t", "a", "c"], b"", "C");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stdout,
        b"a1\t\t\t\t    c1\na2\t\t\t\t    \na3\t\t\t\t    \n\x0c\t\t\t\t    c2\n\t\t\t\t    c3\n"
            .to_vec()
    );
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    let dir = std::env::temp_dir().join(format!("fsh-pr-y2038-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("f"), "x\n").unwrap();
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(dir.join("f"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    let out = run_in(&dir, &["-D", "%Y", "f"], b"", "C");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("\n\n2042 "), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}
