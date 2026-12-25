//! `sort` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `sort` の出力 (`LC_ALL=C`) に合わせている。

use fsh_testutil::workdir;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_sort");

fn sort_env(dir: &Path, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("LC_CTYPE")
        .env_remove("LC_COLLATE")
        .env_remove("LANG")
        .env_remove("POSIXLY_CORRECT")
        .env_remove("_POSIX2_VERSION")
        .env_remove("TMPDIR")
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

fn sort_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    sort_env(dir, args, stdin, &[])
}

/// 標準入力から読み、終了コード・標準出力・標準エラー出力を確かめる。
#[track_caller]
fn check(args: &[&str], stdin: &[u8], code: i32, stdout: &[u8], stderr: &[u8]) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let out = sort_in(dir, args, stdin);
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(stderr),
        "{args:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(stdout),
        "{args:?}"
    );
    assert_eq!(out.status.code(), Some(code), "{args:?}");
}

/// 行を並べ替えた期待値 (バイト順)。
fn sorted_lines(input: &[u8], unique: bool) -> Vec<u8> {
    let mut lines: Vec<&[u8]> = input
        .split(|&c| c == b'\n')
        .filter(|l| !l.is_empty())
        .collect();
    lines.sort();
    if unique {
        lines.dedup();
    }
    let mut out = Vec::new();
    for l in lines {
        out.extend_from_slice(l);
        out.push(b'\n');
    }
    out
}

#[test]
fn default() {
    check(
        &[],
        b"b\na\nc\nB\n\n10\n9\n",
        0,
        b"\n10\n9\nB\na\nb\nc\n",
        b"",
    );
}

#[test]
fn no_trailing_newline() {
    check(&[], b"b\na", 0, b"a\nb\n", b"");
}

#[test]
fn reverse() {
    check(&["-r"], b"b\na\nc\n", 0, b"c\nb\na\n", b"");
}

#[test]
fn numeric() {
    check(
        &["-n"],
        b"10\n9\n-1\n1.5\n.5\nabc\n-0\n0\n 3\n1e3\n",
        0,
        b"-1\n-0\n0\nabc\n.5\n1e3\n1.5\n 3\n9\n10\n",
        b"",
    );
}

#[test]
fn numeric_reverse_stable() {
    check(
        &["-nrs"],
        b"1 b\n2 a\n1 a\n2 b\n",
        0,
        b"2 a\n2 b\n1 b\n1 a\n",
        b"",
    );
}

/// 数値が等しい行は行全体で比べる。比較用の値に入りきらない桁の多い数値も混ぜる。
#[test]
fn numeric_ties() {
    let input = b"prefix__b\n1.50 z\nprefix__\n1234567890123 b\nprefix__a\n1.5 y\n\
        1234567890124 a\n1234567890123 a\n-0 q\nab\n";
    check(
        &["-n"],
        input,
        0,
        b"-0 q\nab\nprefix__\nprefix__a\nprefix__b\n1.5 y\n1.50 z\n\
        1234567890123 a\n1234567890123 b\n1234567890124 a\n",
        b"",
    );
    check(
        &["-nr"],
        input,
        0,
        b"1234567890124 a\n1234567890123 b\n1234567890123 a\n1.50 z\n1.5 y\n\
        prefix__b\nprefix__a\nprefix__\nab\n-0 q\n",
        b"",
    );
    check(
        &["-n", "-s"],
        input,
        0,
        b"prefix__b\nprefix__\nprefix__a\n-0 q\nab\n1.50 z\n1.5 y\n\
        1234567890123 b\n1234567890123 a\n1234567890124 a\n",
        b"",
    );
    check(
        &["-n", "-u"],
        input,
        0,
        b"prefix__b\n1.50 z\n1234567890123 b\n1234567890124 a\n",
        b"",
    );
    // キーだけを逆順にしても、最後の手段の比較は逆順にならない
    check(
        &["-k1,1nr"],
        b"prefix__b\n2 b\nprefix__a\n2 a\n",
        0,
        b"2 a\n2 b\nprefix__a\nprefix__b\n",
        b"",
    );
}

/// 比較用の値の 64 ビットに入りきらない差と、表記の違う同じ値。
#[test]
fn long_values() {
    let input = b"0.10000000000000000001 b\n0.1 b\n1e-1 a\n-0.1 b\n-0.10000000000000000001 a\n\
        -1e-1 a\n0.1000000000000000000000001 c\n";
    check(
        &["-g"],
        input,
        0,
        b"-0.10000000000000000001 a\n-0.1 b\n-1e-1 a\n0.1 b\n0.1000000000000000000000001 c\n\
        1e-1 a\n0.10000000000000000001 b\n",
        b"",
    );
    check(
        &["-g", "-r"],
        input,
        0,
        b"0.10000000000000000001 b\n1e-1 a\n0.1000000000000000000000001 c\n0.1 b\n-1e-1 a\n\
        -0.1 b\n-0.10000000000000000001 a\n",
        b"",
    );
    check(
        &["-g", "-u"],
        input,
        0,
        b"-0.10000000000000000001 a\n-0.1 b\n0.1 b\n0.10000000000000000001 b\n",
        b"",
    );
    check(
        &["-n"],
        b"18446744073709551615 b\n-18446744073709551614\n18446744073709551614\n\
        18446744073709551615 a\n-18446744073709551615\n123456789012345678902\n\
        123456789012345678901\n",
        0,
        b"-18446744073709551615\n-18446744073709551614\n18446744073709551614\n\
        18446744073709551615 a\n18446744073709551615 b\n123456789012345678901\n\
        123456789012345678902\n",
        b"",
    );
}

/// `-g`・`-h`・`-M` のキーが等しい行は行全体で比べる。
#[test]
fn special_ties() {
    check(
        &["-g"],
        b"zz\n1e1 b\n0.1 b\n10 a\nyy\n0.10 a\nnan z\nnan y\n",
        0,
        b"yy\nzz\nnan y\nnan z\n0.1 b\n0.10 a\n10 a\n1e1 b\n",
        b"",
    );
    check(
        &["-h"],
        b"2K b\n1M\n2.0K a\nzz\n12345678901K b\n12345678901K a\nyy\n",
        0,
        b"yy\nzz\n2.0K a\n2K b\n12345678901K a\n12345678901K b\n1M\n",
        b"",
    );
    let months = b"zz\nJAN b\njan a\nyy\nJan\nFEB\n";
    check(&["-M"], months, 0, b"yy\nzz\nJAN b\nJan\njan a\nFEB\n", b"");
    check(
        &["-Mr"],
        months,
        0,
        b"FEB\njan a\nJan\nJAN b\nzz\nyy\n",
        b"",
    );
}

