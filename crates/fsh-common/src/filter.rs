//! 入力ファイルを順に読み、変換処理 ([`Filter`]) に渡す (GNU の `expand-common.c` の
//! `next_file` 等。expand と unexpand が使う)。
//!
//! GNU と同じく、行の状態 (桁など) はファイルの境界で初期化しない (改行で終わらない
//! ファイルの続きとして次のファイルを読む)。開けないファイルや読み込みエラーは
//! `PROG: FILE: エラー` を表示して次のファイルに進み、終了コードを 1 にする。

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};

use crate::out::Out;
use crate::quote::{shell_quote_os, Style};
use crate::{io_error_message, is_a_directory, open_input, regular_file_metadata, IN_BUF_SIZE};

/// 変換を止める理由。
#[derive(Debug)]
pub enum Stop {
    /// 書き込みエラー。
    Write(io::Error),
    /// 続けられないエラー (メッセージを表示して終了コード 1 で終了する)。
    Fatal(&'static str),
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stop::Write(e) => write!(f, "write error: {}", io_error_message(e)),
            Stop::Fatal(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for Stop {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Stop::Write(e) => Some(e),
            Stop::Fatal(_) => None,
        }
    }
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

/// `files` を順に読んで `filter` に渡す。すべて正常に読めたら `Ok(true)`。
pub fn run(
    files: &[OsString],
    filter: &mut impl Filter,
    out: &mut Out,
    utf8: bool,
) -> Result<bool, Stop> {
    let mut ok = true;
    let mut started = false;
    let mut buf = vec![0; IN_BUF_SIZE];
    let report = |out: &mut Out, name: &OsStr, e: &io::Error| {
        out.report_error(format_args!(
            "{}: {}",
            shell_quote_os(name, Style::IfNeeded, utf8),
            io_error_message(e)
        ));
    };
    for name in files {
        let mut file = match open_input(name) {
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
            .is_some_and(|f| matches!(regular_file_metadata(f), Ok(Some(_))));
        let error = loop {
            if !regular {
                out.flush()?;
            }
            let result = match file.as_mut() {
                None => Err(is_a_directory()),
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

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;

    /// 読んだデータをそのまま書き、呼ばれた回数を数える。
    #[derive(Default)]
    struct Copy {
        started: usize,
        finished: usize,
    }

    impl Filter for Copy {
        fn start(&mut self) -> Result<(), Stop> {
            self.started += 1;
            Ok(())
        }
        fn process(&mut self, data: &[u8], out: &mut Out) -> Result<(), Stop> {
            out.write(data)?;
            Ok(())
        }
        fn finish(&mut self, _out: &mut Out) -> Result<(), Stop> {
            self.finished += 1;
            Ok(())
        }
    }

    #[test]
    fn stop_display() {
        let e = Stop::from(io::Error::new(io::ErrorKind::BrokenPipe, "Broken pipe"));
        assert_eq!(e.to_string(), "write error: Broken pipe");
        assert!(std::error::Error::source(&e).is_some());
        let e = Stop::Fatal("input line is too long");
        assert_eq!(e.to_string(), "input line is too long");
        assert!(std::error::Error::source(&e).is_none());
    }

    #[test]
    fn reads_files_in_order_and_skips_errors() {
        let dir = std::env::temp_dir();
        let id = std::process::id();
        let a = dir.join(format!("fsh-common-filter-a-{id}"));
        let b = dir.join(format!("fsh-common-filter-b-{id}"));
        let missing = dir.join(format!("fsh-common-filter-missing-{id}"));
        let dest = dir.join(format!("fsh-common-filter-out-{id}"));
        std::fs::write(&a, b"abc").unwrap();
        std::fs::write(&b, vec![b'x'; IN_BUF_SIZE + 5]).unwrap();
        let files: Vec<OsString> = [&a, &missing, &b].iter().map(|p| p.into()).collect();
        let mut out = Out::new("fsh-common", File::create(&dest).unwrap());
        let mut filter = Copy::default();
        let ok = run(&files, &mut filter, &mut out, true).unwrap();
        out.flush().unwrap();
        drop(out);
        assert!(!ok);
        assert_eq!((filter.started, filter.finished), (1, 1));
        let mut expected = b"abc".to_vec();
        expected.resize(3 + IN_BUF_SIZE + 5, b'x');
        assert!(std::fs::read(&dest).unwrap() == expected);

        // すべて開けなければ start と finish は呼ばない
        let mut out = Out::new("fsh-common", File::create(&dest).unwrap());
        let mut filter = Copy::default();
        let ok = run(&[missing.into()], &mut filter, &mut out, true).unwrap();
        assert!(!ok);
        assert_eq!((filter.started, filter.finished), (0, 0));
        for p in [a, b, dest] {
            std::fs::remove_file(p).unwrap();
        }
    }
}
