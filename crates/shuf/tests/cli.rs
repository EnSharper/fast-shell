//! `shuf` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 乱数で決まる出力は、決まった内容の `--random-source` を与えて GNU coreutils 9.4 の
//! `shuf` の出力と比べる。乱数源を与えない場合は出力の性質 (行の集合・行数) を確かめる。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_shuf");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。乱数源のファイル `det` を置く。
fn workdir(name: &str) -> PathBuf {
    let dir = fsh_testutil::workdir!(name);
    std::fs::write(dir.join("det"), det_bytes()).unwrap();
    dir
}

/// 乱数源の内容 (線形合同法で作った 4096 バイト)。
fn det_bytes() -> Vec<u8> {
    lcg_bytes(4096)
}

/// 線形合同法で作った `len` バイト。
fn lcg_bytes(len: usize) -> Vec<u8> {
    let mut x: u64 = 1;
    (0..len)
        .map(|_| {
            x = (x * 1_103_515_245 + 12345) % (1 << 31);
            ((x >> 16) & 0xff) as u8
        })
        .collect()
}

fn run_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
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

/// 成功を確かめて標準出力を返す。
fn ok(dir: &Path, args: &[&str], stdin: &[u8]) -> String {
    let out = run_in(dir, args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    String::from_utf8(out.stdout).unwrap()
}

/// 失敗を確かめて (標準出力, 標準エラー) を返す。
fn fail(dir: &Path, args: &[&str], stdin: &[u8]) -> (String, String) {
    let out = run_in(dir, args, stdin);
    assert_eq!(out.status.code(), Some(1));
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

fn words(s: &str) -> String {
    s.split(['\n', '\0']).collect::<Vec<_>>().join(" ")
}

#[test]
fn random_source_matches_gnu() {
    let d = workdir("gnu");
    let cases: &[(&[&str], &str)] = &[
        (&["-e", "a", "b", "c", "d", "e", "f"], "a e b c f d "),
        (&["-i", "1-10"], "9 6 5 1 8 7 2 4 3 10 "),
        (&["-i", "1-10", "-n", "3"], "9 6 5 "),
        (&["-r", "-n", "8", "-e", "x", "y", "z"], "x x y y z x x z "),
        (&["-r", "-i", "5-7", "-n", "6"], "5 5 6 6 7 5 "),
        (&["-z", "-e", "a", "b", "c"], "a b c "),
        (&["-n", "2", "-e", "a", "b", "c", "d"], "c a "),
        // 疎な方式 (GNU は範囲が大きく -n が小さいとハッシュ表を使う)
        (
            &["-i", "100-300000", "-n", "4"],
            "112870 146516 159047 37529 ",
        ),
    ];
    for (args, expected) in cases {
        let mut a = vec!["--random-source=det"];
        a.extend_from_slice(args);
        assert_eq!(words(&ok(&d, &a, b"")), *expected, "{args:?}");
    }
}

#[test]
fn input_lines_match_gnu() {
    let d = workdir("lines");
    let input = b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10";
    // 改行で終わらない最後の行には改行を補う
    assert_eq!(
        words(&ok(&d, &["--random-source=det"], input)),
        "9 6 5 1 8 7 2 4 3 10 "
    );
    // パイプからの -n は reservoir sampling (乱数の引き方が異なる)
    assert_eq!(
        words(&ok(&d, &["--random-source=det", "-n", "3"], input)),
        "1 4 2 "
    );
    assert_eq!(ok(&d, &["--random-source=det"], b""), "");
}

#[test]
fn random_source_end_of_file() {
    let d = workdir("eof");
    std::fs::write(d.join("det3"), &det_bytes()[..3]).unwrap();
    let (out, err) = fail(
        &d,
        &[
            "--random-source=det3",
            "-r",
            "-n",
            "10",
            "-e",
            "a",
            "b",
            "c",
            "d",
            "e",
        ],
        b"",
    );
    // それまでの出力は書き出してから終了する
    assert_eq!(words(&out), "d e c c b a c e a ");
    assert_eq!(err, "shuf: 'det3': end of file\n");
    // 必要な乱数が 0 バイトなら乱数源を開かない
    assert_eq!(ok(&d, &["--random-source=nofile", "-e"], b""), "");
    assert_eq!(ok(&d, &["--random-source=nofile", "-n", "0"], b"x\n"), "");
    let (_, err) = fail(&d, &["--random-source=nofile", "-e", "a", "b"], b"");
    assert!(err.starts_with("shuf: nofile: "), "{err}");
}

#[test]
fn sparse_reproduces_gnu_bug() {
    // GNU 9.4 の疎な方式 (sparse_swap) は i == j のとき、入れ替え済みでも i を出力する。
    // 本来の順列なら "1 0" だが、GNU は "1 1" を出力する
    let d = workdir("sparse");
    std::fs::write(d.join("rs"), b"\x00\x00\x01\x00\x00").unwrap();
    assert_eq!(
        words(&ok(
            &d,
            &["--random-source=rs", "-i", "0-131071", "-n", "2"],
            b""
        )),
        "1 1 "
    );
}

#[test]
fn reservoir_large_regular_file() {
    // 8 MiB を超える通常ファイルに -n を付けると reservoir sampling になる (パイプと同じ結果)
    let d = workdir("reservoir");
    std::fs::write(d.join("det8m"), lcg_bytes(8 << 20)).unwrap();
    let input: String = (1..=1_300_000).map(|i| format!("{i}\n")).collect();
    assert!(input.len() > 8 << 20);
    std::fs::write(d.join("big"), &input).unwrap();
    let expected = "532547 228108 1053118 448947 481354 ";
    assert_eq!(
        words(&ok(&d, &["--random-source=det8m", "-n", "5", "big"], b"")),
        expected
    );
    assert_eq!(
        words(&ok(
            &d,
            &["--random-source=det8m", "-n", "5"],
            input.as_bytes()
        )),
        expected
    );
}

#[test]
fn reservoir_long_line_from_pipe() {
    // 読み込みの単位 (1 MiB) を超える 2 MiB の行を含む 8 MiB 超の入力を、パイプと通常ファイルで
    // 与えて同じ結果になること (どちらも reservoir sampling)。期待値は GNU の出力
    let d = workdir("longline");
    std::fs::write(d.join("det8m"), lcg_bytes(8 << 20)).unwrap();
    let long = "x".repeat(2 << 20);
    let mut input = String::new();
    for i in 1..=1_000_000 {
        input.push_str(&format!("{i}\n"));
        if i == 500_000 {
            input.push_str(&long);
            input.push('\n');
        }
    }
    assert!(input.len() > 8 << 20);
    std::fs::write(d.join("big"), &input).unwrap();
    let args = ["--random-source=det8m", "-n", "500001"];
    let from_pipe = ok(&d, &args, input.as_bytes());
    let mut file_args = args.to_vec();
    file_args.push("big");
    let from_file = ok(&d, &file_args, b"");
    assert_eq!(from_pipe, from_file);
    let lines: Vec<&str> = from_pipe.lines().collect();
    assert_eq!(lines.len(), 500_001);
    // GNU では 279063 行目が長い行になる
    assert_eq!(lines.iter().position(|l| *l == long), Some(279_062));
}

#[test]
fn reservoir_extra_draw_at_end_of_input() {
    // 入力がちょうど k 行でも、GNU は入力の終わりで乱数をもう 1 回引く
    let d = workdir("extra");
    std::fs::write(d.join("one"), b"x").unwrap();
    let (out, err) = fail(&d, &["--random-source=one", "-n", "5"], b"1\n2\n3\n4\n5\n");
    assert_eq!(out, "");
    assert_eq!(err, "shuf: 'one': end of file\n");
    // k 行に満たなければ引かない
    assert_eq!(
        words(&ok(
            &d,
            &["--random-source=one", "-n", "5"],
            b"1\n2\n3\n4\n"
        )),
        "1 2 3 4 "
    );
}

#[test]
fn properties_without_random_source() {
    let d = workdir("prop");
    let input: String = (1..=1000).map(|i| format!("{i}\n")).collect();
    let mut got: Vec<String> = ok(&d, &[], input.as_bytes())
        .lines()
        .map(str::to_owned)
        .collect();
    got.sort_by_key(|s| s.parse::<u32>().unwrap());
    let expected: Vec<String> = (1..=1000).map(|i| i.to_string()).collect();
    assert_eq!(got, expected);

    let out = ok(&d, &["-n", "10", "-i", "1-1000000"], b"");
    let mut nums: Vec<u32> = out.lines().map(|s| s.parse().unwrap()).collect();
    assert_eq!(nums.len(), 10);
    assert!(nums.iter().all(|&n| (1..=1_000_000).contains(&n)));
    nums.sort_unstable();
    nums.dedup();
    assert_eq!(nums.len(), 10);

    let out = ok(&d, &["-r", "-n", "500", "-e", "a", "b"], b"");
    assert_eq!(out.lines().count(), 500);
    assert!(out.lines().all(|l| l == "a" || l == "b"));
}

#[test]
fn edge_cases() {
    let d = workdir("edge");
    assert_eq!(ok(&d, &["-i", "5-4"], b""), "");
    assert_eq!(ok(&d, &["-e"], b""), "");
    assert_eq!(ok(&d, &["-r", "-n", "0", "-e"], b""), "");
    assert_eq!(fail(&d, &["-r", "-e"], b"").1, "shuf: no lines to repeat\n");
    // -o で入力と同じファイルに書ける (読み終えてから開く)
    std::fs::write(d.join("same"), "1\n2\n3\n").unwrap();
    ok(&d, &["--random-source=det", "-o", "same", "same"], b"");
    assert_eq!(
        std::fs::read_to_string(d.join("same")).unwrap(),
        "1\n2\n3\n"
    );
}

#[test]
fn errors() {
    let d = workdir("errors");
    let cases: &[(&[&str], &str)] = &[
        (&["-i", "5-3"], "shuf: invalid input range: '5-3'\n"),
        (&["-i", "1-2x"], "shuf: invalid input range: '1-2x'\n"),
        (
            &["-i", "1-99999999999999999999"],
            "shuf: invalid input range: '1-99999999999999999999': Value too large for defined data type\n",
        ),
        (&["-i", "1-2", "-i", "1-2"], "shuf: multiple -i options specified\n"),
        (&["-n", "1k"], "shuf: invalid line count: '1k'\n"),
        (&["-o", "a", "-o", "b"], "shuf: multiple output files specified\n"),
        (
            &["--random-source=a", "--random-source=b"],
            "shuf: multiple random sources specified\n",
        ),
        (
            &["-e", "-i", "1-2"],
            "shuf: cannot combine -e and -i options\nTry 'shuf --help' for more information.\n",
        ),
        (
            &["-i", "1-2", "x"],
            "shuf: extra operand 'x'\nTry 'shuf --help' for more information.\n",
        ),
        (
            &["a", "b"],
            "shuf: extra operand 'b'\nTry 'shuf --help' for more information.\n",
        ),
        (
            &["--he"],
            "shuf: option '--he' is ambiguous; possibilities: '--head-count' '--help'\nTry 'shuf --help' for more information.\n",
        ),
    ];
    for (args, expected) in cases {
        assert_eq!(fail(&d, args, b"").1, *expected, "{args:?}");
    }
    let (_, err) = fail(&d, &["nofile"], b"");
    assert!(err.starts_with("shuf: nofile: "), "{err}");
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(BIN, &["--help"], "Usage: shuf [OPTION]... [FILE]\n");
    assert!(
        help.contains(
            "  -i, --input-range=LO-HI   treat each number LO through HI as an input line\n"
        ),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--version"], "shuf");
}

/// 書き込みは成功し、`close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("close_errors");
    let input: Vec<u8> = (0..30000)
        .flat_map(|i| format!("{i}\n").into_bytes())
        .collect();
    std::fs::write(dir.join("in"), input).unwrap();
    let args = &["in", "-o", "out"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "out", None) else {
        return;
    };
    assert_eq!(out.stderr, "shuf: write error: Input/output error\n");
    assert_eq!(out.code, Some(1));
}

/// 大きな入力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。小さい入力では変えない。
#[cfg(target_os = "linux")]
#[test]
fn large_input_grows_the_pipe() {
    let input = b"0123456789abcdef\n".repeat(300_000);
    for args in [&[][..], &["-n", "3"]] {
        for (input, expected) in [(&input[..], 256 << 10), (&input[..17_000], 64 << 10)] {
            let mut cmd = Command::new(BIN);
            cmd.args(args).env("LC_ALL", "C");
            let Some((stdin, _, _)) = fsh_testutil::pipe_capacities(cmd, input) else {
                return;
            };
            assert_eq!(stdin, expected, "{args:?} {}", input.len());
        }
    }
}