/// 先頭 8 バイトが同じ行・8 バイト未満の行・末尾が NUL の行の、最後の手段の比較。
#[test]
fn ties_line_prefix() {
    let input = b"samehead2\nab\0\nsamehead\nsamehead1\nab\nabcdefg\nabcdefgh\nabcdefg\0\n\n";
    let sorted = b"\nab\nab\0\nabcdefg\nabcdefg\0\nabcdefgh\nsamehead\nsamehead1\nsamehead2\n";
    check(&["-n"], input, 0, sorted, b"");
    check(&["-g"], input, 0, sorted, b"");
    check(
        &["-nr"],
        input,
        0,
        b"samehead2\nsamehead1\nsamehead\nabcdefgh\nabcdefg\0\nabcdefg\nab\0\nab\n\n",
        b"",
    );
}

/// `-c` でも、キーが等しい行は行全体で比べる (`-s` では比べない)。
#[test]
fn check_ties() {
    check(
        &["-n", "-c"],
        b"ab\nab\0\nsamehead1\nsamehead2\n1 a\n1 b\n",
        0,
        b"",
        b"",
    );
    check(
        &["-n", "-c"],
        b"ab\0\nab\n",
        1,
        b"",
        b"sort: -:2: disorder: ab\n",
    );
    let input = b"samehead2\nsamehead1\n";
    check(
        &["-n", "-c"],
        input,
        1,
        b"",
        b"sort: -:2: disorder: samehead1\n",
    );
    check(&["-n", "-s", "-c"], input, 0, b"", b"");
    check(
        &["-n", "-u", "-c"],
        b"x\ny\n",
        1,
        b"",
        b"sort: -:2: disorder: y\n",
    );
}

/// `-m` でも、キーが等しい行は行全体で比べる (`-s` では入力の順)。
#[test]
fn merge_ties() {
    let dir = workdir!("merge_ties");
    std::fs::write(dir.join("a"), b"b\nsamehead2\n1 b\n").unwrap();
    std::fs::write(dir.join("b"), b"a\nsamehead1\n1 a\n1.00000000000001 a\n").unwrap();
    let merged = |opts: &[&str]| {
        let args: Vec<&str> = opts.iter().copied().chain(["-m", "a", "b"]).collect();
        let out = sort_in(&dir, &args, b"");
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(
        merged(&["-n"]),
        "a\nb\nsamehead1\nsamehead2\n1 a\n1 b\n1.00000000000001 a\n"
    );
    assert_eq!(
        merged(&["-n", "-s"]),
        "b\nsamehead2\na\nsamehead1\n1 b\n1 a\n1.00000000000001 a\n"
    );
    assert_eq!(merged(&["-n", "-u"]), "b\n1 b\n1.00000000000001 a\n");
}

#[test]
fn general_numeric() {
    check(
        &["-g"],
        b"1e3\n-inf\nnan\n0x10\n1.5\nabc\n-nan\ninf\n2\n",
        0,
        b"abc\n-nan\nnan\n-inf\n1.5\n2\n0x10\n1e3\ninf\n",
        b"",
    );
}

#[test]
fn human_numeric() {
    check(
        &["-h"],
        b"1K\n1M\n1023\n2K\n-1G\n0\n1k\n",
        0,
        b"-1G\n0\n1023\n1K\n1k\n2K\n1M\n",
        b"",
    );
}

#[test]
fn month() {
    check(
        &["-M"],
        b"FEB\njan\n  Mar\nxyz\nDecember\n",
        0,
        b"xyz\njan\nFEB\n  Mar\nDecember\n",
        b"",
    );
}

#[test]
fn version() {
    check(
        &["-V"],
        b"a10\na2\na1.0~rc1\na1.0\n.hidden\nfile.tar.gz\nfile.tar\n",
        0,
        b".hidden\na1.0~rc1\na1.0\na2\na10\nfile.tar\nfile.tar.gz\n",
        b"",
    );
}

#[test]
fn key_field() {
    check(
        &["-k2,2"],
        b"x b\ny a\nz c\nw a\n",
        0,
        b"w a\ny a\nx b\nz c\n",
        b"",
    );
}

#[test]
fn key_char() {
    check(
        &["-k1.2,1.3"],
        b"aZb\nbYa\ncXc\n",
        0,
        b"cXc\nbYa\naZb\n",
        b"",
    );
}

#[test]
fn key_numeric_tab() {
    check(
        &["-t,", "-k3n"],
        b"a,b,10\nc,d,9\ne,f,100\ng,h,9\n",
        0,
        b"c,d,9\ng,h,9\na,b,10\ne,f,100\n",
        b"",
    );
}

#[test]
fn key_multiple() {
    check(
        &["-t:", "-k2,2", "-k1,1r"],
        b"a:1\nb:1\nc:0\n",
        0,
        b"c:0\nb:1\na:1\n",
        b"",
    );
}

#[test]
fn key_blank() {
    check(
        &["-k2b,2"],
        b"a   z\nb y\nc  x\n",
        0,
        b"c  x\nb y\na   z\n",
        b"",
    );
}

#[test]
fn fold_case() {
    check(&["-f"], b"b\nA\na\nB\n", 0, b"A\na\nB\nb\n", b"");
}

#[test]
fn dictionary() {
    check(&["-d"], b"b-c\nb,a\n_a\n", 0, b"_a\nb,a\nb-c\n", b"");
}

#[test]
fn ignore_nonprinting() {
    check(&["-i"], b"b\x01a\nab\n", 0, b"ab\nb\x01a\n", b"");
}

#[test]
fn unique() {
    check(&["-u"], b"b\na\nb\na\n", 0, b"a\nb\n", b"");
}

#[test]
fn unique_key() {
    check(&["-u", "-k1,1"], b"a 2\nb 1\na 1\n", 0, b"a 2\nb 1\n", b"");
}

#[test]
fn unique_numeric() {
    check(&["-nu"], b"1\n01\n1.0\n2\n", 0, b"1\n2\n", b"");
}

#[test]
fn zero_terminated() {
    check(&["-z"], b"b\0a\nc\0a\0", 0, b"a\0a\nc\0b\0", b"");
}

#[test]
fn obsolete_key() {
    check(&["+1", "-2"], b"x b\ny a\n", 0, b"y a\nx b\n", b"");
}

/// `-c` は短い行の先頭の値だけで比べる。値に入る長さの前後の行と、NUL を含む行で、乱れを
/// 正しく見つける。
#[test]
fn check_finds_disorder_around_code_length() {
    let mut lines: Vec<Vec<u8>> = Vec::new();
    for tail in [&b""[..], b"\0", b"\0\0", b"b", b"\xff", b"bcdefghijk"] {
        for n in 0..10 {
            lines.push([&b"aaaaaaaaaa"[..n], tail].concat());
        }
    }
    lines.sort();
    lines.dedup();
    let join = |lines: &[Vec<u8>], eol: u8| -> Vec<u8> {
        let mut data = Vec::new();
        for l in lines {
            data.extend_from_slice(l);
            data.push(eol);
        }
        data
    };
    let input = join(&lines, b'\n');
    for args in [
        &["-c"][..],
        &["-c", "-u"],
        &["-c", "-k1"],
        &["-c", "-t,", "-k1,1"],
    ] {
        check(args, &input, 0, b"", b"");
    }
    let reversed: Vec<_> = lines.iter().rev().cloned().collect();
    check(&["-c", "-r"], &join(&reversed, b'\n'), 0, b"", b"");
    for i in 1..lines.len() {
        // i 行目 (0 から) までは正しい順で、その次に 1 つ前の行が来る
        let mut bad = lines[..=i].to_vec();
        bad.push(lines[i - 1].clone());
        let msg = |eol: u8| {
            let mut m = format!("sort: -:{}: disorder: ", i + 2).into_bytes();
            m.extend_from_slice(&lines[i - 1]);
            m.push(eol);
            m
        };
        check(&["-c"], &join(&bad, b'\n'), 1, b"", &msg(b'\n'));
        check(&["-c", "-k1"], &join(&bad, b'\n'), 1, b"", &msg(b'\n'));
        // 等しい行は `-u` のときだけ乱れ
        let mut same = lines[..=i].to_vec();
        same.push(lines[i].clone());
        check(&["-c"], &join(&same, b'\n'), 0, b"", b"");
        check(&["-C", "-u"], &join(&same, b'\n'), 1, b"", b"");
    }
}

#[test]
fn check_disorder() {
    check(&["-c"], b"a\nc\nb\n", 1, b"", b"sort: -:3: disorder: b\n");
}

#[test]
fn check_quiet() {
    check(&["-C"], b"a\nc\nb\n", 1, b"", b"");
}

#[test]
fn check_sorted() {
    check(&["-c"], b"a\nb\n", 0, b"", b"");
}

#[test]
fn check_unique() {
    check(&["-cu"], b"a\na\n", 1, b"", b"sort: -:2: disorder: a\n");
}

#[test]
fn debug() {
    check(
        &["--debug", "-k2n"],
        b"a 10\nb 2\n",
        0,
        b"b 2\n  _\n___\na 10\n  __\n____\n",
        b"sort: text ordering performed using simple byte comparison\nsort: key 1 is numeric and spans multiple fields\nsort: note numbers use '.' as a decimal point in this locale\n",
    );
}

#[test]
fn debug_plain() {
    check(
        &["--debug"],
        b"b\ta\na\n",
        0,
        b"a\n_\nb>a\n___\n",
        b"sort: text ordering performed using simple byte comparison\n",
    );
}

#[test]
fn sort_option() {
    check(&["--sort=numeric"], b"10\n9\n", 0, b"9\n10\n", b"");
}

#[test]
fn bad_sort_option() {
    check(
        &["--sort=foo"],
        b"",
        1,
        b"",
        b"sort: invalid argument 'foo' for '--sort'\nValid arguments are:\n  - 'general-numeric'\n  - 'human-numeric'\n  - 'month'\n  - 'numeric'\n  - 'random'\n  - 'version'\nTry 'sort --help' for more information.\n",
    );
}

#[test]
fn incompatible() {
    check(
        &["-nM"],
        b"",
        2,
        b"",
        b"sort: options '-Mn' are incompatible\n",
    );
}

#[test]
fn bad_key() {
    check(
        &["-k0"],
        b"",
        2,
        b"",
        b"sort: field number is zero: invalid field specification '0'\n",
    );
}

#[test]
fn bad_key_char() {
    check(
        &["-k1.0"],
        b"",
        2,
        b"",
        b"sort: character offset is zero: invalid field specification '1.0'\n",
    );
}

#[test]
fn bad_buffer() {
    check(
        &["-S", "1x"],
        b"",
        2,
        b"",
        b"sort: invalid suffix in -S argument '1x'\n",
    );
}

#[test]
fn bad_option() {
    check(
        &["--foo"],
        b"",
        2,
        b"",
        b"sort: unrecognized option '--foo'\nTry 'sort --help' for more information.\n",
    );
}

#[test]
fn missing_file() {
    // OS のエラーの文面は環境によって異なる (Windows では OS の文言になる)
    let enoent = fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2));
    let stderr = format!("sort: cannot read: nonexistent-file: {enoent}\n");
    check(&["nonexistent-file"], b"", 2, b"", stderr.as_bytes());
}

