//! `base64`・`base32`・`basenc`: データを符号化・復号する (GNU coreutils 互換)。
//!
//! GNU coreutils 9.4 では 3 つのコマンドが同じ `basenc.c` から作られる。本クレートも
//! 符号化・復号の本体と引数の解析をライブラリとして持ち、`basenc` の実行ファイルのほか、
//! `base64`・`base32` のクレートから [`main`] を呼んで使う。

mod args;
mod decode;
mod encode;

use std::fs::File;
use std::io::{self, Read, Write};
use std::process::ExitCode;

use args::{ArgError, Command, Encoding, Options};
use fsh_common::out::Out;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_a_directory, is_broken_pipe, locale, open_input};

/// どのコマンドとして動くか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Base64,
    Base32,
    Basenc,
}

impl Program {
    fn name(self) -> &'static str {
        match self {
            Program::Base64 => "base64",
            Program::Base32 => "base32",
            Program::Basenc => "basenc",
        }
    }

    fn help(self) -> String {
        let name = self.name();
        let mut s = format!("Usage: {name} [OPTION]... [FILE]\n");
        match self {
            Program::Basenc => {
                s.push_str("basenc encode or decode FILE, or standard input, to standard output.\n")
            }
            Program::Base64 | Program::Base32 => s.push_str(&format!(
                "Base{} encode or decode FILE, or standard input, to standard output.\n",
                &name[4..]
            )),
        }
        s.push_str(
            "\n\
With no FILE, or when FILE is -, read standard input.\n\
\n\
Mandatory arguments to long options are mandatory for short options too.\n",
        );
        if self == Program::Basenc {
            s.push_str(
                "      --base64          same as 'base64' program (RFC4648 section 4)
      --base64url       file- and url-safe base64 (RFC4648 section 5)
      --base32          same as 'base32' program (RFC4648 section 6)
      --base32hex       extended hex alphabet base32 (RFC4648 section 7)
      --base16          hex encoding (RFC4648 section 8)
      --base2msbf       bit string with most significant bit (msb) first
      --base2lsbf       bit string with least significant bit (lsb) first
",
            );
        }
        s.push_str(
            "  -d, --decode          decode data
  -i, --ignore-garbage  when decoding, ignore non-alphabet characters
  -w, --wrap=COLS       wrap encoded lines after COLS character (default 76).
                          Use 0 to disable line wrapping
",
        );
        if self == Program::Basenc {
            s.push_str(
                "      --z85             ascii85-like encoding (ZeroMQ spec:32/Z85);
                        when encoding, input length must be a multiple of 4;
                        when decoding, input length must be a multiple of 5
",
            );
        }
        s.push_str(
            "      --help        display this help and exit
      --version     output version information and exit
",
        );
        if self == Program::Basenc {
            s.push_str(
                "
When decoding, the input may contain newlines in addition to the bytes of
the formal alphabet.  Use --ignore-garbage to attempt to recover
from any other non-alphabet bytes in the encoded stream.
",
            );
        } else {
            s.push_str(&format!(
                "
The data are encoded as described for the {name} alphabet in RFC 4648.
When decoding, the input may contain newlines in addition to the bytes of
the formal {name} alphabet.  Use --ignore-garbage to attempt to recover
from any other non-alphabet bytes in the encoded stream.
"
            ));
        }
        s.push_str("\nfast-shell: <https://github.com/EnSharper/fast-shell>\n");
        s
    }
}

/// 符号化で一度に読む入力の大きさ。GNU のブロック (30720 バイト) の倍数にして、
/// Z85 の長さのエラーの前に出力する範囲を GNU と同じにする。3・4・5 の倍数でもある。
const ENC_CHUNK: usize = 30720 * 8;

/// 復号で一度に読む入力の大きさ。GNU の basenc のブロック (`base_length (4200)`。
/// base64url では 5600 バイト) の倍数にする。
const DEC_CHUNK: usize = 5600 * 48;

/// GNU の basenc で base64url を復号するときのブロックの大きさ。
const URL_BLOCK: usize = 5600;

