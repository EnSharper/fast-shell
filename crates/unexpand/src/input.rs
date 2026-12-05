//! 入力ファイルを順に読み、変換処理に渡す (GNU の `expand-common.c` の `next_file` 等)。
//!
//! GNU と同じく、行の状態 (桁など) はファイルの境界で初期化しない (改行で終わらない
//! ファイルの続きとして次のファイルを読む)。開けないファイルや読み込みエラーは
//! `PROG: FILE: エラー` を表示して次のファイルに進み、終了コードを 1 にする。
//!
//! expand と unexpand で同じ内容のファイルを置いている (共通化の候補)。

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read};

use fsh_common::io_error_message;
use fsh_common::quote::{shell_quote_os, Style};

use fsh_common::out::Out;

/// 変換を止める理由。
#[derive(Debug)]
pub enum Stop {
    /// 書き込みエラー。
    Write(io::Error),
    /// 続けられないエラー (メッセージを表示して終了コード 1 で終了する)。
    Fatal(&'static str),
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Stop::Write(e)
    }
}

/// 入力を変換して出力する処理。状態はファイルをまたいで引き継ぐ。
pub trait Filter {
    /// 最初のファイルを開けた後、読む前に 1 回だけ呼ぶ。
    fn start(&mut self) -> Result<(), Stop> {
        Ok(())
    }
    /// 読んだデータ `data` を変換して出力する。
    fn process(&mut self, data: &[u8], out: &mut Out) -> Result<(), Stop>;
    /// すべての入力を読んだ後に呼ぶ (最初のファイルを開けた場合だけ)。
    fn finish(&mut self, _out: &mut Out) -> Result<(), Stop> {
        Ok(())
    }
}

/// `name` (`-` は標準入力) を開く。Windows ではディレクトリを開くとアクセス拒否になるため、
/// Unix (開けるが読むと EISDIR) と同じく読み込みエラーになる入力 (`None`) にする。
fn open(name: &OsStr) -> io::Result<Option<File>> {
    let opened = if name == "-" {
        fsh_common::stdin_file()
    } else {
        File::open(name)
    };
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(e)
            if cfg!(windows)
                && e.kind() == io::ErrorKind::PermissionDenied
                && fs::metadata(name).is_ok_and(|m| m.is_dir()) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// `files` を順に読んで `filter` に渡す。すべて正常に読めたら `Ok(true)`。
pub fn run(
    files: &[OsString],
    filter: &mut impl Filter,
    out: &mut Out,
    utf8: bool,
) -> Result<bool, Stop> {
    let mut ok = true;
    let mut started = false;
    let mut buf = vec![0; fsh_common::IN_BUF_SIZE];
    let report = |out: &mut Out, name: &OsStr, e: &io::Error| {
        out.report_error(
            crate::PROG,
            &format!(
                "{}: {}",
                shell_quote_os(name, Style::IfNeeded, utf8),
                io_error_message(e)
            ),
        );
    };
    for name in files {
        let mut file = match open(name) {
            Ok(f) => f,
            Err(e) => {
                report(out, name, &e);
                ok = false;
                continue;
            }
        };
        if !started {
            started = true;
            filter.start()?;
        }
        // 通常ファイル以外 (パイプ・端末) は、読み込みで待つ前に出力を書き出す
        let regular = file
            .as_ref()
            .is_some_and(|f| matches!(fsh_common::regular_file_metadata(f), Ok(Some(_))));
        let error = loop {
            if !regular {
                out.flush()?;
            }
            let result = match file.as_mut() {
                None => Err(io::Error::other("Is a directory")),
                Some(f) => loop {
                    match f.read(&mut buf) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        r => break r,
                    }
                },
            };
            match result {
                Ok(0) => break None,
                Ok(n) => filter.process(&buf[..n], out)?,
                Err(e) => break Some(e),
            }
        };
        if let Some(e) = error {
            report(out, name, &e);
            ok = false;
        }
    }
    if started {
        filter.finish(out)?;
    }
    Ok(ok)
}