#[test]
fn check_extra_operand() {
    check(
        &["-c", "a", "b"],
        b"",
        2,
        b"",
        b"sort: extra operand 'b' not allowed with -c\n",
    );
}

#[test]
fn debug_check() {
    check(
        &["-c", "--debug"],
        b"",
        2,
        b"",
        b"sort: options '-c --debug' are incompatible\n",
    );
}

#[test]
fn multichar_tab() {
    check(
        &["-t", "ab"],
        b"",
        2,
        b"",
        b"sort: multi-character tab 'ab'\n",
    );
}

#[test]
fn empty_tab() {
    check(&["-t", ""], b"", 2, b"", b"sort: empty tab\n");
}

#[test]
fn bad_parallel() {
    check(
        &["--parallel=0"],
        b"",
        2,
        b"",
        b"sort: number in parallel must be nonzero\n",
    );
}

#[test]
fn bad_batch_size() {
    check(
        &["--batch-size=1"],
        b"",
        2,
        b"",
        b"sort: invalid --batch-size argument '1'\nsort: minimum --batch-size argument is '2'\n",
    );
}
/// 小さいメモリの上限で一時ファイルを使ったマージになる。
#[test]
fn external_merge() {
    let dir = workdir!("external");
    let input: Vec<u8> = (0..20000u32)
        .flat_map(|i| format!("{}\n", (i * 7919) % 10007).into_bytes())
        .collect();
    for args in [
        &["-S", "1", "-T", "."][..],
        &["-S", "1", "--batch-size=2", "-T", "."],
        &["-S", "1", "-u", "-T", "."],
    ] {
        let out = sort_in(&dir, args, &input);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let unique = args.contains(&"-u");
        assert_eq!(out.stdout, sorted_lines(&input, unique), "{args:?}");
    }
    // 一時ファイルは残らない
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

/// 記述子の上限が低くても、一時ファイルをマージしながら並べ替えられる
/// (開いたままの一時ファイルが上限を超えない)。
#[cfg(unix)]
#[test]
fn external_merge_with_few_descriptors() {
    let dir = workdir!("fewfds");
    let input: Vec<u8> = (0..60000u32)
        .flat_map(|i| format!("{:08}\n", i.wrapping_mul(2_654_435_761) % 1_000_000).into_bytes())
        .collect();
    std::fs::write(dir.join("in"), &input).unwrap();
    let expected = sorted_lines(&input, false);
    // 一時ファイル専用のディレクトリ (名前を残した一時ファイルも、終わったら消えていること)
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    let tmp_is_empty = || std::fs::read_dir(dir.join("tmp")).unwrap().next().is_none();
    // 並行するテストから漏れた記述子があると、使える記述子の数が変わる
    let run = |script: &str| {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script, BIN])
            .current_dir(&dir)
            .env("LC_ALL", "C");
        fsh_testutil::close_inherited_fds(&mut cmd)
            .output()
            .unwrap()
    };
    for (limit, args) in [
        ("20", "-S 10K -T tmp"),
        ("20", "-S 10K -T tmp --batch-size=17"),
        ("12", "-S 10K -T tmp -u"),
    ] {
        let script = format!("ulimit -n {limit} && exec \"$0\" {args} in");
        let out = run(&script);
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            "",
            "ulimit -n {limit}; sort {args}"
        );
        assert_eq!(out.status.code(), Some(0));
        let unique = args.contains("-u");
        let want = if unique {
            sorted_lines(&input, true)
        } else {
            expected.clone()
        };
        assert!(out.stdout == want, "ulimit -n {limit}; sort {args}");
        assert!(tmp_is_empty(), "ulimit -n {limit}; sort {args}");
    }
    let have_gzip = Command::new("sh")
        .args(["-c", "command -v gzip"])
        .output()
        .is_ok_and(|o| o.status.success());
    // -m でも、開けた分ずつマージする (入力の数が記述子の上限よりずっと多くても、
    // 途中の一時ファイルが記述子を持ち続けない)
    for i in 0..200 {
        let part: Vec<u8> = expected
            .split_inclusive(|&c| c == b'\n')
            .skip(i)
            .step_by(200)
            .flatten()
            .copied()
            .collect();
        std::fs::write(dir.join(format!("p{i:03}")), part).unwrap();
    }
    for (limit, args) in [
        ("16", "-m -T tmp p0[0-2]?"),
        ("32", "-m -T tmp p*"),
        ("12", "-m -T tmp --batch-size=3 p0[0-2]?"),
        ("8", "-m -T tmp p0[0-2]?"),
        // 圧縮プログラムを起動できない (記述子を複製できない) ときは圧縮せずに書く
        ("10", "-m -T tmp --compress-program=gzip p0[0-2]?"),
    ] {
        if args.contains("gzip") && !have_gzip {
            continue;
        }
        let script = format!("ulimit -n {limit} && exec \"$0\" {args}");
        let out = run(&script);
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            "",
            "ulimit -n {limit}; sort {args}"
        );
        assert_eq!(out.status.code(), Some(0));
        let want: Vec<u8> = if args.ends_with("p*") {
            expected.clone()
        } else {
            let mut parts = Vec::new();
            for i in 0..30 {
                parts.extend(std::fs::read(dir.join(format!("p{i:03}"))).unwrap());
            }
            sorted_lines(&parts, false)
        };
        assert!(out.stdout == want, "ulimit -n {limit}; sort {args}");
        assert!(tmp_is_empty(), "ulimit -n {limit}; sort {args}");
    }
    // 親から受け継いだ記述子が多くても、残りの記述子だけで進める (GNU と同じ)
    let inherited: String = (3..9).map(|fd| format!(" {fd}</dev/null")).collect();
    for limit in [12, 14, 16, 20, 24] {
        for args in ["-S 10K -T tmp in", "-m -T tmp --batch-size=3 p*"] {
            let out = run(&format!(
                "exec{inherited}; ulimit -n {limit} && exec \"$0\" {args}"
            ));
            let what = format!("ulimit -n {limit}; sort {args} (記述子を 6 個受け継ぐ)");
            assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{what}");
            assert_eq!(out.status.code(), Some(0), "{what}");
            assert!(out.stdout == expected, "{what}");
            assert!(tmp_is_empty(), "{what}");
        }
    }
}

