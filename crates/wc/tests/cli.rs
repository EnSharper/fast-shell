//! `wc` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `wc` の出力に合わせている。

use fsh_testutil::{stderr_of, stdout_of, workdir};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_wc");

fn wc_in(dir: &Path, args: &[&str], stdin: &[u8], locale: &str) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("LC_CTYPE")
        .env_remove("LANG")
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 標準入力を読まない場合に書き込みが EPIPE になっても無視する
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().unwrap()
}

/// 標準入力から読み、(標準出力, 終了コード) を返す。
fn wc_stdin(args: &[&str], stdin: &[u8], locale: &str) -> (String, i32) {
    let out = wc_in(Path::new("."), args, stdin, locale);
    (
        String::from_utf8(out.stdout).unwrap(),
        out.status.code().unwrap(),
    )
}

#[test]
fn default_counts_from_pipe() {
    // パイプ (通常ファイル以外) からの入力は 7 桁で揃える
    assert_eq!(
        wc_stdin(&[], b"hello world\nfoo\n", "C"),
        ("      2       3      16\n".to_owned(), 0)
    );
    assert_eq!(
        wc_stdin(&[], b"", "C"),
        ("      0       0       0\n".to_owned(), 0)
    );
}

#[test]
fn single_count_is_not_padded() {
    assert_eq!(wc_stdin(&["-l"], b"a\nb\nc", "C"), ("2\n".to_owned(), 0));
    assert_eq!(wc_stdin(&["-c"], b"abc", "C"), ("3\n".to_owned(), 0));
}

#[test]
fn counts_are_printed_in_fixed_order() {
    // 指定順に関わらず 行・単語・文字・バイト・最大表示幅 の順
    assert_eq!(
        wc_stdin(&["-Lcmwl"], b"ab cd\n", "C").0,
        "      1       2       6       6       5\n"
    );
}

#[test]
fn words_follow_gnu_rules() {
    let words = |input: &[u8], locale| wc_stdin(&["-w"], input, locale).0;
    assert_eq!(words(b" a  b\tc\n\x0bd\x0ce\rf ", "C"), "6\n");
    // 制御文字は単語を区切らない
    assert_eq!(words(b"a\x01b", "C"), "1\n");
    assert_eq!(words(b"\x01 \x02", "C"), "0\n");
    // UTF-8 ロケールではノーブレークスペース・全角スペースも区切り
    assert_eq!(words("a\u{a0}b\u{3000}c".as_bytes(), "C.UTF-8"), "3\n");
    // C ロケールでは非 ASCII バイトは印字不可 (単語にならない)
    assert_eq!(words("日本 語".as_bytes(), "C"), "0\n");
    assert_eq!(words("日本 語".as_bytes(), "C.UTF-8"), "2\n");
}

#[test]
fn chars_depend_on_locale() {
    let input = "日本語\n".as_bytes();
    assert_eq!(wc_stdin(&["-m"], input, "C").0, "10\n");
    assert_eq!(wc_stdin(&["-m"], input, "C.UTF-8").0, "4\n");
    // 不正なバイトは文字として数えない
    assert_eq!(wc_stdin(&["-m"], b"a\xffb", "C.UTF-8").0, "2\n");
}

#[test]
fn max_line_length() {
    let width = |input: &[u8], locale| wc_stdin(&["-L"], input, locale).0;
    assert_eq!(width(b"a\tb\nabc\n", "C"), "9\n");
    assert_eq!(width(b"abcd\rx\n", "C"), "4\n");
    assert_eq!(width("日本語\n".as_bytes(), "C.UTF-8"), "6\n");
}

#[test]
fn large_input_spanning_buffers() {
    // 読み込みバッファ (256 KiB) をまたぐ入力で、文字が境界で切れても正しく数える
    let unit = "日本語 abc\n";
    let input = unit.repeat(100_000);
    let (out, code) = wc_stdin(&["-lwmc"], input.as_bytes(), "C.UTF-8");
    assert_eq!(code, 0);
    assert_eq!(out, " 100000  200000  800000 1400000\n");
    let (out, _) = wc_stdin(&["-m"], input.as_bytes(), "C.UTF-8");
    assert_eq!(out, "800000\n");
}

