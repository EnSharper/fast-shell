//! 結果の出力。
//!
//! GNU は標準出力を行バッファにして、行ごとにすぐ書き出す (並行して動くプロセスの出力が
//! 混ざらないように)。同じく 1 行 (1 ファイルの結果) ごとに 1 回の書き込みで出力する。

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Write};

use fsh_common::osstr;

use crate::algo::{Algo, Output, BLAKE2B_MAX_BITS};
use crate::args::Options;
use crate::sum;

/// 標準出力。
pub struct Out {
    file: File,
    /// 書き込みに失敗したか (EPIPE 以外)。以降は書き込まない。
    failed: bool,
}

impl Out {
    pub fn new() -> io::Result<Out> {
        Ok(Out {
            file: fsh_common::stdout_file()?,
            failed: false,
        })
    }

    /// `data` を書く。EPIPE なら静かに終了する。その他のエラーは覚えておき、
    /// 終了時に報告する (GNU と同じく残りの処理は続ける)。
    pub fn write(&mut self, data: &[u8]) {
        if self.failed || data.is_empty() {
            return;
        }
        if let Err(e) = self.file.write_all(data) {
            if fsh_common::is_broken_pipe(&e) {
                std::process::exit(0);
            }
            self.failed = true;
        }
    }

    pub fn failed(&self) -> bool {
        self.failed
    }
}

/// ファイル名に `\`・改行・復帰が含まれるか (GNU の `problematic_chars`)。
pub fn problematic_chars(name: &[u8]) -> bool {
    name.iter().any(|&c| matches!(c, b'\\' | b'\n' | b'\r'))
}

/// ファイル名を書く。`escape` なら改行・復帰・`\` をエスケープする (GNU の `print_filename`)。
pub fn push_filename(line: &mut Vec<u8>, name: &[u8], escape: bool) {
    if !escape {
        line.extend_from_slice(name);
        return;
    }
    for &c in name {
        match c {
            b'\n' => line.extend_from_slice(b"\\n"),
            b'\r' => line.extend_from_slice(b"\\r"),
            b'\\' => line.extend_from_slice(b"\\\\"),
            _ => line.push(c),
        }
    }
}

pub fn push_hex(line: &mut Vec<u8>, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &b in bytes {
        line.push(HEX[usize::from(b >> 4)]);
        line.push(HEX[usize::from(b & 0xf)]);
    }
}

/// Base64 (RFC 4648、`=` で埋める) で書く。
pub fn push_base64(line: &mut Vec<u8>, bytes: &[u8]) {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        line.push(B64[(n >> 18) as usize & 63]);
        line.push(B64[(n >> 12) as usize & 63]);
        line.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        line.push(if chunk.len() > 2 {
            B64[n as usize & 63]
        } else {
            b'='
        });
    }
}

/// 1 ファイルの結果の行 (GNU の `output_bsd`・`output_sysv`・`output_crc`・`output_file`) を作る。
pub fn format_result(
    line: &mut Vec<u8>,
    opts: &Options,
    file: &OsStr,
    result: &Output,
    length: u64,
) {
    let name = osstr::to_bytes(file);
    match *result {
        Output::Sum16(c) => {
            if opts.raw {
                line.extend_from_slice(&c.to_be_bytes());
                return;
            }
            if opts.algo == Algo::Bsd {
                let _ = write!(line, "{c:05} {:>5}", sum::blocks(length, 1024));
            } else {
                let _ = write!(line, "{c} {}", sum::blocks(length, 512));
            }
            push_plain_name(line, opts, &name);
        }
        Output::Crc(c) => {
            if opts.raw {
                line.extend_from_slice(&c.to_be_bytes());
                return;
            }
            let _ = write!(line, "{c} {length}");
            push_plain_name(line, opts, &name);
        }
        Output::Digest(ref digest) => {
            let n = (opts.digest_bits / 8) as usize;
            let digest = &digest[..n.min(digest.len())];
            if opts.raw {
                line.extend_from_slice(digest);
                return;
            }
            let escape = opts.delim == b'\n' && problematic_chars(&name);
            if escape {
                line.push(b'\\');
            }
            if opts.tagged {
                line.extend_from_slice(opts.algo.tag().as_bytes());
                if opts.algo == Algo::Blake2b && opts.digest_bits < BLAKE2B_MAX_BITS {
                    let _ = write!(line, "-{}", opts.digest_bits);
                }
                line.extend_from_slice(b" (");
                push_filename(line, &name, escape);
                line.extend_from_slice(b") = ");
            }
            if opts.base64 {
                push_base64(line, digest);
            } else {
                push_hex(line, digest);
            }
            if !opts.tagged {
                line.push(b' ');
                line.push(if opts.binary { b'*' } else { b' ' });
                push_filename(line, &name, escape);
            }
            line.push(opts.delim);
        }
    }
}

/// `sysv`・`bsd`・`crc` の行の残り (ファイル名を指定していれば ` NAME`) と区切り。
fn push_plain_name(line: &mut Vec<u8>, opts: &Options, name: &[u8]) {
    if opts.files_given {
        line.push(b' ');
        line.extend_from_slice(name);
    }
    line.push(opts.delim);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(data: &[u8]) -> String {
        let mut v = Vec::new();
        push_base64(&mut v, data);
        String::from_utf8(v).unwrap()
    }

    #[test]
    fn base64_encoding() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn filename_escape() {
        let mut v = Vec::new();
        push_filename(&mut v, b"a\nb\\c\rd", true);
        assert_eq!(v, b"a\\nb\\\\c\\rd");
        assert!(problematic_chars(b"a\\"));
        assert!(!problematic_chars(b"a b"));
    }
}
