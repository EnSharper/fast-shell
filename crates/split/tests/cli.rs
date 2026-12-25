//! `split` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `split` の出力に合わせている。
//! 出力ファイルはテストごとの一時ディレクトリ (`target/tmp` 以下) に作る。

use fsh_testutil::{stderr_of, workdir};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_split");

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        // --filter のテストのシェルを固定する
        .env("SHELL", "/bin/sh");
    cmd
}

/// 標準入力をパイプで与えて実行する。
fn run_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = command(dir, args)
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

/// 成功することを確認して、作られたファイル (入力ファイル `in` を除く) を返す。
fn split_ok(dir: &Path, args: &[&str], stdin: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let out = run_in(dir, args, stdin);
    assert!(out.stderr.is_empty(), "{}", stderr_of(&out));
    assert_eq!(out.status.code(), Some(0));
    files(dir)
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_name() != "in")
        .map(|e| {
            (
                e.file_name().into_string().unwrap(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

/// `1\n2\n...n\n`
fn numbered_lines(n: usize) -> Vec<u8> {
    (1..=n)
        .flat_map(|i| format!("{i}\n").into_bytes())
        .collect()
}

fn names(map: &BTreeMap<String, Vec<u8>>) -> Vec<&str> {
    map.keys().map(String::as_str).collect()
}

fn sizes(map: &BTreeMap<String, Vec<u8>>) -> Vec<usize> {
    map.values().map(Vec::len).collect()
}

/// 使い方の誤りのメッセージ (`Try ...` を含む) と終了コード 1 を確認する。
fn assert_usage(args: &[&str], msg: &str) {
    let dir = workdir!("usage");
    let out = run_in(&dir, args, b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        format!("split: {msg}\nTry 'split --help' for more information.\n")
    );
}

fn assert_fatal(args: &[&str], msg: &str) {
    let dir = workdir!("fatal");
    let out = run_in(&dir, args, b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_of(&out), format!("split: {msg}\n"));
}

#[test]
fn default_is_1000_lines() {
    let dir = workdir!("default");
    let input = numbered_lines(2500);
    let f = split_ok(&dir, &[], &input);
    assert_eq!(names(&f), ["xaa", "xab", "xac"]);
    assert_eq!(f["xaa"], numbered_lines(1000));
    assert_eq!(f.values().flatten().copied().collect::<Vec<u8>>(), input);
}

#[test]
fn lines_and_obsolete_number() {
    let dir = workdir!("lines");
    let f = split_ok(&dir, &["-l", "3", "-", "p"], b"1\n2\n3\n4\n5");
    assert_eq!(names(&f), ["paa", "pab"]);
    assert_eq!(f["pab"], b"4\n5");

    let dir = workdir!("obsolete");
    let f = split_ok(&dir, &["-2"], b"1\n2\n3\n");
    assert_eq!(sizes(&f), [4, 2]);
    // 別の要素の数字は前の数を捨てる
    let dir = workdir!("obsolete2");
    let f = split_ok(&dir, &["-12", "-1"], b"1\n2\n3\n");
    assert_eq!(sizes(&f), [2, 2, 2]);
}

#[test]
fn bytes() {
    let dir = workdir!("bytes");
    let f = split_ok(&dir, &["-b", "4"], b"0123456789");
    assert_eq!(names(&f), ["xaa", "xab", "xac"]);
    assert_eq!(f["xac"], b"89");
    // 大きな通常ファイル (カーネル内コピーの経路)
    let dir = workdir!("bytes-file");
    let input: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    fs::write(dir.join("in"), &input).unwrap();
    let f = split_ok(&dir, &["-b", "100K", "in"], b"");
    assert_eq!(sizes(&f), [102_400, 102_400, 95_200]);
    assert_eq!(f.values().flatten().copied().collect::<Vec<u8>>(), input);
}

#[test]
fn line_bytes() {
    let dir = workdir!("line-bytes");
    let input = b"aaaaaaaaaa\nbb\ncc\ndddd\ne";
    let f = split_ok(&dir, &["-C", "6"], input);
    let got: Vec<&[u8]> = f.values().map(Vec::as_slice).collect();
    assert_eq!(
        got,
        [&b"aaaaaa"[..], b"aaaa\n", b"bb\ncc\n", b"dddd\n", b"e"]
    );
}

#[test]
fn chunks() {
    let input = numbered_lines(10); // 21 バイト
    let dir = workdir!("chunks");
    let f = split_ok(&dir, &["-n", "4"], &input);
    assert_eq!(sizes(&f), [6, 5, 5, 5]);
    let dir = workdir!("chunks-lines");
    let f = split_ok(&dir, &["-n", "l/4"], &input);
    assert_eq!(sizes(&f), [6, 6, 4, 5]);
    let dir = workdir!("chunks-rr");
    let f = split_ok(&dir, &["-n", "r/3"], &input);
    assert_eq!(f["xaa"], b"1\n4\n7\n10\n");
    assert_eq!(f["xac"], b"3\n6\n9\n");
    // 空の入力でも N 個のファイルを作る (-e なら作らない)
    let dir = workdir!("chunks-empty");
    assert_eq!(sizes(&split_ok(&dir, &["-n", "3"], b"")), [0, 0, 0]);
    let dir = workdir!("chunks-elide");
    assert!(split_ok(&dir, &["-n", "3", "-e"], b"").is_empty());
    // 接尾辞の長さは分割数から決まる
    let dir = workdir!("chunks-suffix");
    let f = split_ok(&dir, &["-d", "-n", "101"], b"");
    assert_eq!(f.keys().next().unwrap(), "x000");
}

#[test]
fn chunk_to_stdout() {
    let dir = workdir!("extract");
    let input = numbered_lines(10);
    for (arg, want) in [
        ("2/4", &b"4\n5\n6"[..]),
        ("l/2/4", b"4\n5\n6\n"),
        ("r/2/3", b"2\n5\n8\n"),
    ] {
        let out = run_in(&dir, &["-n", arg], &input);
        assert_eq!(out.stdout, want, "{arg}");
        assert_eq!(out.status.code(), Some(0));
    }
    assert!(files(&dir).is_empty());

    // 通常ファイルの標準入力は現在の位置から数える
    fs::write(dir.join("in"), &input).unwrap();
    let mut file = File::open(dir.join("in")).unwrap();
    file.seek(SeekFrom::Start(11)).unwrap();
    let out = command(&dir, &["-n", "1/2"])
        .stdin(file.try_clone().unwrap())
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"\n7\n8\n");
}

#[test]
fn separator() {
    let dir = workdir!("separator");
    let f = split_ok(&dir, &["-t", "\\0", "-l", "2"], b"a\0b\0c\0d");
    assert_eq!(f["xaa"], b"a\0b\0");
    assert_eq!(f["xab"], b"c\0d");
}

#[test]
fn suffixes() {
    let dir = workdir!("suffix-numeric");
    let f = split_ok(
        &dir,
        &[
            "--numeric-suffixes=8",
            "--additional-suffix=.txt",
            "-l",
            "1",
        ],
        b"a\nb\nc\n",
    );
    assert_eq!(names(&f), ["x08.txt", "x09.txt", "x10.txt"]);
    let dir = workdir!("suffix-hex");
    let f = split_ok(&dir, &["-x", "-a", "3", "-l", "1"], b"a\nb\n");
    assert_eq!(names(&f), ["x000", "x001"]);

    // 接尾辞の長さを自動で伸ばす (xyz の次は xzaaa)
    let dir = workdir!("suffix-widen");
    let f = split_ok(&dir, &["-l", "1"], &numbered_lines(652));
    assert!(f.contains_key("xyz") && f.contains_key("xzaaa") && f.contains_key("xzaab"));

    // -a を指定したら伸ばさない
    let dir = workdir!("suffix-exhausted");
    let out = run_in(&dir, &["-a", "1", "-l", "1"], &numbered_lines(30));
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_of(&out), "split: output file suffixes exhausted\n");
    assert_eq!(files(&dir).len(), 26);
}

#[test]
fn verbose() {
    let dir = workdir!("verbose");
    let out = run_in(&dir, &["--verbose", "-l", "1", "-", "a b"], b"1\n2\n");
    assert_eq!(
        out.stdout,
        b"creating file 'a baa'\ncreating file 'a bab'\n"
    );
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn would_overwrite_input() {
    let dir = workdir!("overwrite");
    fs::write(dir.join("xab"), numbered_lines(10)).unwrap();
    let out = command(&dir, &["-l", "4", "xab"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "split: 'xab' would overwrite input; aborting\n"
    );
    // xaa は作られ、入力は壊さない
    assert_eq!(fs::read(dir.join("xaa")).unwrap(), b"1\n2\n3\n4\n");
    assert_eq!(fs::read(dir.join("xab")).unwrap(), numbered_lines(10));
}

#[test]
fn existing_output_is_truncated() {
    let dir = workdir!("truncate");
    fs::write(dir.join("xaa"), b"old contents that are long").unwrap();
    let f = split_ok(&dir, &["-b", "3"], b"abc");
    assert_eq!(f["xaa"], b"abc");
}

#[test]
fn missing_input() {
    let dir = workdir!("missing");
    let out = command(&dir, &["nonexistent"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let enoent = fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2));
    assert_eq!(
        stderr_of(&out),
        format!("split: cannot open 'nonexistent' for reading: {enoent}\n")
    );
}

#[test]
fn argument_errors() {
    assert_usage(&["-b", "1", "-l", "1"], "cannot split in more than one way");
    assert_usage(&["a", "b", "c"], "extra operand 'c'");
    assert_usage(&["-0"], "invalid number of lines: '0'");
    assert_usage(
        &["-n", "1/2", "--filter=cat"],
        "--filter does not process a chunk extracted to stdout",
    );
    assert_usage(
        &["--additional-suffix=a/b"],
        "invalid suffix 'a/b', contains directory separator",
    );
    assert_usage(
        &["--numeric-suffixes=1a"],
        "'1a': invalid start value for numerical suffix",
    );
    assert_usage(&["-q"], "invalid option -- 'q'");
    assert_fatal(&["-b", "0"], "invalid number of bytes: '0'");
    assert_fatal(&["-l", "1k"], "invalid number of lines: '1k'");
    assert_fatal(&["-n", "3/2"], "invalid chunk number: '3'");
    assert_fatal(&["-n", "x"], "invalid number of chunks: 'x'");
    assert_fatal(
        &["-a", "1", "-n", "30"],
        "the suffix length needs to be at least 2",
    );
    assert_fatal(&["-t", "ab"], "multi-character separator 'ab'");
    assert_fatal(
        &["-a", "-1"],
        "invalid suffix length: '-1': Numerical result out of range",
    );
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(
        BIN,
        &["--help"],
        "Usage: split [OPTION]... [FILE [PREFIX]]\n",
    );
    fsh_testutil::assert_version(BIN, &["--version"], "split");
}

#[cfg(unix)]
#[test]
fn filter() {
    let dir = workdir!("filter");
    let out = command(&dir, &["-l", "2", "--filter=cat > $FILE.out", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            c.stdin.take().unwrap().write_all(b"1\n2\n3\n")?;
            c.wait_with_output()
        })
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let f = files(&dir);
    assert_eq!(names(&f), ["xaa.out", "xab.out"]);
    assert_eq!(f["xab.out"], b"3\n");

    // フィルタの終了コードとシグナル
    let dir = workdir!("filter-exit");
    let out = run_in(&dir, &["--filter=exit 3", "-l", "1"], b"1\n2\n");
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(
        stderr_of(&out),
        "split: with FILE=xaa, exit 3 from command: exit 3\n"
    );
    let out = run_in(&dir, &["--filter=kill -TERM $$"], b"1\n");
    assert_eq!(out.status.code(), Some(128 + 15));
    assert_eq!(
        stderr_of(&out),
        "split: with FILE=xaa, signal TERM from command: kill -TERM $$\n"
    );
    // SIGPIPE で終わったフィルタはエラーにしない
    let out = run_in(
        &dir,
        &["--filter=head -c 1 >/dev/null", "-b", "1M"],
        &[b'x'; 300_000],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr_of(&out));
}

/// 256 KiB を超える通常ファイル (先頭を読み直す経路とカーネル内コピーの経路)。
#[test]
fn chunks_of_large_regular_file() {
    let dir = workdir!("large-chunks");
    let input: Vec<u8> = (0..1_000_003u32).map(|i| (i % 253) as u8).collect();
    fs::write(dir.join("in"), &input).unwrap();
    let f = split_ok(&dir, &["-n", "5", "in"], b"");
    // 1000003 = 5 * 200000 + 3: 最初の 3 個は 1 バイト多い
    assert_eq!(sizes(&f), [200_001, 200_001, 200_001, 200_000, 200_000]);
    assert_eq!(f.values().flatten().copied().collect::<Vec<u8>>(), input);

    for (k, start, end) in [
        (1, 0, 200_001),
        (4, 600_003, 800_003),
        (5, 800_003, 1_000_003),
    ] {
        let out = command(&dir, &["-n", &format!("{k}/5"), "in"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(out.stdout, &input[start..end], "{k}/5");
    }

    // 途中の位置にある標準入力は、その位置からのサイズで分ける
    let mut file = File::open(dir.join("in")).unwrap();
    file.seek(SeekFrom::Start(300_000)).unwrap();
    let out = command(&dir, &["-n", "2/2"]).stdin(file).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    // 残り 700003 バイト: 1 個目が 350002、2 個目が 350001
    assert_eq!(out.stdout, &input[650_002..]);
    let mut file = File::open(dir.join("in")).unwrap();
    file.seek(SeekFrom::Start(300_000)).unwrap();
    let sub = workdir!("large-chunks-offset");
    let out = command(&sub, &["-n", "3"]).stdin(file).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let f = files(&sub);
    assert_eq!(sizes(&f), [233_335, 233_334, 233_334]);
    assert_eq!(
        f.values().flatten().copied().collect::<Vec<u8>>(),
        &input[300_000..]
    );
}

/// ファイル記述子が足りない場合は、閉じて追記で開き直す (`-n r/N`)。
#[cfg(unix)]
#[test]
fn round_robin_reopens_on_emfile() {
    let dir = workdir!("emfile");
    fs::write(dir.join("in"), numbered_lines(1000)).unwrap();
    // 親から受け継いだ記述子が多くても足りなくなるよう、上限に対して十分多くのファイルに分ける
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"ulimit -n 32 && exec "$0" -n r/100 in"#)
        .arg(BIN)
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr_of(&out));
    let f = files(&dir);
    assert_eq!(f.len(), 100);
    // 名前の順 (xaa, xab, ...) は配った順と同じ
    for (i, data) in f.values().enumerate() {
        let want: Vec<u8> = (1..=1000)
            .filter(|n| (n - 1) % 100 == i)
            .flat_map(|n| format!("{n}\n").into_bytes())
            .collect();
        assert_eq!(data, &want, "file {i}");
    }
}

/// `--verbose` の出力先のパイプが閉じられたら、その場で静かに終了する (GNU は SIGPIPE で終了)。
#[cfg(unix)]
#[test]
fn verbose_broken_pipe_stops() {
    let dir = workdir!("verbose-epipe");
    // 表示がパイプの容量 (64 KiB) を超えるようにし、読み側を閉じる前に書き終わらないようにする
    fs::write(dir.join("in"), numbered_lines(10_000)).unwrap();
    let mut child = command(&dir, &["--verbose", "-l", "1", "in"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty(), "{}", stderr_of(&out));
    let n = files(&dir).len();
    assert!(n < 10_000, "{n} files");
}

/// 書き込みは成功し、`close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("close_errors");
    let input: Vec<u8> = (0..30000)
        .flat_map(|i| format!("{i}\n").into_bytes())
        .collect();
    std::fs::write(dir.join("in"), input).unwrap();
    for (args, file, stderr, code) in [
        (
            &["-l", "20000", "in"][..],
            "xaa",
            "split: xaa: Input/output error\n",
            1,
        ),
        (
            &["-l", "20000", "in"][..],
            "xab",
            "split: xab: Input/output error\n",
            1,
        ),
        (
            &["-n", "2", "in"][..],
            "xaa",
            "split: xaa: Input/output error\n",
            1,
        ),
        (
            &["-n", "l/2", "in"][..],
            "xab",
            "split: xab: Input/output error\n",
            1,
        ),
        (
            &["-n", "r/2", "in"][..],
            "xab",
            "split: xab: Input/output error\n",
            1,
        ),
    ] {
        let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, file, None) else {
            return;
        };
        assert_eq!(
            (out.stderr.as_str(), out.code),
            (stderr, Some(code)),
            "{args:?}"
        );
    }
}

/// 1 つのメッセージで送れない大きさの出力は、GNU と同じ単位に分けてソケットへ送る。
#[cfg(target_os = "linux")]
#[test]
fn long_messages() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("long_messages"),
    );
    let path = dir.join("f");
    let data = b"0123456\n".repeat(100_000);
    std::fs::write(&path, &data).expect("write");
    let mut cmd = Command::new(BIN);
    cmd.args(["-n", "1/2"]).arg(&path);
    fsh_testutil::assert_long_messages(&mut cmd, 80_000, &data[..400_000], 128 * 1024);
}

/// 標準入出力の通常ファイルの位置を他のプロセスと共有していても、データが欠けたり重なったりしない。
#[cfg(target_os = "linux")]
#[test]
fn shared_file_offsets() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["-n", "1/1", "-"]);
        cmd
    };
    fsh_testutil::assert_concurrent_writers_keep_data(cmd);
    fsh_testutil::assert_shared_input_is_read_once(cmd);
}