#[test]
fn words_in_large_input_with_neutral_bytes() {
    // 64 バイトの塊・読み込みバッファの境界をまたぐ単語と、単語を区切らない制御文字・
    // 0x80 以上のバイトを含む大きな入力 (4 MiB を超えると popcnt 命令を使う版に切り替わる)
    let unit = b"ab\x00cd \x01\x7fz\x80\tq";
    let input = unit.repeat(500_000);
    let mut expected = 0u64;
    let mut in_word = false;
    for &b in &input {
        match b {
            0x21..=0x7e => {
                expected += u64::from(!in_word);
                in_word = true;
            }
            b' ' | 0x09..=0x0d => in_word = false,
            _ => {}
        }
    }
    assert_eq!(wc_stdin(&["-w"], &input, "C").0, format!("{expected}\n"));
    assert_eq!(
        wc_stdin(&["-lw"], &input, "C").0,
        format!("{:7} {expected:7}\n", 0)
    );

    let unit = "日本語 a\u{a0}b\x01c\n";
    let input = unit.repeat(400_000);
    let (out, code) = wc_stdin(&["-lwm"], input.as_bytes(), "C.UTF-8");
    assert_eq!(code, 0);
    assert_eq!(out, " 400000 1200000 4000000\n");
}

/// 64 バイトずつまとめて数える経路 (`-L` 無し。AVX2) と、1 文字ずつ数える経路 (`-L` あり) が一致する。
#[test]
fn large_multibyte_input_matches_general_path() {
    let units: [&[u8]; 4] = [
        "日本語の 文章\u{3000}を数える。\n".as_bytes(),
        "絵文字😀も混ざる\u{a0}text “quoted”\u{2028}\n".as_bytes(),
        b"\xffbroken \xe3\x81 \xed\xa0\x80\xf4\x90\x80\x80\n",
        b"plain ascii text of some length to fill the blocks with, again and again\n",
    ];
    for picks in [&[0][..], &[0, 1], &[0, 1, 3], &[0, 1, 2, 3]] {
        let unit: Vec<u8> = picks.iter().flat_map(|&i| units[i]).copied().collect();
        let mut input = unit.repeat((1 << 20) / unit.len());
        // 途中で切れた文字で終わる
        input.extend_from_slice(b"\xf0\x9f");
        let (fast, _) = wc_stdin(&["-lwmc"], &input, "C.UTF-8");
        let (general, _) = wc_stdin(&["-lwmcL"], &input, "C.UTF-8");
        let fields =
            |s: &str| -> Vec<String> { s.split_whitespace().take(4).map(str::to_owned).collect() };
        assert_eq!(fields(&fast), fields(&general), "{picks:?}");
        let (chars, _) = wc_stdin(&["-m"], &input, "C.UTF-8");
        assert_eq!(chars.trim(), fields(&general)[2], "{picks:?}");
    }
}

#[test]
fn files_and_total() {
    let dir = workdir!("files");
    std::fs::write(dir.join("a.txt"), "hello\nworld foo\n").unwrap();
    std::fs::write(dir.join("b.txt"), "x").unwrap();

    let out = wc_in(&dir, &["a.txt"], b"", "C");
    assert_eq!(stdout_of(&out), " 2  3 16 a.txt\n");

    let out = wc_in(&dir, &["a.txt", "b.txt"], b"", "C");
    assert_eq!(
        stdout_of(&out),
        " 2  3 16 a.txt\n 0  1  1 b.txt\n 2  4 17 total\n"
    );

    let out = wc_in(&dir, &["-l", "a.txt", "-", "b.txt"], b"1\n2\n", "C");
    assert_eq!(
        stdout_of(&out),
        "      2 a.txt\n      2 -\n      0 b.txt\n      4 total\n"
    );

    let out = wc_in(&dir, &["--total=only", "a.txt", "b.txt"], b"", "C");
    assert_eq!(stdout_of(&out), "2 4 17\n");
    let out = wc_in(&dir, &["--total=never", "a.txt", "b.txt"], b"", "C");
    assert_eq!(stdout_of(&out), " 2  3 16 a.txt\n 0  1  1 b.txt\n");
    let out = wc_in(&dir, &["--total=always", "-c", "b.txt"], b"", "C");
    assert_eq!(stdout_of(&out), "1 b.txt\n1 total\n");
}

