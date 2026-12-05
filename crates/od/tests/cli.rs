//! `od` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `od` (x86-64 の Linux) の出力に合わせている。

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_od");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("od-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C");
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

/// 標準入力から読み、標準出力を返す (標準エラーが空で終了コード 0 であることを確認する)。
fn od(args: &[&str], stdin: &[u8]) -> String {
    let out = run_in(Path::new("."), args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    String::from_utf8(out.stdout).unwrap()
}

/// (標準出力, 標準エラー, 終了コード)。
fn od_full(dir: &Path, args: &[&str], stdin: &[u8]) -> (String, String, Option<i32>) {
    let out = run_in(dir, args, stdin);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code(),
    )
}

/// 存在しないファイルを開いたときのエラーの文言 (OS による。Unix の ENOENT、Windows の
/// ERROR_FILE_NOT_FOUND はどちらも 2)。
fn os_message(kind: &str) -> String {
    let err = match kind {
        "not found" => std::io::Error::from_raw_os_error(2),
        _ => unreachable!(),
    };
    let msg = err.to_string();
    match msg.find(" (os error") {
        Some(i) => msg[..i].to_owned(),
        None => msg,
    }
}

const ALPHA: &[u8] = b"abcdefghijklmnopqrstuvwxyz";

#[test]
fn float_single() {
    assert_eq!(
        od(&["-tfF", "-An"], b"\x00\x00\x00\x00\x00\x00\x00\x80\x00\x00\x80?\x00\x00\xc0\xbf\xcd\xcc\xcc=\x01\x00\x00\x00\x9e\xc9\x7f\x7f\x00\x00\x80\x7f\x00\x00\x80\xff\x00\x00\xc0\x7f\xf9\x02\x15PZ \xf1G"),
        "               0              -0               1            -1.5\n             0.1           1e-45         3.4e+38             inf\n            -inf             nan           1e+10        123456.7\n"
    );
}

#[test]
fn float_double() {
    assert_eq!(
        od(&["-tfD", "-An"], b"\x9a\x99\x99\x99\x99\x99\xb9?UUUUUU\xd5?\x01\x00\x00\x00\x00\x00\x00\x00\xff\xff\xff\xff\xff\xff\xef\x7f\x00\x00\x00\x00\x00\x00\x00\x80\x00\x80\xe07y\xc3AC\x00\x004&\xf5k\x0cC-C\x1c\xeb\xe26\x1a?\xf1h\xe3\x88\xb5\xf8\xe4>\x00\x00\x00\x00\x00\x00\xf8\x7f"),
        "                      0.1       0.3333333333333333\n                   5e-324  1.7976931348623157e+308\n                       -0                    1e+16\n                    1e+15                   0.0001\n                    1e-05                      nan\n"
    );
}

#[test]
fn float_long_double() {
    assert_eq!(
        od(&["-tfL", "-An"], b"\x00\x00\x00\x00\x00\x00\x00\x80\xff?\x00\x00\x00\x00\x00\x00\xcd\xcc\xcc\xcc\xcc\xcc\xcc\xcc\xfb?\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\xff?\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x80\xff\x7f\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\xc0\xff\xff\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\x7f\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x80\x00\x00\x00\x00\x00\x00\x00\x00\xaa\xaa\xaa\xaa\xaa\xaa\xaa\xaa\x05\xc0\x00\x00\x00\x00\x00\x00"),
        "                             1\n                           0.1\n                           nan\n                           inf\n                          -nan\n                       4e-4951\n    1.189731495357231765e+4932\n  3.64519953188247460253e-4951\n         -85.33333333333333333\n"
    );
}

#[test]
fn float_with_integers() {
    assert_eq!(
        od(&["-tf4", "-tx4", "-w8"], b"\x00\x00\x00\x00\x00\x00\x00\x80\x00\x00\x80?\x00\x00\xc0\xbf\xcd\xcc\xcc="),
        "0000000               0              -0\n               00000000        80000000\n0000010               1            -1.5\n               3f800000        bfc00000\n0000020             0.1\n               3dcccccd\n0000024\n"
    );
}

#[test]
fn default_octal() {
    assert_eq!(
        od(&[], b"abcdefghijklmnopqrstuvwxyz"),
        "0000000 061141 062143 063145 064147 065151 066153 067155 070157\n0000020 071161 072163 073165 074167 075171\n0000032\n"
    );
}