/// 処理を止める理由。
enum Stop {
    /// 書き込みエラー。
    Write(io::Error),
    /// メッセージを表示して終了コード 1 で終了する。
    Fatal(String),
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Stop::Write(e)
    }
}

/// コマンドの本体。`program` として引数を解析して実行する。
pub fn main(program: Program) -> ExitCode {
    let prog = program.name();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let opts = match args::parse(program, std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(prog, program.help().as_bytes()),
        Ok(Command::Version) => {
            return write_stdout(
                prog,
                format!("{prog} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(prog, &e);
            return ExitCode::FAILURE;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(prog, msg);
            return ExitCode::FAILURE;
        }
    };
    let input = match open_input(&opts.file) {
        Ok(f) => f,
        Err(e) => {
            fsh_common::report_error(
                prog,
                format!(
                    "{}: {}",
                    shell_quote_os(&opts.file, Style::IfNeeded, utf8),
                    io_error_message(&e)
                ),
            );
            return ExitCode::FAILURE;
        }
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => Out::new(prog, file),
        Err(e) => {
            fsh_common::report_error(prog, format!("standard output: {}", io_error_message(&e)));
            return ExitCode::FAILURE;
        }
    };
    let mut input = Input { file: input };
    let result = if opts.decode {
        do_decode(&opts, &mut input, &mut out)
    } else {
        do_encode(&opts, &mut input, &mut out)
    };
    match result.and_then(|()| out.flush().map_err(Stop::Write)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Fatal(msg)) => {
            out.report_error(msg);
            match out.flush() {
                Err(e) if !is_broken_pipe(&e) => write_failure(prog, &e),
                _ => ExitCode::FAILURE,
            }
        }
        Err(Stop::Write(e)) => write_failure(prog, &e),
    }
}

/// 入力。Windows で開けなかったディレクトリは `None` (読むと `Is a directory`)。
struct Input {
    file: Option<File>,
}

impl Input {
    /// `buf` がいっぱいになるか入力が終わるまで読む (GNU の `fread`)。
    /// 読めたバイト数と、読み込みエラー (あれば) を返す。
    fn read_full(&mut self, buf: &mut [u8]) -> (usize, Option<io::Error>) {
        let Some(file) = self.file.as_mut() else {
            return (0, Some(is_a_directory()));
        };
        let mut n = 0;
        while n < buf.len() {
            match file.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return (n, Some(e)),
            }
        }
        (n, None)
    }
}

fn read_error(e: &io::Error) -> Stop {
    Stop::Fatal(format!("read error: {}", io_error_message(e)))
}

/// 符号化 (GNU の `do_encode`)。
fn do_encode(opts: &Options, input: &mut Input, out: &mut Out) -> Result<(), Stop> {
    let encoding = opts.encoding;
    let mut buf = vec![0u8; ENC_CHUNK];
    let mut encoded = Vec::with_capacity(encoding.encoded_len(ENC_CHUNK));
    let mut wrapped = Vec::new();
    let mut wrapper = encode::Wrapper::new(opts.wrap);
    loop {
        let (n, err) = input.read_full(&mut buf);
        let data = &buf[..n];
        if encoding == Encoding::Z85 && n % 4 != 0 {
            // GNU は 30720 バイトのブロックごとに符号化し、長さが 4 の倍数でない最後の
            // ブロックで (そのブロックを出力せずに) エラーにする
            let keep = n / 30720 * 30720;
            emit(
                encoding,
                &data[..keep],
                &mut wrapper,
                &mut encoded,
                &mut wrapped,
                out,
            )?;
            return Err(Stop::Fatal(
                "invalid input (length must be multiple of 4 characters)".to_owned(),
            ));
        }
        if n > 0 {
            emit(
                encoding,
                data,
                &mut wrapper,
                &mut encoded,
                &mut wrapped,
                out,
            )?;
        }
        if let Some(e) = err {
            finish_wrap(&mut wrapper, out)?;
            return Err(read_error(&e));
        }
        if n < buf.len() {
            break;
        }
    }
    finish_wrap(&mut wrapper, out)
}

