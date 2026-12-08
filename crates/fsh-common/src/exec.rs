//! `exec` でコマンドに置き換わるコマンド (nice・nohup・runcon・stdbuf・chroot・env・timeout) の
//! 共通処理: 終了コードと、Unix の `execvp`・`execv` の呼び出し。
//!
//! GNU の各コマンドは、自分自身のエラーを `EXIT_CANCELED` (125) で、コマンドを実行できなかった
//! ことを `exec` の `errno` で 126 (`EXIT_CANNOT_INVOKE`) と 127 (`EXIT_ENOENT`) に分けて返す
//! (system.h の `exit_status` の列挙)。

use std::io;

/// コマンド自体のエラー (GNU の `EXIT_CANCELED`)。
pub const EXIT_CANCELED: i32 = 125;
/// コマンドが見つかったが実行できない (GNU の `EXIT_CANNOT_INVOKE`)。
pub const EXIT_CANNOT_INVOKE: i32 = 126;
/// コマンドが見つからない (GNU の `EXIT_ENOENT`)。
pub const EXIT_ENOENT: i32 = 127;

/// コマンドを実行できなかったときの終了コード。
///
/// GNU と同じく、`errno` が `ENOENT` なら [`EXIT_ENOENT`] (127)、それ以外なら
/// [`EXIT_CANNOT_INVOKE`] (126)。
pub fn exec_status(err: &io::Error) -> i32 {
    if err.kind() == io::ErrorKind::NotFound {
        EXIT_ENOENT
    } else {
        EXIT_CANNOT_INVOKE
    }
}

/// `execvp (command[0], command)` でコマンドに置き換わる (`PATH` を探す)。戻るのは失敗したときだけで、
/// その `errno` を返す。
///
/// 直前に [`crate::stdfds::reclose`] を呼び、起動時に閉じていた標準入出力を GNU と同じく閉じたまま
/// コマンドに渡す (`exec` に失敗した後のメッセージも、GNU と同じく閉じた fd に書いて失敗する)。
/// 引数が NUL を含んでいれば `exec` せずに `EINVAL` を返す (OS から受け取った引数は NUL を含まない)。
///
/// # Panics
///
/// `command` が空の場合。
///
/// # Safety
///
/// [`crate::stdfds::reclose`] と同じ。起動時に閉じていた fd 0〜2 を所有する値が生きていないこと。
#[cfg(unix)]
pub unsafe fn execvp(command: &[std::ffi::OsString]) -> io::Error {
    // SAFETY: 呼び出し側の保証をそのまま引き継ぐ。
    unsafe { exec(command, true) }
}

/// `execv (command[0], command)` でコマンドに置き換わる (`PATH` を探さない。runcon の `-c`)。
/// それ以外は [`execvp`] と同じ。
///
/// # Panics
///
/// `command` が空の場合。
///
/// # Safety
///
/// [`execvp`] と同じ。
#[cfg(unix)]
pub unsafe fn execv(command: &[std::ffi::OsString]) -> io::Error {
    // SAFETY: 呼び出し側の保証をそのまま引き継ぐ。
    unsafe { exec(command, false) }
}

/// [`execvp`]・[`execv`] の本体。
///
/// # Safety
///
/// [`execvp`] と同じ。
#[cfg(unix)]
unsafe fn exec(command: &[std::ffi::OsString], search_path: bool) -> io::Error {
    use std::ffi::{c_char, CString};
    use std::os::unix::ffi::OsStrExt;

    assert!(!command.is_empty(), "実行するコマンドが無い");
    let args = match command
        .iter()
        .map(|a| CString::new(a.as_bytes()))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(args) => args,
        Err(_) => return io::Error::from_raw_os_error(libc::EINVAL),
    };
    let mut argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
    argv.push(std::ptr::null());
    // SAFETY: 起動時に閉じていた fd 0〜2 を所有する値が無いことは呼び出し側が保証し、
    // この直後に exec する。
    unsafe { crate::stdfds::reclose() };
    // SAFETY: argv は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列で、
    // 呼び出しの間は `args` が保持する。
    unsafe {
        if search_path {
            libc::execvp(argv[0], argv.as_ptr());
        } else {
            libc::execv(argv[0], argv.as_ptr());
        }
    }
    io::Error::last_os_error()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_from_errno() {
        assert_eq!(exec_status(&io::Error::from(io::ErrorKind::NotFound)), 127);
        assert_eq!(
            exec_status(&io::Error::from(io::ErrorKind::PermissionDenied)),
            126
        );
        #[cfg(unix)]
        {
            assert_eq!(
                exec_status(&io::Error::from_raw_os_error(libc::ENOENT)),
                127
            );
            assert_eq!(
                exec_status(&io::Error::from_raw_os_error(libc::EACCES)),
                126
            );
            assert_eq!(
                exec_status(&io::Error::from_raw_os_error(libc::ENOEXEC)),
                126
            );
        }
    }

    // exec に失敗する場合だけを試す (成功するとテストのプロセスが置き換わる)。起動時に閉じていた
    // fd が無ければ reclose は何もしない。
    #[cfg(unix)]
    #[test]
    fn exec_failures() {
        use std::ffi::OsString;
        let cmd = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
        let missing = format!("fsh-common-no-such-command-{}", std::process::id());

        // SAFETY: テストは fd 0〜2 を所有する値を作らない。
        let e = unsafe { execvp(&cmd(&[&missing])) };
        assert_eq!(e.raw_os_error(), Some(libc::ENOENT));
        assert_eq!(exec_status(&e), 127);

        // execv は PATH を探さないので、`sh` は作業ディレクトリ (クレートのディレクトリ) の
        // 中のファイルになり、見つからない
        // SAFETY: 同上。
        let e = unsafe { execv(&cmd(&["sh", "-c", "exit 0"])) };
        assert_eq!(e.raw_os_error(), Some(libc::ENOENT));

        // ディレクトリは実行できない
        // SAFETY: 同上。
        let e = unsafe { execvp(&cmd(&["/"])) };
        assert_eq!(e.raw_os_error(), Some(libc::EACCES));
        assert_eq!(exec_status(&e), 126);

        // NUL を含む引数は exec しない
        let nul = vec![OsString::from("sh"), OsString::from("a\0b")];
        // SAFETY: 同上。
        let e = unsafe { execvp(&nul) };
        assert_eq!(e.raw_os_error(), Some(libc::EINVAL));
    }
}
