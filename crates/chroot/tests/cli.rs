//! `chroot` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `chroot` の出力に合わせている。chroot できるのは root だけなので、
//! chroot の後の処理は root で実行した場合だけ確かめる (`/` への chroot で、読むだけのコマンドを
//! 実行する)。root でなければ、chroot の失敗 (EPERM) を確かめる。

use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_chroot");

fn run_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
        .stdin(Stdio::null());
    // PATH に読めないディレクトリ (root 以外で実行したときの /root/... 等) があると、見つからない
    // コマンドが EACCES (126) になるため、標準的なディレクトリだけにする
    #[cfg(unix)]
    cmd.env("PATH", "/usr/bin:/bin");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result_env(args: &[&str], envs: &[(&str, &str)]) -> (String, String, i32) {
    let out = run_env(args, envs);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn result(args: &[&str]) -> (String, String, i32) {
    result_env(args, &[])
}

const TRY: &str = "Try 'chroot --help' for more information.\n";

fn usage(msg: &str) -> (String, String, i32) {
    (String::new(), format!("chroot: {msg}\n{TRY}"), 125)
}

fn fatal(msg: &str) -> (String, String, i32) {
    (String::new(), format!("chroot: {msg}\n"), 125)
}

#[cfg(unix)]
fn is_root() -> bool {
    // SAFETY: 引数を取らず、失敗しない。
    unsafe { libc::geteuid() == 0 }
}

#[test]
fn help() {
    let (out, err, code) = result(&["--help"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out
        .starts_with("Usage: chroot [OPTION] NEWROOT [COMMAND [ARG]...]\n  or:  chroot OPTION\n"));
    assert!(out.contains("      --skip-chdir           do not change working directory to '/'\n"));
    assert!(out.contains("If no command is given, run '\"$SHELL\" -i' (default: '/bin/sh -i').\n"));
    // 前の要素だけで決まる (後ろの不正なオプションは見ない。オペランドの後ろはコマンドの引数)
    assert_eq!(result(&["--userspec=x", "--help", "--foo"]).0, out);
    assert_eq!(result(&["--he"]).0, out);
}

#[test]
fn version() {
    let (out, err, code) = result(&["--version"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("chroot (fast-shell) "));
}

#[test]
fn usage_errors() {
    assert_eq!(result(&[]), usage("missing operand"));
    assert_eq!(result(&["--skip-chdir"]), usage("missing operand"));
    assert_eq!(
        result(&["--foo", "/"]),
        usage("unrecognized option '--foo'")
    );
    assert_eq!(result(&["-x", "/"]), usage("invalid option -- 'x'"));
    assert_eq!(
        result(&["--skip-chdir=1", "/"]),
        usage("option '--skip-chdir' doesn't allow an argument")
    );
    assert_eq!(
        result(&["--groups"]),
        usage("option '--groups' requires an argument")
    );
    assert_eq!(
        result(&["--userspec"]),
        usage("option '--userspec' requires an argument")
    );
    assert_eq!(
        result(&["--foo", "--help"]),
        usage("unrecognized option '--foo'")
    );
}

#[test]
fn skip_chdir_needs_old_root() {
    let dir = std::env::temp_dir();
    // 一時ディレクトリが `/` そのものであることは無い
    assert_eq!(
        result(&["--skip-chdir", dir.to_str().unwrap(), "true"]),
        usage("option --skip-chdir only permitted if NEWROOT is old '/'")
    );
}

/// NEWROOT のパスの誤りで chroot が失敗するときの理由。macOS の chroot(2) は root でなければパスを
/// 調べる前に EPERM を返す (Linux はパスを先に調べる)。
#[cfg(unix)]
fn path_error(err: &'static str) -> &'static str {
    if cfg!(target_vendor = "apple") && !is_root() {
        "Operation not permitted"
    } else {
        err
    }
}

#[cfg(unix)]
#[test]
fn cannot_chroot() {
    let enoent = path_error("No such file or directory");
    assert_eq!(
        result(&["/nonexistent-dir/x", "true"]),
        fatal(&format!(
            "cannot change root directory to '/nonexistent-dir/x': {enoent}"
        ))
    );
    assert_eq!(
        result(&["", "true"]),
        fatal(&format!("cannot change root directory to '': {enoent}"))
    );
    let file = env!("CARGO_MANIFEST_DIR").to_string() + "/Cargo.toml";
    assert_eq!(
        result(&[&file, "true"]),
        fatal(&format!(
            "cannot change root directory to '{file}': {}",
            path_error("Not a directory")
        ))
    );
    // 名前は常に引用符で囲む (quoteaf)
    assert_eq!(
        result(&["/nonexistent dir'x", "true"]),
        fatal(&format!(
            "cannot change root directory to \"/nonexistent dir'x\": {enoent}"
        ))
    );
    if !is_root() {
        assert_eq!(
            result(&["/", "true"]),
            fatal("cannot change root directory to '/': Operation not permitted")
        );
        // `/` でも chroot はする (root でなければ失敗する)
        assert_eq!(
            result(&["--skip-chdir", "--userspec=0", "/", "true"]),
            fatal("cannot change root directory to '/': Operation not permitted")
        );
    }
}

#[cfg(windows)]
#[test]
fn not_supported() {
    assert_eq!(
        result(&["C:\\", "cmd"]),
        fatal("cannot change root directory to 'C:\\': Function not implemented")
    );
}

/// root で `/` に chroot する (読むだけのコマンドだけを実行する)。
#[cfg(unix)]
#[test]
fn as_root() {
    if !is_root() {
        return;
    }
    assert_eq!(result(&["/", "true"]), (String::new(), String::new(), 0));
    assert_eq!(result(&["/", "false"]).2, 1);
    assert_eq!(
        result(&["/", "sh", "-c", "exit 7"]),
        (String::new(), String::new(), 7)
    );
    // chdir ("/") する。--skip-chdir なら作業ディレクトリのまま
    assert_eq!(result(&["/", "pwd"]).0, "/\n");
    let cwd = std::env::current_dir().unwrap();
    let canon = std::fs::canonicalize(&cwd).unwrap();
    let out = result(&["--skip-chdir", "/.//", "pwd"]).0;
    assert!(out == format!("{}\n", cwd.display()) || out == format!("{}\n", canon.display()));

    assert_eq!(
        result(&["/", "nonexistent-command-x"]),
        (
            String::new(),
            "chroot: failed to run command 'nonexistent-command-x': No such file or directory\n"
                .into(),
            127
        )
    );
    assert_eq!(
        result(&["/", "/"]),
        (
            String::new(),
            "chroot: failed to run command '/': Permission denied\n".into(),
            126
        )
    );
    assert_eq!(
        result_env(&["/", "nonexistent-command-x"], &[("LC_ALL", "C.UTF-8")]).1,
        "chroot: failed to run command \u{2018}nonexistent-command-x\u{2019}: No such file or directory\n"
    );
    // COMMAND が無ければ "$SHELL" -i
    assert_eq!(
        result_env(&["/"], &[("SHELL", "/nonexistent-shell")]),
        (
            String::new(),
            "chroot: failed to run command '/nonexistent-shell': No such file or directory\n"
                .into(),
            127
        )
    );

    // ユーザーとグループ (数字の指定だけを使い、システムのユーザーに依存しない)
    assert_eq!(
        result(&["--userspec=4294967295", "/", "true"]),
        fatal("invalid user")
    );
    assert_eq!(
        result(&["--userspec=0:4294967295", "/", "true"]),
        fatal("invalid group")
    );
    assert_eq!(result(&["--userspec=0:", "/", "id", "-u"]).0, "0\n");
    assert_eq!(result(&["--userspec=:0", "/", "id", "-g"]).0, "0\n");
    assert_eq!(
        result(&["--groups=,,,", "/", "true"]),
        fatal("invalid group list ',,,'")
    );
    assert_eq!(
        result(&["--groups=4294967296,-5", "/", "true"]),
        (
            String::new(),
            "chroot: invalid group '4294967296'\nchroot: invalid group '-5'\n".into(),
            125
        )
    );
    assert_eq!(
        result(&["--groups=4294967295", "/", "true"]),
        fatal("failed to set supplemental groups: Invalid argument")
    );
    assert_eq!(
        result(&["--userspec=0.0", "/", "id", "-u"]),
        (
            "0\n".into(),
            "chroot: warning: '.' should be ':'\n".into(),
            0
        )
    );
    // 前提: 外側の chroot だけで補助グループ 777 が付く (以下の入れ子の chroot のテストで使う)
    assert_eq!(result(&["--groups=777", "/", "id", "-G"]).0, "0 777\n");
    // 空の --groups は補助グループを空にする (外側の chroot で補助グループ 777 を持たせてから確かめる)
    assert_eq!(
        result(&["--groups=777", "/", BIN, "--groups=", "/", "id", "-G"]).0,
        "0\n",
        "空の --groups は補助グループを空にする"
    );
    // root の補助グループは残らず、指定したものだけになる。テストのプロセスは補助グループを持たない
    // ことがあるため、外側の chroot で補助グループ 777 を持たせてから、内側の chroot で落ちることを
    // 確かめる (補助グループが昇順になるのは、Linux カーネルが setgroups で並べ替えるため)。
    // UID 4294967294 が既存のユーザー (macOS の nobody、古い RHEL の nfsnobody 等) なら、その補助
    // グループが加わるので飛ばす
    // SAFETY: 引数は整数だけで、結果のポインタは NULL かどうかだけを見る。
    if unsafe { libc::getpwuid(4_294_967_294) }.is_null() {
        assert_eq!(
            result(&[
                "--groups=777",
                "/",
                BIN,
                "--userspec=4294967294:12345",
                "/",
                "id",
                "-G"
            ])
            .0,
            "12345\n"
        );
        assert_eq!(
            result(&[
                "--userspec=4294967294:12345",
                "--groups=23456",
                "/",
                "id",
                "-G"
            ])
            .0,
            "12345 23456\n"
        );
        assert_eq!(
            result(&[
                "--groups=777",
                "/",
                BIN,
                "--userspec=4294967294:12345",
                "--groups=",
                "/",
                "id",
                "-G"
            ])
            .0,
            "12345\n"
        );
    }
}