/// 名前を残した一時ファイル (記述子の上限が低いときに作る) は持ち主だけが読め、シグナルで
/// 終了しても残らない。無視されているシグナルは無視のまま。
#[cfg(unix)]
#[test]
fn named_temp_files_are_private_and_removed_on_signals() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};

    /// 標準入力を開いたまま、名前を残した一時ファイルができるまで待つ。
    fn start(dir: &Path, setup: &str) -> (std::process::Child, std::process::ChildStdin) {
        let script =
            format!("umask 000; {setup} ulimit -n 16 && exec \"$0\" -S 10K --parallel=1 -T tmp");
        let mut cmd = Command::new("sh");
        cmd.args(["-c", &script, BIN])
            .current_dir(dir)
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = fsh_testutil::close_inherited_fds(&mut cmd).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input: Vec<u8> = (0..60000u32)
            .flat_map(|i| format!("{:08}\n", i.wrapping_mul(7919) % 100_003).into_bytes())
            .collect();
        stdin.write_all(&input).unwrap();
        let limit = Instant::now() + Duration::from_secs(60);
        while std::fs::read_dir(dir.join("tmp")).unwrap().count() < 3 {
            assert!(Instant::now() < limit, "名前を残した一時ファイルができない");
            std::thread::sleep(Duration::from_millis(10));
        }
        (child, stdin)
    }
    let kill = |child: &std::process::Child, sig: &str| {
        let st = Command::new("sh")
            .args(["-c", "kill -\"$0\" \"$1\"", sig, &child.id().to_string()])
            .status()
            .unwrap();
        assert!(st.success());
    };

    let dir = workdir!("named_temps");
    let tmp = dir.join("tmp");
    std::fs::create_dir(&tmp).unwrap();
    for (sig, num) in [("TERM", 15), ("HUP", 1), ("INT", 2), ("QUIT", 3)] {
        // テストの起動元が無視していることがあるので、対象のシグナルを既定に戻せない場合は飛ばす
        let ignored = Command::new("sh")
            .args(["-c", "ulimit -c 0; kill -\"$0\" $$; exit 7", sig])
            .status()
            .unwrap();
        if ignored.code() == Some(7) {
            continue;
        }
        let (child, stdin) = start(&dir, "ulimit -c 0;");
        for e in std::fs::read_dir(&tmp).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().into_string().unwrap();
            assert!(name.len() == 10 && name.starts_with("sort"), "{name}");
            let mode = e.metadata().unwrap().permissions().mode() & 0o7777;
            assert_eq!(mode, 0o600, "{name}");
        }
        kill(&child, sig);
        let out = child.wait_with_output().unwrap();
        drop(stdin);
        assert_eq!(out.status.signal(), Some(num), "{sig}");
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0, "{sig}");
    }

    // 無視されていれば終了せず、並べ替えを終える
    let (child, stdin) = start(&dir, "trap '' HUP;");
    kill(&child, "HUP");
    // ハンドラーが動いていれば消えている
    assert!(std::fs::read_dir(&tmp).unwrap().count() >= 3);
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout.len(), 60000 * 9);
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
}

