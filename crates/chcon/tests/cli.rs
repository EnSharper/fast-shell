//! `chcon` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `chcon` (SELinux が無効な Linux) の出力に合わせている。
//! コンテキストを実際に変えるのは、テストごとに作る一時ディレクトリの中のファイルだけ。
//! SELinux が有効なシステムでは、ファイルにコンテキストが付いているなど結果が変わるため、
//! 引数の解析以外のテストは行わない。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_chcon");

const TRY_HELP: &str = "Try 'chcon --help' for more information.\n";

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-chcon-{}-{name}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    run_env(dir, args, &[])
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn err(msg: &str) -> (String, String, i32) {
    (String::new(), msg.to_owned(), 1)
}

/// SELinux が有効そうか (selinuxfs がある)。
fn selinux_present() -> bool {
    Path::new("/sys/fs/selinux/enforce").exists() || Path::new("/selinux/enforce").exists()
}

#[cfg(target_os = "linux")]
mod xattr {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    fn c(path: &Path) -> CString {
        CString::new(path.as_os_str().as_bytes()).unwrap()
    }

    /// `security.selinux` の値 (シンボリックリンクは辿らない)。無ければ `None`。
    pub fn get(path: &Path) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; 1024];
        let p = c(path);
        // SAFETY: p・名前は NUL で終わる文字列で、buf は buf.len() バイト書き込める。
        let n = unsafe {
            libc::lgetxattr(
                p.as_ptr(),
                c"security.selinux".as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        let n = usize::try_from(n).ok()?;
        buf.truncate(n);
        Some(buf)
    }

    /// `security.selinux` を書く (root でなければ失敗する)。成功したら真。
    pub fn set(path: &Path, value: &[u8]) -> bool {
        let p = c(path);
        // SAFETY: p・名前は NUL で終わる文字列で、value は value.len() バイト読める。
        unsafe {
            libc::lsetxattr(
                p.as_ptr(),
                c"security.selinux".as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            ) == 0
        }
    }

    pub fn is_root() -> bool {
        // SAFETY: 引数の無いシステムコール。
        unsafe { libc::geteuid() == 0 }
    }
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    let cases: [(&[&str], &str); 10] = [
        (&[], "chcon: missing operand"),
        (&["-v"], "chcon: missing operand"),
        (&["u:r:t"], "chcon: missing operand after 'u:r:t'"),
        (&["--", "-v"], "chcon: missing operand after '-v'"),
        (&["-t", "x"], "chcon: missing operand"),
        (&["--reference=f"], "chcon: missing operand"),
        (&["-f", "x", "y"], "chcon: invalid option -- 'f'"),
        (
            &["--re", "x", "f"],
            "chcon: option '--re' is ambiguous; possibilities: '--recursive' '--reference'",
        ),
        (&["--type"], "chcon: option '--type' requires an argument"),
        (&["-u"], "chcon: option requires an argument -- 'u'"),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args)),
            err(&format!("{msg}\n{TRY_HELP}")),
            "{args:?}"
        );
    }
    let fatal: [(&[&str], &str); 3] = [
        (
            &["-R", "--dereference", "x", "f"],
            "chcon: -R --dereference requires either -H or -L",
        ),
        (&["-RL", "-h", "x", "f"], "chcon: -R -h requires -P"),
        // 検査はオペランドの不足より先
        (&["-RH", "--no-dereference"], "chcon: -R -h requires -P"),
    ];
    for (args, msg) in fatal {
        assert_eq!(
            result(run_in(&dir, args)),
            err(&format!("{msg}\n")),
            "{args:?}"
        );
    }
    assert_eq!(
        result(run_env(&dir, &["x"], &[("LC_ALL", "C.UTF-8")])),
        err(&format!(
            "chcon: missing operand after \u{2018}x\u{2019}\n{TRY_HELP}"
        ))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    let dir = temp_dir("help");
    for args in [&["--help"][..], &["--help", "-f"], &["x", "--he"]] {
        let (out, e, code) = result(run_in(&dir, args));
        assert_eq!((e.as_str(), code), ("", 0), "{args:?}");
        assert!(
            out.starts_with("Usage: chcon [OPTION]... CONTEXT FILE...\n"),
            "{out}"
        );
        assert!(out
            .contains("  -l, --range=RANGE      set range RANGE in the target security context\n"));
    }
    let (out, e, code) = result(run_in(&dir, &["--vers"]));
    assert_eq!(
        (out, e, code),
        (
            format!("chcon (fast-shell) {}\n", env!("CARGO_PKG_VERSION")),
            String::new(),
            0
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn reference_errors() {
    if selinux_present() {
        return;
    }
    let dir = temp_dir("ref");
    std::fs::write(dir.join("f"), b"").unwrap();
    let r = result(run_in(&dir, &["--reference=nosuch", "-t", "x", "f"]));
    if cfg!(target_os = "linux") {
        // 参照のファイルを読む前に競合を調べない (GNU と同じ順序)
        assert_eq!(
            r,
            err("chcon: failed to get security context of 'nosuch': No such file or directory\n")
        );
        assert_eq!(
            result(run_in(&dir, &["--reference=f", "f"])),
            err("chcon: failed to get security context of 'f': No data available\n")
        );
    } else {
        assert_eq!(
            r,
            err("chcon: failed to get security context of 'nosuch': Operation not supported\n")
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn unlabeled_files() {
    if selinux_present() {
        return;
    }
    let dir = temp_dir("unlabeled");
    std::fs::create_dir_all(dir.join("d/e")).unwrap();
    std::fs::write(dir.join("d/e/x"), b"").unwrap();
    std::fs::write(dir.join("f"), b"").unwrap();
    let r = result(run_in(&dir, &["-v", "-t", "x", "f", "nosuch"]));
    if cfg!(target_os = "linux") {
        assert_eq!(
            r,
            (
                "changing security context of 'f'\n".to_owned(),
                "chcon: can't apply partial context to unlabeled file 'f'\n\
                 chcon: cannot access 'nosuch': No such file or directory\n"
                    .to_owned(),
                1
            )
        );
        // 木の中のファイルは名前だけで表示する (GNU の fts_accpath)。-L では完全な名前
        assert_eq!(
            result(run_in(&dir, &["-R", "-u", "x", "d"])),
            err("chcon: can't apply partial context to unlabeled file 'x'\n\
                 chcon: can't apply partial context to unlabeled file 'e'\n\
                 chcon: can't apply partial context to unlabeled file 'd'\n")
        );
        assert_eq!(
            result(run_in(&dir, &["-RLv", "-u", "x", "d"])),
            (
                "changing security context of 'd/e/x'\n\
                 changing security context of 'd/e'\n\
                 changing security context of 'd'\n"
                    .to_owned(),
                "chcon: can't apply partial context to unlabeled file 'd/e/x'\n\
                 chcon: can't apply partial context to unlabeled file 'd/e'\n\
                 chcon: can't apply partial context to unlabeled file 'd'\n"
                    .to_owned(),
                1
            )
        );
    } else if cfg!(unix) {
        assert_eq!(
            r,
            (
                "changing security context of 'f'\n".to_owned(),
                "chcon: failed to get security context of 'f': Operation not supported\n\
                 chcon: cannot access 'nosuch': No such file or directory\n"
                    .to_owned(),
                1
            )
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn set_full_context() {
    if selinux_present() {
        return;
    }
    let dir = temp_dir("full");
    std::fs::create_dir_all(dir.join("d")).unwrap();
    std::fs::write(dir.join("d/x"), b"").unwrap();
    std::fs::write(dir.join("f"), b"").unwrap();
    std::os::unix::fs::symlink("f", dir.join("l")).unwrap();
    let r = result(run_in(&dir, &["-R", "u:r:t:s0", "d", "f"]));
    // security.* の拡張属性を書けるのは CAP_SYS_ADMIN を持つか、カーネルによってはファイルの所有者
    if r.2 == 0 {
        assert_eq!(r, (String::new(), String::new(), 0));
        for p in ["d", "d/x", "f"] {
            assert_eq!(
                xattr::get(&dir.join(p)).as_deref(),
                Some(&b"u:r:t:s0\0"[..]),
                "{p}"
            );
        }
        // 一部の指定は今のコンテキストを元にする (user, range, role, type の順に変える)
        assert_eq!(
            result(run_in(&dir, &["-t", "nt", "-l", "s1:c0 c1", "f"])),
            (String::new(), String::new(), 0)
        );
        assert_eq!(
            xattr::get(&dir.join("f")).as_deref(),
            Some(&b"u:r:nt:s1:c0 c1\0"[..])
        );
        assert_eq!(
            result(run_in(&dir, &["-t", "a:b", "-u", "c d", "f"])),
            err(
                "chcon: failed to set user security context component to 'c d': Invalid argument\n\
                 chcon: failed to set type security context component to 'a:b': Invalid argument\n"
            )
        );
        // -h はシンボリックリンク自体、既定は参照先
        assert_eq!(
            result(run_in(&dir, &["-h", "--reference=d", "l"])),
            (String::new(), String::new(), 0)
        );
        assert_eq!(
            xattr::get(&dir.join("l")).as_deref(),
            Some(&b"u:r:t:s0\0"[..])
        );
        assert!(xattr::set(&dir.join("d/x"), b"bad\0"));
        assert_eq!(
            result(run_in(&dir, &["-r", "x", "d/x"])),
            err("chcon: failed to create security context: 'bad': Invalid argument\n")
        );
    } else {
        assert_eq!(
            r,
            err(
                "chcon: failed to change context of 'x' to 'u:r:t:s0': Operation not permitted\n\
                 chcon: failed to change context of 'd' to 'u:r:t:s0': Operation not permitted\n\
                 chcon: failed to change context of 'f' to 'u:r:t:s0': Operation not permitted\n"
            )
        );
    }
    // `/` の扱いは、判定が壊れても何も書き換えない指定で確かめる: 使えない文字を含むユーザーは
    // コンテキストの付いたファイルでも置き換えに失敗し (`failed to set user ...`)、付いていない
    // ファイルは一部の指定では変わらない。ただし判定が退行するとファイルシステム全体を走査する
    // (FUSE やネットワークのマウントで長引く・止まる) ので、root では実行しない
    if !xattr::is_root() {
        assert_eq!(
            result(run_in(&dir, &["-R", "--preserve-root", "-u", "a b", "/"])),
            err("chcon: it is dangerous to operate recursively on '/'\n\
                 chcon: use --no-preserve-root to override this failsafe\n")
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 作業ディレクトリを読めなくても (`/proc/self/fd` で処理できないときに作業ディレクトリを移す
/// 経路で) 止まらない (gnulib の `save_cwd` と同じく `O_PATH` で開く)。root は権限を無視するので、
/// root でないときだけ確かめる。
#[cfg(target_os = "linux")]
#[test]
fn unreadable_cwd() {
    use std::os::unix::fs::PermissionsExt;
    if selinux_present() || xattr::is_root() {
        return;
    }
    let dir = temp_dir("cwd");
    std::fs::create_dir_all(dir.join("cwd")).unwrap();
    std::fs::create_dir_all(dir.join("d/s")).unwrap();
    std::fs::write(dir.join("d/s/b"), b"").unwrap();
    let mode = |p: &str, m: u32| {
        std::fs::set_permissions(dir.join(p), std::fs::Permissions::from_mode(m)).unwrap();
    };
    mode("cwd", 0o311);
    mode("d/s", 0o444);
    let r = result(run_in(&dir.join("cwd"), &["-Rv", "-t", "x", "../d"]));
    mode("cwd", 0o755);
    mode("d/s", 0o755);
    assert_eq!(
        r,
        (
            "changing security context of '../d/s/b'\n\
             changing security context of '../d/s'\n\
             changing security context of '../d'\n"
                .to_owned(),
            "chcon: failed to get security context of 'b': Permission denied\n\
             chcon: can't apply partial context to unlabeled file 's'\n\
             chcon: can't apply partial context to unlabeled file '../d'\n"
                .to_owned(),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(not(target_os = "linux"))]
#[test]
fn set_full_context_unsupported() {
    let dir = temp_dir("full");
    std::fs::write(dir.join("f"), b"").unwrap();
    assert_eq!(
        result(run_in(&dir, &["-v", "u:r:t", "f"])),
        (
            "changing security context of 'f'\n".to_owned(),
            "chcon: failed to change context of 'f' to 'u:r:t': Operation not supported\n"
                .to_owned(),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
