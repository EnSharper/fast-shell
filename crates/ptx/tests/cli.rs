//! `ptx` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `ptx` の出力に合わせている。

use fsh_testutil::{stderr_of, workdir};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_ptx");

const TRY: &str = "Try 'ptx --help' for more information.\n";

fn run_env(dir: &Path, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("LC_CTYPE")
        .env_remove("LANG")
        .env_remove("POSIXLY_CORRECT")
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
    // 出力が大きくても詰まらないよう、別スレッドで書き込む
    let writer = std::thread::spawn(move || {
        let _ = pipe.write_all(&data);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

/// 標準入力から読み、標準出力を返す (終了コード 0 を確認する)。
fn ptx(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = run_env(Path::new("."), args, stdin, &[]);
    assert_eq!(out.status.code(), Some(0), "{:?}", stderr_of(&out));
    assert!(out.stderr.is_empty(), "{:?}", stderr_of(&out));
    out.stdout
}

/// 存在しないファイルのエラーの文言 (OS による。Unix の ENOENT・Windows の ERROR_FILE_NOT_FOUND)。
fn enoent() -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

/// 失敗を確認し、標準エラーを返す。
fn ptx_err(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let out = run_env(dir, args, b"", env);
    assert_eq!(out.status.code(), Some(1));
    stderr_of(&out)
}

#[test]
fn default_sentences() {
    assert_eq!(
        ptx(&[], b"The cat sat. The dog ran!  A bird flew\n"),
        b"                                       A bird flew\n                                       The cat sat. The dog ran!\n                        The cat sat.   The dog ran!\n                                   A   bird flew\n                                 The   cat sat. The dog ran!\n                    The cat sat. The   dog ran!\n                              A bird   flew\n                The cat sat. The dog   ran!\n                             The cat   sat. The dog ran!\n"
    );
}

#[test]
fn traditional_roff() {
    assert_eq!(
        ptx(&["-G"], b"The cat sat. The dog ran!  A bird flew\n"),
        b".xx \"\" \"The cat sat. The dog ran!\" \"A bird flew\" \"\"\n.xx \"flew\" \"\" \"The cat sat. The dog ran!  A bird\" \"\"\n.xx \"\" \"The cat sat.\" \"The dog ran!  A bird flew\" \"\"\n.xx \"\" \"The cat sat. The dog ran!  A\" \"bird flew\" \"\"\n.xx \"flew\" \"The\" \"cat sat. The dog ran!  A bird\" \"\"\n.xx \"\" \"The cat sat. The\" \"dog ran!  A bird flew\" \"\"\n.xx \"\" \"The cat sat. The dog ran!  A bird\" \"flew\" \"\"\n.xx \"\" \"The cat sat. The dog\" \"ran!  A bird flew\" \"\"\n.xx \"\" \"The cat\" \"sat. The dog ran!  A bird flew\" \"\"\n"
    );
}

#[test]
fn tex_escapes() {
    assert_eq!(
        ptx(&["-T", "-w", "60"], b"Cost $5 & 10% #1 a_b {x} back\\slash\n"),
        b"\\xx {back\\backslash{}slash}{}{Cost}{ \\$5 \\& 10\\% \\#1 a\\_b $\\{$x$\\}$}{}\n\\xx {}{Cost \\$5 \\& 10\\% \\#1}{a}{\\_b $\\{$x$\\}$ back\\backslash{}slash}{}\n\\xx {}{Cost \\$5 \\& 10\\% \\#1 a\\_}{b}{ $\\{$x$\\}$ back\\backslash{}slash}{}\n\\xx {}{Cost \\$5 \\& 10\\% \\#1 a\\_b $\\{$x$\\}$}{back}{\\backslash{}slash}{}\n\\xx {}{\\$5 \\& 10\\% \\#1 a\\_b $\\{$x$\\}$ back\\backslash{}}{slash}{}{Cost}\n\\xx {}{Cost \\$5 \\& 10\\% \\#1 a\\_b $\\{$}{x}{$\\}$ back\\backslash{}slash}{}\n"
    );
}

#[test]
fn roff_quotes_and_macro() {
    assert_eq!(
        ptx(&["-O", "-M", "idx"], b"say \"hi\" there\n"),
        b".idx \"\" \"say \"\"\" \"hi\"\" there\" \"\"\n.idx \"\" \"\" \"say \"\"hi\"\" there\" \"\"\n.idx \"\" \"say \"\"hi\"\"\" \"there\" \"\"\n"
    );
}

#[test]
fn ignore_case_sort() {
    assert_eq!(
        ptx(&["-f"], b"b B a A c\n"),
        b"                                 b B   a A c\n                               b B a   A c\n                                       b B a A c\n                                   b   B a A c\n                             b B a A   c\n"
    );
}

#[test]
fn byte_sort() {
    assert_eq!(
        ptx(&[], b"b B a A c\n"),
        b"                               b B a   A c\n                                   b   B a A c\n                                 b B   a A c\n                                       b B a A c\n                             b B a A   c\n"
    );
}

#[test]
fn input_references() {
    assert_eq!(
        ptx(&["-r", "-w", "40"], b"r1 alpha beta\nr2 gamma\n"),
        b"r1                    alpha beta\nr1            alpha   beta\nr2                    gamma\n"
    );
}

#[test]
fn right_side_refs() {
    assert_eq!(
        ptx(&["-r", "-R", "-w", "40"], b"r1 alpha beta\nr2 gamma\n"),
        b"                    alpha beta             r1\n            alpha   beta                   r1\n                    gamma                  r2\n"
    );
}

#[test]
fn truncation_flag() {
    assert_eq!(
        ptx(&["-F", "...", "-w", "30"], b"The cat sat. The dog ran!  A bird flew\n"),
        b"                  A bird...\n                  The cat...\n        ...sat.   The dog...\n              A   bird flew\n            The   cat sat....\n       .... The   dog ran!\n         A bird   flew\n         ...dog   ran!\n         ...cat   sat. The...\n"
    );
}

#[test]
fn empty_truncation() {
    assert_eq!(
        ptx(&["-F", "", "-w", "30"], b"The cat sat. The dog ran!  A bird flew\n"),
        b"                  A bird flew\n   The dog        The cat sat.\n   The cat sat.   The dog ran!\n              A   bird flew\n   dog      The   cat sat. The\n   cat sat. The   dog ran!    The\n         A bird   flew\n   sat. The dog   ran!        cat\n        The cat   sat. The dog\n"
    );
}

#[test]
fn word_regexp() {
    assert_eq!(
        ptx(&["-W", "[a-z]+", "-w", "40"], b"The cat sat. The dog ran!  A bird flew\n"),
        b"                   A   bird flew\n   ran!          The   cat sat. The dog\n     he cat sat. The   dog ran!           T\n              A bird   flew\n   dog ran!        T   he cat sat. The\n      The cat sat. T   he dog ran!\n        sat. The dog   ran!         The cat\n             The cat   sat. The dog ran!\n"
    );
}

#[test]
fn gap_and_width() {
    assert_eq!(
        ptx(&["-g", "1", "-w", "20"], b"The cat sat. The dog ran!  A bird flew\n"),
        b" flew      A bird\n sat./     The cat\n     /sat. The dog/\n flew    A bird\n       The cat sat./\n    /. The dog ran!\n    A bird flew\n   The dog ran!    /.\n   The cat sat. The/\n"
    );
}

#[test]
fn sentence_regexp_newline() {
    assert_eq!(
        ptx(&["-S", "\\n"], b"one two\nthree\n"),
        b"                                       one two\n                                       three\n                                 one   two\n"
    );
}

#[test]
fn no_sentence() {
    assert_eq!(
        ptx(&["-S", ""], b"one. two\nthree\n"),
        b"                                       one. two three\n                            one. two   three\n                                one.   two three\n"
    );
}

#[test]
fn no_trailing_newline() {
    assert_eq!(
        ptx(&[], b"alpha beta"),
        b"                                       alpha beta\n                               alpha   beta\n"
    );
}

#[test]
fn utf8_bytes() {
    assert_eq!(
        ptx(&[], b"caf\xc3\xa9 \xe6\x97\xa5\xe6\x9c\xac na\xc3\xafve\x0a"),
        b"                                       caf\xc3\xa9 \xe6\x97\xa5\xe6\x9c\xac na\xc3\xafve\n                        caf\xc3\xa9 \xe6\x97\xa5\xe6\x9c\xac   na\xc3\xafve\n                   caf\xc3\xa9 \xe6\x97\xa5\xe6\x9c\xac na\xc3\xaf   ve\n"
    );
}

#[test]
fn invalid_numbers() {
    let dir = workdir!("invalid-numbers");
    assert_eq!(
        ptx_err(&dir, &["-w", "0"], &[]),
        "ptx: invalid line width: '0'\n"
    );
    assert_eq!(
        ptx_err(&dir, &["-g", "x"], &[]),
        "ptx: invalid gap width: 'x'\n"
    );
}

#[test]
fn usage_errors() {
    let dir = workdir!("usage-errors");
    assert_eq!(
        ptx_err(&dir, &["--format=x"], &[]),
        format!(
            "ptx: invalid argument 'x' for '--format'\nValid arguments are:\n  - 'roff'\n  - 'tex'\n{TRY}"
        )
    );
    assert_eq!(
        ptx_err(&dir, &["--bogus"], &[]),
        format!("ptx: unrecognized option '--bogus'\n{TRY}")
    );
    assert_eq!(
        ptx_err(&dir, &["-G", "a", "b", "c"], &[]),
        format!("ptx: extra operand 'c'\n{TRY}")
    );
    // 伝統モードの 2 つ目のオペランド (出力ファイル) は、余分なオペランドの判定より前に作る
    assert!(dir.join("b").exists());
}

#[test]
fn regex_errors() {
    let dir = workdir!("regex-errors");
    assert_eq!(
        ptx_err(&dir, &["-S", "["], &[]),
        "ptx: Invalid regular expression (for regexp '[')\n"
    );
    assert_eq!(
        ptx_err(&dir, &["-W", "\\("], &[("LC_ALL", "C.UTF-8")]),
        "ptx: Unmatched ( or \\( (for regexp \u{2018}\\\\(\u{2019})\n"
    );
    // 文の区切りが探索の開始位置で一致する (空行を区切る `\n`)
    let out = run_env(&dir, &["-G"], b"x\n\ny\n", &[]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "ptx: error: regular expression has a match of length zero: '\\n'\n"
    );
}

#[test]
fn missing_file() {
    let dir = workdir!("missing-file");
    assert_eq!(
        ptx_err(&dir, &["nonexist"], &[]),
        format!("ptx: nonexist: {}\n", enoent())
    );
    assert_eq!(
        ptx_err(&dir, &["-i", "nonexist"], &[]),
        format!("ptx: nonexist: {}\n", enoent())
    );
}

#[test]
fn auto_references_multiple_files() {
    let dir = workdir!("auto-references");
    std::fs::write(dir.join("f1"), b"a\nb\n").unwrap();
    std::fs::write(dir.join("f2"), b"c d\n").unwrap();
    let out = run_env(&dir, &["-A", "f1", "-", "f2"], b"c d\n", &[]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stdout,
        concat!(
            "f1:1:                                  a b\n",
            "f1:2:                              a   b\n",
            ":1:                                    c d\n",
            "f2:1:                                  c d\n",
            ":1:                                c   d\n",
            "f2:1:                              c   d\n"
        )
        .as_bytes()
    );
    let out = run_env(&dir, &["-A", "-R", "-w", "30", "f1", "f2"], b"", &[]);
    assert_eq!(
        out.stdout,
        concat!(
            "               a b               f1:1\n",
            "           a   b                 f1:2\n",
            "               c d               f2:1\n",
            "           c   d                 f2:1\n"
        )
        .as_bytes()
    );
}

#[test]
fn ignore_and_only_files() {
    let dir = workdir!("word-files");
    std::fs::write(dir.join("ign"), b"the\na\n\n").unwrap();
    std::fs::write(dir.join("only"), b"CAT\ndog\n").unwrap();
    let input = b"The cat and a dog\n";
    // 大文字・小文字を区別するので `The` は残る
    let out = run_env(&dir, &["-i", "ign", "-w", "40"], input, &[]);
    assert_eq!(
        out.stdout,
        concat!(
            "                       The cat and a dog\n",
            "             The cat   and a dog\n",
            "                 The   cat and a dog\n",
            "       The cat and a   dog\n"
        )
        .as_bytes()
    );
    // -f は語の表の照合にも効く
    let out = run_env(&dir, &["-f", "-o", "only", "-w", "40"], input, &[]);
    assert_eq!(
        out.stdout,
        b"                 The   cat and a dog\n       The cat and a   dog\n"
    );
}

#[test]
fn traditional_output_file() {
    let dir = workdir!("output-file");
    std::fs::write(dir.join("in"), b"one two\n").unwrap();
    let out = run_env(&dir, &["-G", "in", "out"], b"", &[]);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty());
    assert_eq!(
        std::fs::read(dir.join("out")).unwrap(),
        b".xx \"\" \"\" \"one two\" \"\"\n.xx \"\" \"one\" \"two\" \"\"\n"
    );
}

#[test]
fn posixly_correct_stops_at_operand() {
    let dir = workdir!("posixly-correct");
    assert_eq!(
        ptx_err(&dir, &["x", "-G"], &[("POSIXLY_CORRECT", "1")]),
        format!("ptx: x: {}\n", enoent())
    );
}

/// 巨大な幅でも 1 行分の空白をまとめて確保せず、出力が流れ始める (読み手が閉じると静かに終わる)。
///
/// `-w` `-g` の上限は `PTRDIFF_MAX` なので、ターゲットの `isize::MAX` を使う。
#[test]
fn huge_widths_stream_output() {
    use std::io::Read;
    let max = isize::MAX.to_string();
    let half = (isize::MAX / 2 + 1).to_string();
    for args in [
        &["-w", max.as_str()][..],
        &["-g", &max],
        &["-A", "-g", &half],
        &["-A", "-R", "-F", "abcdef", "-g", &max],
    ] {
        let mut child = Command::new(BIN)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"abc def\n").unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut head = [0u8; 100];
        stdout.read_exact(&mut head).unwrap();
        drop(stdout);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(out.stderr.is_empty(), "{args:?}: {:?}", stderr_of(&out));
        assert!(head.iter().all(|&c| c == b' ' || c == b':' || c == b'1'));
    }
}

/// 書き込みは成功し、`close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("close_errors");
    std::fs::write(dir.join("in"), "a b\n").unwrap();
    let args = &["-G", "in", "out"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "out", None) else {
        return;
    };
    assert_eq!(out.stderr, "ptx: write error: Input/output error\n");
    assert_eq!(out.code, Some(1));
}

/// 1 行 (`head` の行の後の、改行の無い 100 MiB) を溜めるメモリが足りなければ、それまでの出力を書き出して
/// `memory exhausted` で終わる (GNU の `xalloc_die`)。
#[cfg(target_os = "linux")]
#[test]
fn memory_exhausted() {
    let dir = std::env::temp_dir().join(format!("fsh-ptx-memory-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("big"), "head\n").unwrap();
    let f = std::fs::File::options()
        .write(true)
        .open(dir.join("big"))
        .unwrap();
    f.set_len(100 << 20).unwrap();
    std::fs::write(dir.join("small"), "a\n").unwrap();
    // アドレス空間を 64 MiB までに制限する
    let out = Command::new("sh")
        .args(["-c", "ulimit -v 65536; exec \"$0\" \"$@\"", BIN])
        .args(["big"])
        .env("LC_ALL", "C")
        .current_dir(&dir)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "ptx: big: Cannot allocate memory\n"
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    assert_eq!(out.status.code(), Some(1));
}