/// 一時ファイルに書けなければ、GNU と同じくその名前を付けて報告する。
#[cfg(unix)]
#[test]
fn temp_write_failure_names_the_file() {
    let dir = workdir!("temp_write_failure");
    std::fs::create_dir(dir.join("tmp")).unwrap();
    let input: Vec<u8> = (0..60000u32)
        .flat_map(|i| format!("{i}\n").into_bytes())
        .collect();
    std::fs::write(dir.join("in"), input).unwrap();
    for size in ["10K", "200K"] {
        let script =
            format!("trap '' XFSZ; ulimit -f 1 && exec \"$0\" -S {size} -T tmp in >/dev/null");
        let out = Command::new("sh")
            .args(["-c", &script, BIN])
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        let name = err
            .strip_prefix("sort: write failed: tmp/sort")
            .and_then(|r| r.strip_suffix(": File too large\n"));
        assert!(name.is_some_and(|n| n.len() == 6), "-S {size}: {err}");
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(std::fs::read_dir(dir.join("tmp")).unwrap().count(), 0);
    }
}

/// -m は、すべての入力を一度に開ければ一時ファイルを作らない (一時ディレクトリが
/// 無くてもよい。GNU と同じ)。
#[test]
fn merge_without_temp_dir() {
    let dir = workdir!("mergenotmp");
    std::fs::write(dir.join("a"), "1\n3\n5\n").unwrap();
    std::fs::write(dir.join("b"), "2\n4\n6\n").unwrap();
    let missing = dir.join("nonexistent");
    let run = |args: &[&std::ffi::OsStr], tmpdir: &std::path::Path| {
        Command::new(BIN)
            .args(args)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("TMPDIR", tmpdir)
            .output()
            .unwrap()
    };
    let out = run(&["-m".as_ref(), "a".as_ref(), "b".as_ref()], &missing);
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(out.stdout, b"1\n2\n3\n4\n5\n6\n");
    let out = run(
        &[
            "-m".as_ref(),
            "-T".as_ref(),
            missing.as_os_str(),
            "a".as_ref(),
            "b".as_ref(),
        ],
        &dir,
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(out.stdout, b"1\n2\n3\n4\n5\n6\n");
    let out = run(
        &[
            "-m".as_ref(),
            "-o".as_ref(),
            "c".as_ref(),
            "a".as_ref(),
            "b".as_ref(),
        ],
        &missing,
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read(dir.join("c")).unwrap(), b"1\n2\n3\n4\n5\n6\n");
}

/// 並列に並べ替えても結果は同じ。
#[test]
fn parallel() {
    let input: Vec<u8> = (0..400_000u32)
        .flat_map(|i| format!("{:x}\n", i.wrapping_mul(2_654_435_761)).into_bytes())
        .collect();
    let expected = sorted_lines(&input, false);
    for n in ["1", "2", "4"] {
        let out = sort_in(Path::new("."), &["--parallel", n], &input);
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stdout == expected, "--parallel {n}");
    }
}

#[test]
fn random_source() {
    let dir = workdir!("random");
    let src: Vec<u8> = (0..4096u32).map(|i| ((i * 37 + 11) % 256) as u8).collect();
    std::fs::write(dir.join("src"), src).unwrap();
    let input = b"a\nb\nc\nd\ne\nA\na\n";
    let out = sort_in(&dir, &["-R", "--random-source=src"], input);
    assert_eq!(out.stdout, b"b\nA\na\na\nc\nd\ne\n");
    let out = sort_in(&dir, &["-fR", "--random-source=src"], input);
    assert_eq!(out.stdout, b"c\nd\ne\nb\nA\na\na\n");
    std::fs::write(dir.join("short"), b"x\n").unwrap();
    let out = sort_in(&dir, &["-R", "--random-source=short"], b"");
    assert_eq!(out.stderr, b"sort: 'short': end of file\n");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn output_same_as_input() {
    let dir = workdir!("same");
    std::fs::write(dir.join("f1"), b"3\n1\n").unwrap();
    std::fs::write(dir.join("f2"), b"2\n").unwrap();
    let out = sort_in(&dir, &["-o", "f1", "f1", "f2"], b"");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read(dir.join("f1")).unwrap(), b"1\n2\n3\n");
    // -m でも入力を壊さない
    let out = sort_in(&dir, &["-m", "-o", "f2", "f1", "f2"], b"");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read(dir.join("f2")).unwrap(), b"1\n2\n2\n3\n");
}

#[test]
fn merge() {
    let dir = workdir!("merge");
    std::fs::write(dir.join("a"), b"1\n3\n5\n").unwrap();
    std::fs::write(dir.join("b"), b"2\n3\n4\n").unwrap();
    let out = sort_in(&dir, &["-m", "a", "b"], b"");
    assert_eq!(out.stdout, b"1\n2\n3\n3\n4\n5\n");
    let out = sort_in(&dir, &["-mu", "a", "-", "b"], b"0\n3\n");
    assert_eq!(out.stdout, b"0\n1\n2\n3\n4\n5\n");
}