#[test]
fn bytes_from_regular_stdin_respects_offset() {
    let dir = workdir!("offset");
    let path = dir.join("data.txt");
    std::fs::write(&path, "0123456789").unwrap();
    let mut file = std::fs::File::open(&path).unwrap();
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(3)).unwrap();
    let out = Command::new(BIN)
        .arg("-c")
        .env("LC_ALL", "C")
        .stdin(file)
        .output()
        .unwrap();
    assert_eq!(stdout_of(&out), "7\n");
}

#[test]
fn files0_from() {
    let dir = workdir!("files0");
    std::fs::write(dir.join("a.txt"), "a b\n").unwrap();
    std::fs::write(dir.join("b.txt"), "c\n").unwrap();
    std::fs::write(dir.join("list"), "a.txt\0b.txt\0").unwrap();

    let out = wc_in(&dir, &["--files0-from=list"], b"", "C");
    assert_eq!(stdout_of(&out), "1 2 4 a.txt\n1 1 2 b.txt\n2 3 6 total\n");

    // 一覧をパイプから読む場合は桁揃えしない
    let out = wc_in(&dir, &["-l", "--files0-from=-"], b"a.txt\0b.txt", "C");
    assert_eq!(stdout_of(&out), "1 a.txt\n1 b.txt\n2 total\n");

    std::fs::write(dir.join("list2"), "a.txt\0\0").unwrap();
    let out = wc_in(&dir, &["-l", "--files0-from=list2"], b"", "C");
    assert_eq!(
        stderr_of(&out),
        "wc: list2:2: invalid zero-length file name\n"
    );
    assert_eq!(stdout_of(&out), "1 a.txt\n1 total\n");
    assert_eq!(out.status.code(), Some(1));

    let out = wc_in(&dir, &["--files0-from=-"], b"a.txt\0-\0", "C");
    assert_eq!(
        stderr_of(&out),
        "wc: when reading file names from stdin, no file name of '-' allowed\n"
    );

    let out = wc_in(&dir, &["--files0-from=list", "a.txt"], b"", "C");
    assert_eq!(
        stderr_of(&out),
        "wc: extra operand 'a.txt'\nfile operands cannot be combined with --files0-from\nTry 'wc --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn usage_errors() {
    let out = wc_in(Path::new("."), &["-x"], b"", "C");
    assert_eq!(
        stderr_of(&out),
        "wc: invalid option -- 'x'\nTry 'wc --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());

    let out = wc_in(Path::new("."), &["--bogus"], b"", "C");
    assert_eq!(
        stderr_of(&out),
        "wc: unrecognized option '--bogus'\nTry 'wc --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: wc [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "wc");
}

#[test]
fn empty_file_name() {
    let out = wc_in(Path::new("."), &["-l", ""], b"", "C");
    assert_eq!(stderr_of(&out), "wc: invalid zero-length file name\n");
    assert_eq!(out.status.code(), Some(1));
}

// エラーメッセージの文言は OS (strerror) に依存するため Unix のみで確認する
#[cfg(unix)]
#[test]
fn missing_file_and_directory() {
    let dir = workdir!("errors");
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    std::fs::create_dir(dir.join("sub dir")).unwrap();

    let out = wc_in(&dir, &["nope", "a.txt"], b"", "C");
    assert_eq!(stderr_of(&out), "wc: nope: No such file or directory\n");
    assert_eq!(stdout_of(&out), "1 1 2 a.txt\n1 1 2 total\n");
    assert_eq!(out.status.code(), Some(1));

    // ディレクトリはエラーを出したうえで 0 を出力する (名前はクォートする)
    let out = wc_in(&dir, &["sub dir"], b"", "C");
    assert_eq!(stderr_of(&out), "wc: 'sub dir': Is a directory\n");
    assert_eq!(stdout_of(&out), "      0       0       0 sub dir\n");
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn file_name_with_newline_is_quoted_in_output() {
    let dir = workdir!("newline");
    std::fs::write(dir.join("n\nl.txt"), "x").unwrap();
    let out = wc_in(&dir, &["-c", "n\nl.txt"], b"", "C");
    assert_eq!(stdout_of(&out), "1 'n'$'\\n''l.txt'\n");
}

#[cfg(unix)]
#[test]
fn posixly_correct_disables_permutation() {
    let dir = workdir!("posix");
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    let out = Command::new(BIN)
        .args(["a.txt", "-l"])
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .env("POSIXLY_CORRECT", "1")
        .output()
        .unwrap();
    assert_eq!(stderr_of(&out), "wc: -l: No such file or directory\n");
    assert_eq!(stdout_of(&out), "1 1 2 a.txt\n1 1 2 total\n");
}

#[test]
fn bytes_from_page_aligned_stdin_respects_offset() {
    // サイズがページサイズの倍数のファイルは、末尾付近を実際に読む経路を通る。
    // GNU 9.4 はこの場合にオフセットを二重に数えて 7992 を返す (既知のバグ)。
    let dir = workdir!("offset-aligned");
    let path = dir.join("aligned.bin");
    std::fs::write(&path, vec![b'x'; 8192]).unwrap();
    let mut file = std::fs::File::open(&path).unwrap();
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(100)).unwrap();
    let out = Command::new(BIN)
        .arg("-c")
        .env("LC_ALL", "C")
        .stdin(file)
        .output()
        .unwrap();
    assert_eq!(stdout_of(&out), "8092\n");
}

#[test]
fn files0_from_pipe_is_processed_incrementally() {
    // 一覧をパイプから読む場合、一覧の終わりを待たずに 1 件ずつ出力する
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = workdir!("files0-stream");
    std::fs::write(dir.join("a.txt"), "a b\n").unwrap();
    let mut child = Command::new(BIN)
        .args(["-l", "--files0-from=-"])
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"a.txt\0").unwrap();
    stdin.flush().unwrap();

    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut lines = BufReader::new(stdout).lines();
        tx.send(lines.next().unwrap().unwrap()).unwrap();
        lines.map(Result::unwrap).collect::<Vec<_>>()
    });
    let first = rx.recv_timeout(Duration::from_secs(10));
    // 一覧を閉じてから結果を確認する (失敗時にプロセスが残らないように)
    drop(stdin);
    let rest = reader.join().unwrap();
    child.wait().unwrap();
    assert_eq!(first.as_deref(), Ok("1 a.txt"));
    assert!(rest.is_empty(), "{rest:?}");
}