#[test]
fn hex_with_text() {
    assert_eq!(
        od(&["-A", "x", "-t", "x1z"], b"Hello, World!\n\x00\x01\x02\xff od\n"),
        "000000 48 65 6c 6c 6f 2c 20 57 6f 72 6c 64 21 0a 00 01  >Hello, World!...<\n000010 02 ff 20 6f 64 0a                                >.. od.<\n000016\n"
    );
}

#[test]
fn mixed_types_partial_block() {
    assert_eq!(
        od(&["-t", "d2", "-t", "c", "-t", "o4", "-t", "u8"], b"0123456789abcdefXYZ\x80\x81"),
        "0000000   12592   13106   13620   14134   14648   25185   25699   26213\n          0   1   2   3   4   5   6   7   8   9   a   b   c   d   e   f\n            06314430460     06715432464     14230234470     14631262143\n                    3978425819141910832             7378413942531504440\n0000020   22872  -32678     129\n          X   Y   Z 200 201\n            20026454530     00000000201\n                           556204185944\n0000025\n"
    );
}

#[test]
fn named_chars() {
    assert_eq!(
        od(&["-a"], b"\x00\t\x12\x1b$-6?HQZclu~\x87\x90\x99\xa2\xab\xb4\xbd\xc6\xcf\xd8\xe1\xea\xf3\xfc"),
        "0000000 nul  ht dc2 esc   $   -   6   ?   H   Q   Z   c   l   u   ~ bel\n0000020 dle  em   \"   +   4   =   F   O   X   a   j   s   |\n0000035\n"
    );
}

