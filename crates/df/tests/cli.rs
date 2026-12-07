//! `df` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `df` の出力に合わせている。ファイルシステムの使用量は
//! 環境によって変わるため、見出し・誤りのメッセージ・終了コード・列の並びを確かめる。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_df");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("df-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env_remove("DF_BLOCK_SIZE")
        .env_remove("BLOCK_SIZE")
        .env_remove("BLOCKSIZE")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    cmd
}

/// (標準出力, 標準エラー, 終了コード)
fn result(mut cmd: Command) -> (String, String, i32) {
    let out = cmd.output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap(),
    )
}

fn run(dir: &Path, args: &[&str]) -> (String, String, i32) {
    result(command(dir, args))
}

/// 成功した出力の見出しの行の単語。
fn header(dir: &Path, args: &[&str]) -> Vec<String> {
    header_env(dir, args, &[])
}

fn header_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Vec<String> {
    let mut cmd = command(dir, args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let (out, err, code) = result(cmd);
    assert_eq!((err.as_str(), code), ("", 0), "{args:?} {env:?}");
    let first = out.lines().next().unwrap_or_default();
    first.split_whitespace().map(str::to_owned).collect()
}

/// 失敗して標準エラーに出したメッセージ。
fn fails(dir: &Path, args: &[&str]) -> String {
    let (out, err, code) = run(dir, args);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    err
}

const TRY: &str = "Try 'df --help' for more information.\n";

#[test]
fn help_and_version() {
    let dir = workdir("help");
    let (out, err, code) = run(&dir, &["--help"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(
        out.starts_with("Usage: df [OPTION]... [FILE]...\n"),
        "{out}"
    );
    assert!(out
        .contains("  -x, --exclude-type=TYPE   limit listing to file systems not of type TYPE\n"));
    assert!(
        out.contains("'size', 'used', 'avail', 'pcent', 'file' and 'target' (see info page).\n")
    );
    let (out, err, code) = run(&dir, &["--version"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("df (fast-shell) "), "{out}");
    // --help は読んだ時点で処理する (後ろの誤りより優先する)
    assert_eq!(run(&dir, &["--help", "-Bx"]).2, 0);
    assert_eq!(run(&dir, &["--he", "-z"]).2, 0);
}

#[test]
fn usage_errors() {
    let dir = workdir("usage");
    let cases: &[(&[&str], String)] = &[
        (&["-z"], format!("df: invalid option -- 'z'\n{TRY}")),
        (
            &["--foo"],
            format!("df: unrecognized option '--foo'\n{TRY}"),
        ),
        (
            &["-B"],
            format!("df: option requires an argument -- 'B'\n{TRY}"),
        ),
        (
            &["--total=1"],
            format!("df: option '--total' doesn't allow an argument\n{TRY}"),
        ),
        (
            &["--s"],
            format!("df: option '--s' is ambiguous; possibilities: '--si' '--sync'\n{TRY}"),
        ),
        (
            &["-i", "--output"],
            format!("df: options -i and --output are mutually exclusive\n{TRY}"),
        ),
        (
            &["--output", "-i"],
            format!("df: options -i and --output are mutually exclusive\n{TRY}"),
        ),
        (
            &["-P", "--output"],
            format!("df: options -P and --output are mutually exclusive\n{TRY}"),
        ),
        (
            &["--output", "-P"],
            format!("df: options -P and --output are mutually exclusive\n{TRY}"),
        ),
        (
            &["--output", "-T"],
            format!("df: options -T and --output are mutually exclusive\n{TRY}"),
        ),
        (
            &["-T", "--output=source"],
            format!("df: options -T and --output are mutually exclusive\n{TRY}"),
        ),
        (
            &["--output=foo"],
            format!("df: option --output: field 'foo' unknown\n{TRY}"),
        ),
        (
            &["--output="],
            format!("df: option --output: field '' unknown\n{TRY}"),
        ),
        (
            &["--output=size,", "."],
            format!("df: option --output: field '' unknown\n{TRY}"),
        ),
        (
            &["--output=size,used", "--output=size"],
            format!("df: option --output: field 'size' used more than once\n{TRY}"),
        ),
        // -B の誤りは xstrtol_fatal (使い方の案内は出さない)
        (&["-Bx"], "df: invalid -B argument 'x'\n".to_owned()),
        (
            &["--block-size=x"],
            "df: invalid --block-size argument 'x'\n".to_owned(),
        ),
        (
            &["--bl=0"],
            "df: invalid --block-size argument '0'\n".to_owned(),
        ),
        (&["-B-1"], "df: invalid -B argument '-1'\n".to_owned()),
        (
            &["-B1X"],
            "df: invalid suffix in -B argument '1X'\n".to_owned(),
        ),
        (
            &["-B1Q"],
            "df: invalid suffix in -B argument '1Q'\n".to_owned(),
        ),
        (
            &["-B99999999999999999999"],
            "df: -B argument '99999999999999999999' too large\n".to_owned(),
        ),
        (
            &["-t", "ext4", "-x", "ext4"],
            "df: file system type 'ext4' both selected and excluded\n".to_owned(),
        ),
        // 後から指定した -t の型から報告する
        (
            &["-t", "a", "-t", "b", "-x", "a", "-x", "b"],
            "df: file system type 'b' both selected and excluded\n\
             df: file system type 'a' both selected and excluded\n"
                .to_owned(),
        ),
    ];
    for (args, want) in cases {
        assert_eq!(fails(&dir, args), *want, "{args:?}");
    }
    // 該当する型が無い (マウントの一覧が読めない環境では、その誤りで終了する)
    let err = fails(&dir, &["-t", "no-such-fs-type"]);
    assert!(
        err == "df: no file systems processed\n"
            || err.starts_with("df: cannot read table of mounted file systems"),
        "{err}"
    );
    // UTF-8 ロケールでは ‘’ で引用する
    let mut cmd = command(&dir, &["--output=foo"]);
    cmd.env("LC_ALL", "C.UTF-8");
    assert_eq!(
        result(cmd).1,
        format!("df: option --output: field \u{2018}foo\u{2019} unknown\n{TRY}")
    );
}

#[test]
fn missing_files() {
    let dir = workdir("missing");
    let (out, err, code) = run(&dir, &["nonexist"]);
    assert_eq!((out.as_str(), code), ("", 1));
    #[cfg(unix)]
    assert_eq!(err, "df: nonexist: No such file or directory\n");
    #[cfg(not(unix))]
    assert!(err.starts_with("df: nonexist: "), "{err}");
    // 引用が必要な名前は quotef の形式
    let (_, err, _) = run(&dir, &["a b"]);
    assert!(err.starts_with("df: 'a b': "), "{err}");
    // 他の引数は表示する (終了コードは 1)
    let (out, err, code) = run(&dir, &["nonexist", "."]);
    assert_eq!(code, 1);
    assert!(err.starts_with("df: nonexist: "), "{err}");
    assert_eq!(out.lines().count(), 2, "{out}");
}

#[test]
fn headers() {
    let dir = workdir("headers");
    let words = |s: &str| -> Vec<String> { s.split_whitespace().map(str::to_owned).collect() };
    let cases: &[(&[&str], &str)] = &[
        (
            &["."],
            "Filesystem 1K-blocks Used Available Use% Mounted on",
        ),
        (
            &["-k", "."],
            "Filesystem 1K-blocks Used Available Use% Mounted on",
        ),
        (
            &["-m", "."],
            "Filesystem 1M-blocks Used Available Use% Mounted on",
        ),
        (
            &["-BM", "."],
            "Filesystem 1M-blocks Used Available Use% Mounted on",
        ),
        (
            &["-B1000", "."],
            "Filesystem 1kB-blocks Used Available Use% Mounted on",
        ),
        (
            &["-B1", "."],
            "Filesystem 1B-blocks Used Available Use% Mounted on",
        ),
        (
            &["-BKiB", "."],
            "Filesystem 1KiB-blocks Used Available Use% Mounted on",
        ),
        (
            &["-B3000", "."],
            "Filesystem 3kB-blocks Used Available Use% Mounted on",
        ),
        (
            &["-B1536", "."],
            "Filesystem 1.6kB-blocks Used Available Use% Mounted on",
        ),
        (
            &["-B0x10", "."],
            "Filesystem 16B-blocks Used Available Use% Mounted on",
        ),
        (
            &["-P", "."],
            "Filesystem 1024-blocks Used Available Capacity Mounted on",
        ),
        (
            &["-PT", "."],
            "Filesystem Type 1024-blocks Used Available Capacity Mounted on",
        ),
        (&["-hP", "."], "Filesystem Size Used Avail Use% Mounted on"),
        (&["-h", "."], "Filesystem Size Used Avail Use% Mounted on"),
        (&["-H", "."], "Filesystem Size Used Avail Use% Mounted on"),
        (
            &["-i", "."],
            "Filesystem Inodes IUsed IFree IUse% Mounted on",
        ),
        (
            &["-T", "."],
            "Filesystem Type 1K-blocks Used Available Use% Mounted on",
        ),
        (
            &["--output", "."],
            "Filesystem Type Inodes IUsed IFree IUse% 1K-blocks Used Avail Use% File Mounted on",
        ),
        (
            &["--output=file,target,size", "."],
            "File Mounted on 1K-blocks",
        ),
        (&["--output=size", "-h", "."], "Size"),
        (&["--output=avail,size", "-BG", "."], "Avail 1G-blocks"),
        (
            &["--output=itotal,iused,iavail,ipcent", "."],
            "Inodes IUsed IFree IUse%",
        ),
    ];
    for (args, want) in cases {
        assert_eq!(header(&dir, args), words(want), "{args:?}");
    }
    // 環境変数のブロックサイズ (DF_BLOCK_SIZE、BLOCK_SIZE、BLOCKSIZE の順)
    type EnvCase<'a> = (&'a [(&'a str, &'a str)], &'a [&'a str], &'a str);
    let env_cases: &[EnvCase] = &[
        (&[("DF_BLOCK_SIZE", "M")], &["."], "1M-blocks"),
        (
            &[("BLOCK_SIZE", "1000"), ("BLOCKSIZE", "M")],
            &["."],
            "1kB-blocks",
        ),
        (&[("BLOCKSIZE", "M")], &["."], "1M-blocks"),
        (&[("DF_BLOCK_SIZE", "x")], &["."], "1K-blocks"),
        (&[("DF_BLOCK_SIZE", "10X")], &["."], "10B-blocks"),
        (&[("POSIXLY_CORRECT", "1")], &["."], "512B-blocks"),
        (&[("POSIXLY_CORRECT", "1")], &["-P", "."], "512-blocks"),
        (&[("DF_BLOCK_SIZE", "M")], &["-P", "."], "1024-blocks"),
        (&[("DF_BLOCK_SIZE", "M")], &["-k", "."], "1K-blocks"),
    ];
    for (env, args, want) in env_cases {
        assert_eq!(header_env(&dir, args, env)[1], *want, "{env:?} {args:?}");
    }
}

#[test]
fn file_column_and_total() {
    let dir = workdir("total");
    std::fs::write(dir.join("f"), "x").unwrap();
    let (out, err, code) = run(&dir, &["--output=file", "f", "."]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert_eq!(out, "File\nf\n.\n");
    // 合計の行 (source 列があれば target は "-")
    let (out, _, code) = run(&dir, &["--total", "."]);
    assert_eq!(code, 0);
    let last = out.lines().last().unwrap();
    assert!(last.starts_with("total "), "{out}");
    assert!(last.ends_with(" -"), "{out}");
    let (out, _, _) = run(&dir, &["--total", "--output=target,used", "."]);
    assert!(out.lines().last().unwrap().starts_with("total "), "{out}");
    let (out, _, _) = run(&dir, &["--total", "--output=fstype,file", "."]);
    assert_eq!(
        out.lines()
            .last()
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>(),
        ["-", "-"]
    );
}

#[test]
fn values_are_consistent() {
    let dir = workdir("values");
    // 1 バイト単位と 1K 単位の値の関係 (切り上げ)
    let (out, _, code) = run(&dir, &["-B1", "--output=size,used,avail", "."]);
    assert_eq!(code, 0);
    let bytes: Vec<u64> = out
        .lines()
        .nth(1)
        .unwrap()
        .split_whitespace()
        .map(|v| v.parse().unwrap())
        .collect();
    let (out, _, _) = run(&dir, &["--output=size", "."]);
    let k: u64 = out.lines().nth(1).unwrap().trim().parse().unwrap();
    assert_eq!(k, bytes[0].div_ceil(1024));
    assert_eq!(bytes.len(), 3);
}

#[test]
fn write_errors() {
    let dir = workdir("write");
    #[cfg(target_os = "linux")]
    {
        let mut cmd = command(&dir, &["."]);
        cmd.stdout(std::fs::File::create("/dev/full").unwrap());
        let (_, err, code) = result(cmd);
        assert_eq!(
            (err.as_str(), code),
            ("df: write error: No space left on device\n", 1)
        );
    }
    let _ = dir;
}