#[cfg(unix)]
#[test]
fn unnamed_stdin_error_is_reported_as_standard_input() {
    let dir = workdir!("stdin-dir");
    let out = Command::new(BIN)
        .arg("-c")
        .env("LC_ALL", "C")
        .stdin(std::fs::File::open(&dir).unwrap())
        .output()
        .unwrap();
    assert_eq!(stderr_of(&out), "wc: 'standard input': Is a directory\n");
    assert_eq!(stdout_of(&out), "0\n");
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(target_os = "linux")]
#[test]
fn write_error_is_reported() {
    let out = Command::new(BIN)
        .arg("-c")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(fsh_testutil::dev_full())
        .output()
        .unwrap();
    assert_eq!(stderr_of(&out), "wc: write error\n");
    assert_eq!(out.status.code(), Some(1));
}

/// `fds` を閉じて `wc args` を起動する (`wc >&-` などに当たる)。
#[cfg(unix)]
fn wc_with_closed(args: &[&str], fds: &'static [i32]) -> Output {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: fork 後の子では close (async-signal-safe) だけを呼び、メモリを確保しない。
    unsafe {
        cmd.pre_exec(move || {
            for &fd in fds {
                libc::close(fd);
            }
            Ok(())
        });
    }
    cmd.output().unwrap()
}