/// `data` を符号化し、折り返して書く。
fn emit(
    encoding: Encoding,
    data: &[u8],
    wrapper: &mut encode::Wrapper,
    encoded: &mut Vec<u8>,
    wrapped: &mut Vec<u8>,
    out: &mut Out,
) -> io::Result<()> {
    encoded.clear();
    encode::encode(encoding, data, encoded);
    if wrapper.enabled() {
        wrapped.clear();
        wrapper.wrap(encoded, wrapped);
        out.write(wrapped)
    } else {
        out.write(encoded)
    }
}

fn finish_wrap(wrapper: &mut encode::Wrapper, out: &mut Out) -> Result<(), Stop> {
    let mut tail = Vec::new();
    wrapper.finish(&mut tail);
    out.write(&tail)?;
    Ok(())
}

/// 復号 (GNU の `do_decode`)。
fn do_decode(opts: &Options, input: &mut Input, out: &mut Out) -> Result<(), Stop> {
    let mut decoder = decode::decoder(opts.encoding);
    let keep = opts
        .ignore_garbage
        .then(|| decode::keep_table(opts.encoding));
    // base64url では '+' か '/' を含むブロックを (復号せずに) 拒否する
    let reject_std_chars = opts.encoding == Encoding::Base64Url && !opts.ignore_garbage;
    let mut buf = vec![0u8; DEC_CHUNK];
    let mut decoded = vec![0u8; DEC_CHUNK + decode::SLACK];
    let invalid = || Stop::Fatal("invalid input".to_owned());
    loop {
        let (n, err) = input.read_full(&mut buf);
        if let Some(e) = err {
            // GNU は読み込みエラーのブロックを復号せずに終了する
            return Err(read_error(&e));
        }
        let mut len = n;
        if let Some(keep) = &keep {
            len = filter(&mut buf[..n], keep);
        }
        let data = &buf[..len];
        let blocks = if reject_std_chars {
            data.chunks(URL_BLOCK).collect::<Vec<_>>()
        } else {
            vec![data]
        };
        for block in blocks {
            if reject_std_chars && block.iter().any(|&c| c == b'+' || c == b'/') {
                return Err(invalid());
            }
            let (k, ok) = decoder.decode(block, &mut decoded);
            out.write(&decoded[..k])?;
            if !ok {
                return Err(invalid());
            }
        }
        if n < buf.len() {
            break;
        }
    }
    let (k, ok) = decoder.finish(&mut decoded);
    out.write(&decoded[..k])?;
    if !ok {
        return Err(invalid());
    }
    Ok(())
}

/// `-i`: 残すバイトだけを前に詰め、残した長さを返す。
fn filter(data: &mut [u8], keep: &[bool; 256]) -> usize {
    let mut n = 0;
    for i in 0..data.len() {
        let c = data[i];
        data[n] = c;
        n += usize::from(keep[usize::from(c)]);
    }
    n
}

fn write_stdout(prog: &str, data: &[u8]) -> ExitCode {
    let mut out = io::stdout().lock();
    match out.write_all(data).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => write_failure(prog, &e),
    }
}

/// 書き込みエラーの終了処理 (GNU の `write_error` / `close_stdout`)。
fn write_failure(prog: &str, e: &io::Error) -> ExitCode {
    // 読み手が先に終了した場合は静かに終了する
    if is_broken_pipe(e) {
        return ExitCode::SUCCESS;
    }
    fsh_common::report_error(prog, format!("write error: {}", io_error_message(e)));
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_compacts() {
        let keep = decode::keep_table(Encoding::Base64);
        let mut data = *b"Zm 9v\n!Y=";
        let n = filter(&mut data, &keep);
        assert_eq!(&data[..n], b"Zm9vY=");
    }

    #[test]
    fn chunk_sizes() {
        assert_eq!(ENC_CHUNK % 60, 0);
        assert_eq!(DEC_CHUNK % URL_BLOCK, 0);
    }
}