#[test]
fn check_file() {
    let dir = workdir!("check");
    std::fs::write(dir.join("f1"), b"3\n1\n").unwrap();
    let out = sort_in(&dir, &["-c", "f1"], b"");
    assert_eq!(out.stderr, b"sort: f1:2: disorder: 1\n");
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn files0_from() {
    let dir = workdir!("files0");
    std::fs::write(dir.join("f1"), b"3\n1\n").unwrap();
    std::fs::write(dir.join("f2"), b"2\n").unwrap();
    std::fs::write(dir.join("list"), b"f1\0f2\0").unwrap();
    std::fs::write(dir.join("list2"), b"f1\0\0").unwrap();
    let out = sort_in(&dir, &["--files0-from=list"], b"");
    assert_eq!(out.stdout, b"1\n2\n3\n");
    let out = sort_in(&dir, &["--files0-from=list2"], b"");
    assert_eq!(
        out.stderr,
        b"sort: list2:2: invalid zero-length file name\n"
    );
    assert_eq!(out.status.code(), Some(2));
    let out = sort_in(&dir, &["--files0-from=list", "f1"], b"");
    assert_eq!(
        out.stderr,
        b"sort: extra operand 'f1'\nfile operands cannot be combined with --files0-from\n\
          Try 'sort --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn utf8_locale_is_byte_order() {
    let out = sort_env(
        Path::new("."),
        &["--debug"],
        "é\nz\nÉ\na\n".as_bytes(),
        &[("LC_ALL", "C.UTF-8")],
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "a\n_\nz\n_\nÉ\n_\né\n_\n"
    );
}

#[test]
fn posix2_obsolete_key() {
    // 単独の +POS は _POSIX2_VERSION が新しくてもキーとして扱う
    let out = sort_env(
        Path::new("."),
        &["+1"],
        b"x b\ny a\n",
        &[("_POSIX2_VERSION", "200809")],
    );
    assert_eq!(out.stdout, b"y a\nx b\n");
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn version_and_help() {
    fsh_testutil::assert_version(BIN, &["--version"], "sort");
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: sort [OPTION]... [FILE]...\n");
}

/// 標準エラーに書けなければ、GNU の `close_stdout` と同じく終了コードは `SORT_FAILURE` (2)。
#[cfg(target_os = "linux")]
#[test]
fn stderr_write_failure() {
    for err in [
        fsh_testutil::dev_full(),
        std::fs::File::open("/dev/null").unwrap(),
    ] {
        let mut child = Command::new(BIN)
            .arg("-c")
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(err)
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"b\na\n").unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(2));
    }
}

/// 標準エラーに書けなければ 2 (C の `main` から戻る経路の終了時のフック。全プラットフォーム)。
///
/// 読み込み専用で開いたファイルを標準エラーにする (書き込みは Unix では `EBADF`、Windows では
/// `ERROR_ACCESS_DENIED` で失敗する)。
#[test]
fn stderr_write_failure_read_only() {
    let path = std::env::temp_dir().join(format!("fsh-sort-ro-{}", std::process::id()));
    std::fs::write(&path, b"").unwrap();
    let mut child = Command::new(BIN)
        .arg("-c")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::open(&path).unwrap())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"b\na\n").unwrap();
    let out = child.wait_with_output().unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// 再現できる疑似乱数 (xorshift)。
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// `文字列,整数,文字列` の行。比較用の値の境目 (8・15 バイト) の前後の長さや、NUL、長い共通の
/// 接頭辞、同じ行が多く混ざるようにする。
fn field_lines(n: usize) -> Vec<Vec<u8>> {
    let texts: [&[u8]; 12] = [
        b"",
        b"a",
        b"abcdefgh",
        b"abcdefgh\0",
        b"abcdefghi",
        b"ABCDEFGHIJKLMNO",
        b"abcdefghijklmno",
        b"abcdefghijklmno\0",
        b"abcdefghijklmnop",
        b"/usr/share/doc/package/examples/one",
        b"/usr/share/doc/package/examples/two",
        b"\xe3\x81\x82\xff",
    ];
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    (0..n)
        .map(|_| {
            let (a, b) = (texts[rng.below(12)], texts[rng.below(12)]);
            [a, format!(",{},", rng.below(30)).as_bytes(), b].concat()
        })
        .collect()
}

fn field(line: &[u8], k: usize) -> &[u8] {
    line.split(|&c| c == b',').nth(k).unwrap()
}

fn number(line: &[u8]) -> u32 {
    std::str::from_utf8(field(line, 1))
        .unwrap()
        .parse()
        .unwrap()
}

/// 比較用の値が等しい行を、続きの値を読み込み直して並べ替えても、行を比べたときと同じ順序になる。
#[test]
fn equal_words_are_refined() {
    type Cmp = fn(&[u8], &[u8]) -> std::cmp::Ordering;
    let cases: [(&[&str], Cmp); 7] = [
        (&[], |a, b| a.cmp(b)),
        (&["-r"], |a, b| b.cmp(a)),
        (&["-f"], |a, b| {
            let f = |s: &[u8]| s.to_ascii_uppercase();
            f(a).cmp(&f(b)).then(a.cmp(b))
        }),
        (&["-t,", "-k1,1", "-k2,2n"], |a, b| {
            field(a, 0)
                .cmp(field(b, 0))
                .then(number(a).cmp(&number(b)))
                .then(a.cmp(b))
        }),
        (&["-t,", "-k2,2nr", "-k3,3r"], |a, b| {
            number(b)
                .cmp(&number(a))
                .then(field(b, 2).cmp(field(a, 2)))
                .then(a.cmp(b))
        }),
        (&["-s", "-t,", "-k3,3", "-k2,2n"], |a, b| {
            field(a, 2).cmp(field(b, 2)).then(number(a).cmp(&number(b)))
        }),
        (&["-u", "-t,", "-k1,1r"], |a, b| {
            field(b, 0).cmp(field(a, 0))
        }),
    ];
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    // 並列に処理するのは 128 Ki 行以上の場合だけ
    for (n, variants) in [
        (3000, &["--parallel=1", "-S50K"][..]),
        (140_000, &["--parallel=2", "--parallel=3", "--parallel=8"]),
    ] {
        let lines = field_lines(n);
        let mut input = lines.join(&b'\n');
        input.push(b'\n');
        for (args, cmp) in &cases {
            let mut want = lines.clone();
            want.sort_by(|a, b| cmp(a, b));
            if args.contains(&"-u") {
                want.dedup_by(|b, a| cmp(a, b).is_eq());
            }
            let mut want = want.join(&b'\n');
            want.push(b'\n');
            for variant in variants {
                let args = [&args[..], &[variant]].concat();
                let out = sort_in(dir, &args, &input);
                assert!(out.status.success(), "{args:?}");
                assert!(out.stdout == want, "{args:?} ({n} 行)");
            }
        }
    }
}

/// 1 行ずつしか分かれない入力 (分ける段数の上限を超える) と、すべて同じ長い行。
#[test]
fn degenerate_groups() {
    let mut lines: Vec<Vec<u8>> = (0..1500).map(|i| vec![b'a'; i * 7 % 1500 + 1]).collect();
    lines.extend(std::iter::repeat_n(vec![b'b'; 5000], 100));
    let mut input = lines.join(&b'\n');
    input.push(b'\n');
    for (args, unique) in [(&[][..], false), (&["-s", "-k1"], false), (&["-u"], true)] {
        let want = sorted_lines(&input, unique);
        check(args, &input, 0, &want, b"");
    }
}