/// 標準出力を閉じて起動すると、GNU と同じく `write error: Bad file descriptor` で失敗する
/// (Rust の起動処理が開き直す `/dev/null` に書いて成功扱いにならない)。
#[cfg(unix)]
#[test]
fn closed_stdout_is_write_error() {
    for args in [&["Cargo.toml"][..], &["--help"], &["--version"]] {
        let out = wc_with_closed(args, &[1]);
        assert_eq!(
            stderr_of(&out),
            "wc: write error: Bad file descriptor\n",
            "{args:?}"
        );
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    }
    // 何も書かなければ成功する (GNU と同じ)
    let out = wc_with_closed(&["--files0-from=/dev/null"], &[1]);
    assert_eq!(stderr_of(&out), "");
    assert_eq!(out.status.code(), Some(0));
}

/// 標準入力を閉じて起動すると、読み込みのエラーになる (`/dev/null` の空の入力として数えない)。
#[cfg(unix)]
#[test]
fn closed_stdin_is_read_error() {
    let out = wc_with_closed(&[], &[0]);
    assert_eq!(
        stderr_of(&out),
        "wc: 'standard input': Bad file descriptor\n"
    );
    assert_eq!(stdout_of(&out), "0 0 0\n");
    assert_eq!(out.status.code(), Some(1));
    // ファイルだけを読むなら影響しない
    let out = wc_with_closed(&["-c", "Cargo.toml"], &[0]);
    assert_eq!(stderr_of(&out), "");
    assert_eq!(out.status.code(), Some(0));
}

/// 写像で読む大きさのテキスト (改行・非 ASCII・塊の境界をまたぐ文字を含む) を作る。
fn large_text(len: usize) -> Vec<u8> {
    let line = "alpha beta\tgamma 日本語 café\u{a0}x\n\u{3000}delta \u{1f600}\n";
    let mut data = line.as_bytes().repeat(len / line.len() + 1);
    data.truncate(len);
    data
}

/// `file` を標準入力にして `wc args` を実行する。
fn wc_file_stdin(file: std::fs::File, args: &[&str], locale: &str) -> String {
    let out = Command::new(BIN)
        .args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
        .stdin(file)
        .output()
        .unwrap();
    assert!(out.status.success());
    stdout_of(&out)
}

/// 大きいファイルを写像で読んだ結果が、パイプから `read` で読んだ結果と同じになる。
#[test]
fn large_file_matches_pipe() {
    use std::io::{Seek, SeekFrom};
    let dir = workdir!("large");
    let data = large_text((3 << 20) + 12_345);
    for len in [1 << 20, (3 << 20) - 1, data.len()] {
        let path = dir.join("f");
        std::fs::write(&path, &data[..len]).unwrap();
        // 途中の位置 (ページの境界でなく、文字の途中) からも読む
        for start in [0, 5, 4099, len - 10] {
            for locale in ["C", "C.UTF-8"] {
                for args in [&["-lwmc"][..], &["-l"], &["-m"], &["-L"]] {
                    let mut file = std::fs::File::open(&path).unwrap();
                    file.seek(SeekFrom::Start(start as u64)).unwrap();
                    let shared = file.try_clone().unwrap();
                    let got = wc_file_stdin(shared, args, locale);
                    // 桁揃えは入力の種類で変わるので、数だけを比べる
                    let (want, _) = wc_stdin(args, &data[start..len], locale);
                    assert!(
                        got.split_whitespace().eq(want.split_whitespace()),
                        "len={len} start={start} {locale} {args:?}: {got} != {want}"
                    );
                    // 標準入力の位置は終わりまで進む (`(wc -l; cat) < f` が何も出さない)
                    if cfg!(unix) {
                        assert_eq!(file.stream_position().unwrap(), len as u64);
                    }
                }
            }
        }
    }
}