#[test]
fn duplicates() {
    assert_eq!(
        od(&["-t", "x1"], b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABBBBBBBBBBBBBBBBAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAZ"),
        "0000000 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41\n*\n0000060 42 42 42 42 42 42 42 42 42 42 42 42 42 42 42 42\n0000100 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41\n*\n0000140 5a\n0000141\n"
    );
}

#[test]
fn duplicates_verbose() {
    assert_eq!(
        od(&["-v", "-t", "x1"], b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAZ"),
        "0000000 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41\n0000020 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41\n0000040 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41\n0000060 5a\n0000061\n"
    );
}

#[test]
fn width_and_radix() {
    assert_eq!(
        od(&["-w12", "-td4", "-Ad"], b"abcdefghijklmnopqrstuvwxyz"),
        "0000000  1684234849  1751606885  1818978921\n0000012  1886350957  1953722993  2021095029\n0000024       31353\n0000026\n"
    );
}

#[test]
fn endian_big() {
    assert_eq!(
        od(
            &["--endian=big", "-tx2", "-tx4", "-An"],
            b"\x01\x02\x03\x04\x05\x06\x07\x08\t\n\x0b\x0c\x0d\x0e\x0f\x10"
        ),
        " 0102 0304 0506 0708 090a 0b0c 0d0e 0f10\n  01020304  05060708  090a0b0c  0d0e0f10\n"
    );
}

#[test]
fn signed_and_unsigned() {
    assert_eq!(
        od(&["-td1", "-tu1", "-td8", "-tu8", "-w8"], b"\x80\xff\x7f\x00\x01\x02\x03\xfe\x80\xff\x7f\x00\x01\x02\x03\xfe"),
        "0000000 -128   -1  127    0    1    2    3   -2\n         128  255  127    0    1    2    3  254\n                            -143268559819112576\n                           18303475513890439040\n*\n0000020\n"
    );
}

#[test]
fn skip_and_limit() {
    assert_eq!(
        od(
            &["-j", "3", "-N", "10", "-c"],
            b"abcdefghijklmnopqrstuvwxyz"
        ),
        "0000003   d   e   f   g   h   i   j   k   l   m\n0000015\n"
    );
}

#[test]
fn old_offset() {
    assert_eq!(
        od(&["-c", "-", "+10"], b"abcdefghijklmnopqrstuvwxyz"),
        "0000010   i   j   k   l   m   n   o   p   q   r   s   t   u   v   w   x\n0000030   y   z\n0000032\n"
    );
}

#[test]
fn traditional_label() {
    assert_eq!(
        od(&["--traditional", "-c", "-", "3", "100"], b"abcdefghijklmnopqrstuvwxyz"),
        "0000003 (0000100)   d   e   f   g   h   i   j   k   l   m   n   o   p   q   r   s\n0000023 (0000120)   t   u   v   w   x   y   z\n0000032 (0000127)\n"
    );
}

#[test]
fn traditional_label_no_address() {
    assert_eq!(
        od(&["--traditional", "-An", "-c", "-", "3", "100"], b"abcdefghijklmnopqrstuvwxyz"),
        "(0000003)   d   e   f   g   h   i   j   k   l   m   n   o   p   q   r   s\n(0000023)   t   u   v   w   x   y   z\n(0000032)\n"
    );
}

#[test]
fn strings() {
    assert_eq!(
        od(&["-S3"], b"ab\x00abc\x00x\x01yz\x00hello there\x00tail"),
        "0000003 abc\n0000014 hello there\n"
    );
}

#[test]
fn strings_hex_address() {
    assert_eq!(
        od(&["-Ax", "--strings=1"], b"a\x00\x00bc\x00"),
        "000000 a\n000003 bc\n"
    );
}

#[test]
fn width_warning() {
    let (out, err, code) = od_full(Path::new("."), &["-w5", "-tx2", "-N6"], ALPHA);
    assert_eq!(out, "0000000 6261\n0000002 6463\n0000004 6665\n0000006\n");
    assert_eq!(err, "od: warning: invalid width 5; using 2 instead\n");
    assert_eq!(code, Some(0));
}

#[test]
fn files_are_concatenated() {
    let dir = workdir("concat");
    std::fs::write(dir.join("a"), ALPHA).unwrap();
    std::fs::write(dir.join("b"), b"ABCDEFGHIJ").unwrap();
    let (out, err, code) = od_full(&dir, &["-c", "-j", "30", "-N", "3", "a", "b"], b"");
    assert_eq!(out, "0000036   E   F   G\n0000041\n");
    assert_eq!((err.as_str(), code), ("", Some(0)));
    // 読み飛ばしが入力全体を超える
    let (out, err, code) = od_full(&dir, &["-c", "-j", "40", "a", "b"], b"");
    assert_eq!(out, "");
    assert_eq!(err, "od: cannot skip past end of combined input\n");
    assert_eq!(code, Some(1));
    // `-N` で読み終えたら、後ろのファイルは開かない
    let (out, err, code) = od_full(&dir, &["-c", "-N", "26", "a", "missing"], b"");
    assert_eq!(out.lines().last(), Some("0000032"));
    assert_eq!((err.as_str(), code), ("", Some(0)));
}

#[test]
fn missing_file_in_the_middle() {
    let dir = workdir("missing");
    std::fs::write(dir.join("a"), ALPHA).unwrap();
    std::fs::write(dir.join("b"), b"ABCDEFGHIJ").unwrap();
    let (out, err, code) = od_full(&dir, &["-c", "a", "missing", "b"], b"");
    // GNU はエラーのあったブロックの後で読み込みをやめ、その 1 つ前のブロックをもう一度出力する
    assert_eq!(
        out,
        "0000000   a   b   c   d   e   f   g   h   i   j   k   l   m   n   o   p\n\
         0000020   q   r   s   t   u   v   w   x   y   z   A   B   C   D   E   F\n\
         0000040   a   b   c   d   e   f   g   h   i   j   k   l   m   n   o   p\n\
         0000060\n"
    );
    assert_eq!(err, format!("od: missing: {}\n", os_message("not found")));
    assert_eq!(code, Some(1));
    // すべて開けなければ何も出力しない
    let (out, _, code) = od_full(&dir, &["missing"], b"");
    assert_eq!((out.as_str(), code), ("", Some(1)));
}

#[test]
fn stdin_position_after_limit() {
    let dir = workdir("position");
    let path = dir.join("in");
    std::fs::write(&path, ALPHA).unwrap();
    for (args, pos) in [
        (&["-N", "5"][..], 5),
        (&["-j", "3", "-N", "4"][..], 7),
        (&["-S3", "-N", "20"][..], 20),
        (&[][..], 26),
    ] {
        let mut file = File::open(&path).unwrap();
        let status = command(&dir, args)
            .stdin(file.try_clone().unwrap())
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(file.stream_position().unwrap(), pos, "{args:?}");
        file.seek(SeekFrom::Start(0)).unwrap();
    }
}

#[test]
fn format_errors() {
    let (out, err, code) = od_full(
        Path::new("."),
        &["-t", "q", "-t", "d3", "-t", "f2", "-t", "x1q"],
        ALPHA,
    );
    assert_eq!(out, "");
    assert_eq!(
        err,
        "od: invalid character 'q' in type string 'q'\n\
         od: invalid type string 'd3';\nthis system doesn't provide a 3-byte integral type\n\
         od: invalid type string 'f2';\nthis system doesn't provide a 2-byte floating point type\n\
         od: invalid character 'q' in type string 'x1q'\n"
    );
    assert_eq!(code, Some(1));
}

#[test]
fn argument_errors() {
    let cases: &[(&[&str], &str)] = &[
        (
            &["-A", "z"],
            "od: invalid output address radix 'z'; it must be one character from [doxn]\n",
        ),
        (&["-j", "1x"], "od: invalid suffix in -j argument '1x'\n"),
        (&["--read-bytes=x"], "od: invalid --read-bytes argument 'x'\n"),
        (
            &["-S", "99999999999999999999"],
            "od: -S argument '99999999999999999999' too large\n",
        ),
        (&["-S2", "-tx1"], "od: no type may be specified when dumping strings\n"),
        (
            &["-j", "18446744073709551615", "-N", "2"],
            "od: skip-bytes + read-bytes is too large\n",
        ),
        (
            &["--endian=mid"],
            "od: invalid argument 'mid' for '--endian'\nValid arguments are:\n  - 'little'\n  - 'big'\n\
             Try 'od --help' for more information.\n",
        ),
        (
            &["--traditional", "a", "b", "c"],
            "od: extra operand 'b'\nod: compatibility mode supports at most one file\n\
             Try 'od --help' for more information.\n",
        ),
        (&["-Z"], "od: invalid option -- 'Z'\nTry 'od --help' for more information.\n"),
    ];
    for (args, expected) in cases {
        let (out, err, code) = od_full(Path::new("."), args, b"");
        assert_eq!(
            (out.as_str(), err.as_str(), code),
            ("", *expected, Some(1)),
            "{args:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn zero_width_aborts() {
    use std::os::unix::process::ExitStatusExt;
    // GNU は `-w0` で abort する
    let out = run_in(Path::new("."), &["-w0"], b"");
    assert_eq!(out.status.signal(), Some(6));
}

#[test]
fn locale_quotes() {
    let out = command(Path::new("."), &["-t", "q"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "od: invalid character 'q' in type string \u{2018}q\u{2019}\n"
    );
}

#[test]
fn posixly_correct_operands() {
    let dir = workdir("posix");
    std::fs::write(dir.join("a"), b"ab").unwrap();
    let out = command(&dir, &["a", "-c"])
        .env("POSIXLY_CORRECT", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "0000000 061141\n0000002\n"
    );
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!("od: -c: {}\n", os_message("not found"))
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn help_and_version() {
    let help = od(&["--help"], b"");
    assert!(help.starts_with("Usage: od [OPTION]... [FILE]...\n"));
    assert!(help.contains("  -w[BYTES], --width[=BYTES]  output BYTES bytes per output line;\n"));
    let version = od(&["--version"], b"");
    assert!(version.starts_with("od (fast-shell) "));
}

#[test]
fn huge_read_bytes() {
    // 32bit でも、残りのブロック数が usize に収まらない `-N` を扱える
    let data: Vec<u8> = (0..4096u32).map(|i| (i * 7 % 251) as u8).collect();
    let expected = od(&[], &data);
    assert_eq!(od(&["-N", "68719476752"], &data), expected);
    assert_eq!(od(&["-N", "18446744073709551615"], &data), expected);
}

#[test]
fn skip_null_device() {
    let out = command(Path::new("."), &["-j", "5"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    if cfg!(windows) {
        // NUL はシークできないものとして読んで捨てるため、読み飛ばしきれない
        assert_eq!(stdout, "");
        assert_eq!(stderr, "od: cannot skip past end of combined input\n");
        assert_eq!(out.status.code(), Some(1));
    } else {
        // /dev/null へのシークは成功する (GNU と同じ)
        assert_eq!(stdout, "0000005\n");
        assert_eq!(stderr, "");
        assert_eq!(out.status.code(), Some(0));
    }
}