/// `-n` の値がすべて等しく、正確でない大きな組 (行を比べて並列に並べ替える)。
#[test]
fn large_inexact_group() {
    const N: usize = 70_000;
    // 37 は N と互いに素なので、i * 37 % N は 0..N の並べ替えになる
    let numbers = (0..N).map(|i| i * 37 % N / 2);
    let line = |n: usize, i: usize| format!("1234567890123456789012{n:05} {i}\n");
    let input: String = numbers
        .clone()
        .enumerate()
        .map(|(i, n)| line(n, i))
        .collect();
    let mut order: Vec<(usize, usize)> = numbers.enumerate().map(|(i, n)| (n, i)).collect();
    order.sort_unstable();
    let stable: String = order.iter().map(|&(n, i)| line(n, i)).collect();
    let unique: String = order.iter().step_by(2).map(|&(n, i)| line(n, i)).collect();
    for parallel in ["--parallel=1", "--parallel=3", "--parallel=4"] {
        for (arg, want) in [("-s", &stable), ("-u", &unique)] {
            let args = [parallel, arg, "-k1,1n"];
            check(&args, input.as_bytes(), 0, want.as_bytes(), b"");
        }
    }
}

/// 少しずつしか分かれない大きな組 (続きを読むのをやめて、行を比べて並べ替える) と、その逆順。
#[test]
fn slowly_splitting_groups() {
    const N: usize = 40_000;
    let line = |n: usize| "a".repeat(n) + "\n";
    // 37 は N と互いに素
    let lengths = || (0..N).map(|i| i * 37 % N / 200);
    let shuffled: String = lengths().map(line).collect();
    let sorted: String = (0..N).map(|n| line(n / 200)).collect();
    let reversed: String = (0..N).rev().map(|n| line(n / 200)).collect();
    let unique: String = (0..N / 200).map(line).collect();
    for input in [&shuffled, &reversed] {
        for args in [&["-s", "-k1,1"][..], &["--parallel=4"], &["--parallel=1"]] {
            check(args, input.as_bytes(), 0, sorted.as_bytes(), b"");
        }
        check(&["-r"], input.as_bytes(), 0, reversed.as_bytes(), b"");
        check(&["-u"], input.as_bytes(), 0, unique.as_bytes(), b"");
    }
}

/// 逆順の入力でも、`-s` では等しいキーの行を入力の順に保つ。
#[test]
fn reversed_input_stays_stable() {
    const N: usize = 200_000;
    let line = |key: usize, i: usize| format!("{key:06} {i}\n");
    let input: String = (0..N).map(|i| line((N - 1 - i) / 3, i)).collect();
    let mut order: Vec<(usize, usize)> = (0..N).map(|i| ((N - 1 - i) / 3, i)).collect();
    order.sort_unstable();
    let want: String = order.iter().map(|&(key, i)| line(key, i)).collect();
    for key in ["-k1,1", "-k1,1n", "-k1,1V"] {
        check(&["-s", key], input.as_bytes(), 0, want.as_bytes(), b"");
    }
}

/// 多くのキーで、キーごとに 1 行ずつしか分かれない入力 (段数の上限に達する)。
#[test]
fn many_keys() {
    const N: usize = 200;
    // i 行目は i 番目のキーだけが違う
    let line = |i: usize| ",".repeat(i) + "x" + &",".repeat(N - i) + "\n";
    let input: String = (0..N).map(line).collect();
    let want: String = (0..N).rev().map(line).collect();
    let keys: Vec<String> = (1..=N).map(|k| format!("-k{k},{k}")).collect();
    let mut args = vec!["-s", "-t,"];
    args.extend(keys.iter().map(String::as_str));
    check(&args, input.as_bytes(), 0, want.as_bytes(), b"");
}

/// `-c` は、読み足すときに直前の行を写す。バッファ (1 MiB) の境目をまたぐ行も比べられる。
#[test]
fn check_across_buffers() {
    let mut input = Vec::new();
    for i in 0..60 {
        input.extend_from_slice(format!("{i:03}").as_bytes());
        input.resize(input.len() + 50_000, b'x');
        input.push(b'\n');
    }
    check(&["-c"], &input, 0, b"", b"");
    for i in [1, 20, 21, 41, 42, 59] {
        // i + 1 行目の先頭を、直前の行より前になるようにする
        let at = i * 50_004;
        let mut bad = input.clone();
        bad[at..at + 3].copy_from_slice(format!("{:03}", i - 1).as_bytes());
        bad[at + 3] = b'a';
        let line = &bad[at..at + 50_003];
        let msg = [
            format!("sort: -:{}: disorder: ", i + 1).as_bytes(),
            line,
            b"\n",
        ]
        .concat();
        check(&["-c"], &bad, 1, b"", &msg);
        check(&["-C"], &bad, 1, b"", b"");
    }
}