/// 写像で読んだ後に外部から SIGBUS が送られたら、GNU と同じくそのシグナルで終了する。
#[cfg(target_os = "linux")]
#[test]
fn external_sigbus_kills() {
    use std::os::unix::process::ExitStatusExt;
    let dir = workdir!("sigbus");
    std::fs::write(dir.join("f"), large_text(4 << 20)).unwrap();
    let mut child = Command::new(BIN)
        .args(["-l", "--files0-from=-"])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // 1 つ目の結果が出たら、次の名前を待っている
    child.stdin.as_mut().unwrap().write_all(b"f\0").unwrap();
    let mut first = [0u8; 1];
    std::io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut first).unwrap();
    // SAFETY: まだ wait していない自分の子プロセスにシグナルを送るだけ。
    let r = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGBUS) };
    assert_eq!(r, 0);
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGBUS));
}

/// 標準入力の位置を共有する複数の `wc` が同時に読んでも、合計はファイル全体の数になる
/// (`(wc -lc & wc -lc; wait) < f`。配分は不定)。
#[cfg(unix)]
#[test]
fn concurrent_readers_share_position() {
    use std::io::Seek;
    let dir = workdir!("concurrent");
    let path = dir.join("f");
    let data = large_text((24 << 20) + 321);
    std::fs::write(&path, &data).unwrap();
    let lines = data.iter().filter(|&&b| b == b'\n').count();
    for _ in 0..10 {
        let mut file = std::fs::File::open(&path).unwrap();
        let children: Vec<_> = (0..3)
            .map(|_| {
                Command::new(BIN)
                    .arg("-lc")
                    .env("LC_ALL", "C")
                    .stdin(file.try_clone().unwrap())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        let mut total = [0; 2];
        for child in children {
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success());
            for (sum, n) in total.iter_mut().zip(stdout_of(&out).split_whitespace()) {
                *sum += n.parse::<usize>().unwrap();
            }
        }
        assert_eq!(total, [lines, data.len()]);
        assert_eq!(file.stream_position().unwrap(), data.len() as u64);
    }
}

/// 大きな入力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。小さい入力では変えない。
#[cfg(target_os = "linux")]
#[test]
fn large_input_grows_the_pipe() {
    let input = b"0123456789abcdef\n".repeat(300_000);
    for args in ["-l", "-w", "-c", "-m", "-L"].map(|a| [a]) {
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

/// 途中で読み込みエラーになると、GNU と同じく、行数だけか行数とバイト数なら 0、それ以外は途中までの数を
/// 表示する。
#[cfg(target_os = "linux")]
#[test]
fn counts_after_a_read_error() {
    let dir = workdir!("read_error");
    std::fs::write(dir.join("f"), "x y\nz\n").unwrap();
    let run = |args: &[&str], locale: &str| {
        // スレーブを閉じた擬似端末のマスターは、書かれた分を読み終わると EIO になる
        let (master, mut slave) = fsh_testutil::open_pty();
        slave.write_all("a b\nc é\n".as_bytes()).unwrap();
        drop(slave);
        let out = Command::new(BIN)
            .args(args)
            .current_dir(&dir)
            .env("LC_ALL", locale)
            .stdin(master)
            .output()
            .unwrap();
        assert_eq!(
            stderr_of(&out),
            "wc: -: Input/output error\n",
            "{args:?} {locale}"
        );
        assert_eq!(out.status.code(), Some(1));
        stdout_of(&out)
    };
    // 端末の出力処理で、改行は 2 バイトになる
    for (option, locale, expected) in [
        ("-l", "C", "      0 -\n      2 f\n      2 total\n"),
        (
            "-lc",
            "C.UTF-8",
            "      0       0 -\n      2       6 f\n      2       6 total\n",
        ),
        // C ロケールの文字数はバイト数と同じ
        (
            "-lm",
            "C",
            "      0       0 -\n      2       6 f\n      2       6 total\n",
        ),
        (
            "-lm",
            "C.UTF-8",
            "      2      10 -\n      2       6 f\n      4      16 total\n",
        ),
        ("-c", "C", "     11 -\n      6 f\n     17 total\n"),
        (
            "-lw",
            "C.UTF-8",
            "      2       4 -\n      2       3 f\n      4       7 total\n",
        ),
    ] {
        assert_eq!(
            run(&[option, "-", "f"], locale),
            expected,
            "{option} {locale}"
        );
    }
    assert_eq!(run(&["-l", "--total=only", "-", "f"], "C"), "2\n");
}