/// 書き込みは成功し、`close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("close_errors");
    let input: Vec<u8> = (0..30000)
        .flat_map(|i| format!("{i}\n").into_bytes())
        .collect();
    std::fs::write(dir.join("in"), input).unwrap();
    std::fs::create_dir(dir.join("tmp")).unwrap();
    for (args, file, stderr, code) in [
        (
            &["in", "-o", "out"][..],
            "out",
            "sort: write error: Input/output error\n",
            2,
        ),
        (
            &["-m", "in", "-o", "in"][..],
            "in",
            "sort: write error: Input/output error\n",
            2,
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

/// 一時ファイルの `close` で分かった失敗も報告する (開いたまま使うファイルと、名前を残して閉じる
/// ファイル)。
#[cfg(unix)]
#[test]
fn temp_close_errors_are_reported() {
    use std::os::unix::process::CommandExt;

    let dir = fsh_testutil::workdir!("temp_close_errors");
    std::fs::create_dir(dir.join("tmp")).unwrap();
    let input: Vec<u8> = (0..30000)
        .flat_map(|i| format!("{i}\n").into_bytes())
        .collect();
    std::fs::write(dir.join("in"), input).unwrap();
    for limit in [1024, 10] {
        let args = ["-S", "10K", "-T", "tmp", "in"];
        let Some(mut cmd) = fsh_testutil::close_failure_command(BIN, &args, &dir, "tmp/sort*")
        else {
            return;
        };
        // SAFETY: setrlimit は async-signal-safe で、子プロセスの中で呼ぶだけ。
        unsafe {
            cmd.pre_exec(move || {
                let lim = libc::rlimit {
                    rlim_cur: limit,
                    rlim_max: limit,
                };
                if libc::setrlimit(libc::RLIMIT_NOFILE, &lim) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let out = fsh_testutil::Outcome::from_output(&cmd.output().unwrap());
        let name = out
            .stderr
            .strip_prefix("sort: close failed: tmp/sort")
            .and_then(|r| r.strip_suffix(": Input/output error\n"));
        assert!(name.is_some_and(|n| n.len() == 6), "{}", out.stderr);
        assert_eq!(out.code, Some(2));
        assert_eq!(std::fs::read_dir(dir.join("tmp")).unwrap().count(), 0);
    }
}

/// 書き込みは成功し、終了時の標準出力の `close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn stdout_close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("stdout_close_errors");
    std::fs::write(dir.join("in"), "a\n").unwrap();
    let args = &["in"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "so", Some("so")) else {
        return;
    };
    assert_eq!(out.stderr, "sort: write error: Input/output error\n");
    assert_eq!(out.code, Some(2));
}

/// 標準入力を閉じるときのエラーを、GNU と同じ場合にだけ報告する (`-c`・`-C` では閉じない)。
#[test]
fn stdin_close_error() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stdin_close_error"),
    );
    let cases: &[(&[&str], &str, i32, &str)] = &[
        (&["-c"], "a\nb\n", 0, ""),
        (&["-C", "-"], "b\na\n", 1, ""),
        (&[], "a\n", 2, "sort: close failed: -: Input/output error\n"),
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

/// `-V` で値が等しい行の組 (共通する先頭が長い) を、続きの値を読み込み直して並べ替える。
#[test]
fn version_groups_are_refined() {
    const N: usize = 3000;
    // 7 は N と互いに素なので、0..N を 1 度ずつ通る
    let shuffled = || (0..N).map(|i| i * 7 % N);
    let name = |i: usize| {
        let (major, minor) = (i / 100, i % 100);
        format!("/srv/packages/linux-image-unsigned-6.8.0-{major}.{minor}-generic_amd64.deb")
    };
    let input: String = shuffled().map(|i| name(i) + "\n").collect();
    let want: Vec<String> = (0..N).map(|i| name(i) + "\n").collect();
    let reversed: String = want.iter().rev().map(String::as_str).collect();
    let want = want.concat();
    check(&["-V"], input.as_bytes(), 0, want.as_bytes(), b"");
    check(
        &["-V", "--parallel=1"],
        input.as_bytes(),
        0,
        want.as_bytes(),
        b"",
    );
    check(
        &["-V", "-S", "20K"],
        input.as_bytes(),
        0,
        want.as_bytes(),
        b"",
    );
    check(&["-rV"], input.as_bytes(), 0, reversed.as_bytes(), b"");
    let twice = input.clone() + &input;
    check(&["-uV"], twice.as_bytes(), 0, want.as_bytes(), b"");

    // キーの値 (先頭の 0 は順序に影響しない) が等しい行は、`-s` なら入力の順
    let key = |i: usize, id: usize| format!("{id} {}\n", name(i / 2).replace("-6.8", "-06.8"));
    let input: String = shuffled().map(|i| key(i, i % 2)).collect();
    let mut order: Vec<usize> = shuffled().collect();
    order.sort_by_key(|i| i / 2);
    let want: String = order.iter().map(|&i| key(i, i % 2)).collect();
    check(&["-s", "-k2,2V"], input.as_bytes(), 0, want.as_bytes(), b"");
    let want: String = (0..N).map(|i| key(i, i % 2)).collect();
    check(&["-k2,2V"], input.as_bytes(), 0, want.as_bytes(), b"");
}

/// 共通する先頭が、拡張子・`~`・`.`・数字の並びの途中で終わる組 (期待値は GNU の出力)。
#[test]
fn version_groups_with_suffixes() {
    let input = b"\
/usr/share/doc/pkg-1.10.tar.gz
/usr/share/doc/pkg-1.10.tar
/usr/share/doc/pkg-1.10
/usr/share/doc/pkg-1.10.tar.gz~
/usr/share/doc/pkg-1.1
/usr/share/doc/pkg-1.
/usr/share/doc/pkg-1
/usr/share/doc/pkg-1~
/usr/share/doc/pkg-1~rc1
/usr/share/doc/pkg-1.~1~
/usr/share/doc/pkg-1.9
/usr/share/doc/pkg-1.09
/usr/share/doc/pkg-1.10a
/usr/share/doc/pkg-1.10.1
/usr/share/doc/pkg-1..c
";
    let want: &[u8] = b"\
/usr/share/doc/pkg-1~
/usr/share/doc/pkg-1~rc1
/usr/share/doc/pkg-1
/usr/share/doc/pkg-1.~1~
/usr/share/doc/pkg-1.
/usr/share/doc/pkg-1..c
/usr/share/doc/pkg-1.1
/usr/share/doc/pkg-1.09
/usr/share/doc/pkg-1.9
/usr/share/doc/pkg-1.10
/usr/share/doc/pkg-1.10.tar
/usr/share/doc/pkg-1.10.tar.gz~
/usr/share/doc/pkg-1.10.tar.gz
/usr/share/doc/pkg-1.10a
/usr/share/doc/pkg-1.10.1
";
    check(&["-V"], input, 0, want, b"");
}

/// マージで行を集めて書く処理の境界 (32 バイトの固定長の写しと、集める大きさ 32 KiB)。
#[test]
fn merge_line_lengths() {
    let dir = workdir!("merge_line_lengths");
    let line = |c: u8, n: usize| vec![c; n];
    let lengths = [
        0, 1, 7, 8, 30, 31, 32, 33, 64, 32_700, 32_734, 32_735, 32_736, 32_767, 32_768, 32_769,
        300_000,
    ];
    for (eol, flag) in [(b'\n', &["-m"][..]), (b'\0', &["-m", "-z"][..])] {
        let mut lines: Vec<Vec<u8>> = Vec::new();
        for c in b'a'..=b'd' {
            lines.extend(lengths.iter().map(|&n| line(c, n)));
        }
        lines.sort();
        let join = |lines: &mut dyn Iterator<Item = &Vec<u8>>| -> Vec<u8> {
            let mut out = Vec::new();
            for l in lines {
                out.extend_from_slice(l);
                out.push(eol);
            }
            out
        };
        let mut a = join(&mut lines.iter().step_by(2));
        let b = join(&mut lines.iter().skip(1).step_by(2));
        let want = join(&mut lines.iter());
        a.pop(); // 最後の行に区切りが無くても補う
        std::fs::write(dir.join("a"), &a).unwrap();
        std::fs::write(dir.join("b"), &b).unwrap();
        let args = |files: &[&'static str]| [flag, files].concat();
        let out = sort_in(&dir, &args(&["a", "b"]), b"");
        assert!(out.stdout == want && out.status.success());
        // 標準入力 (パイプ) からも読む
        let out = sort_in(&dir, &args(&["-", "b"]), &a);
        assert!(out.stdout == want && out.status.success());
        lines.dedup();
        let want = join(&mut lines.iter());
        let out = sort_in(&dir, &args(&["-u", "a", "b", "a"]), b"");
        assert!(out.stdout == want && out.status.success());
    }
}
