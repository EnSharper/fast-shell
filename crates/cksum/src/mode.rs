//! どのコマンドとして動くか (GNU 9.4 の `digest.c` を `-DHASH_ALGO_*` を変えてビルドしたものに当たる)。

use crate::algo::Algo;

/// コマンドの種類。
///
/// `Cksum` は `HASH_ALGO_CKSUM` でビルドした `cksum`、ほかは各アルゴリズム専用のコマンド
/// (`md5sum` 等。以下「単独のコマンド」と呼ぶ) に当たる。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Cksum,
    Md5sum,
    Sha1sum,
    Sha224sum,
    Sha256sum,
    Sha384sum,
    Sha512sum,
    B2sum,
}

impl Mode {
    /// プログラム名 (エラーメッセージの先頭などに使う)。
    pub fn prog(self) -> &'static str {
        match self {
            Mode::Cksum => "cksum",
            Mode::Md5sum => "md5sum",
            Mode::Sha1sum => "sha1sum",
            Mode::Sha224sum => "sha224sum",
            Mode::Sha256sum => "sha256sum",
            Mode::Sha384sum => "sha384sum",
            Mode::Sha512sum => "sha512sum",
            Mode::B2sum => "b2sum",
        }
    }

    /// 単独のコマンドのアルゴリズム (`cksum` なら `None`)。
    pub(crate) fn fixed_algo(self) -> Option<Algo> {
        match self {
            Mode::Cksum => None,
            Mode::Md5sum => Some(Algo::Md5),
            Mode::Sha1sum => Some(Algo::Sha1),
            Mode::Sha224sum => Some(Algo::Sha224),
            Mode::Sha256sum => Some(Algo::Sha256),
            Mode::Sha384sum => Some(Algo::Sha384),
            Mode::Sha512sum => Some(Algo::Sha512),
            Mode::B2sum => Some(Algo::Blake2b),
        }
    }

    /// `-l` (ダイジェスト長) を受け付けるか (GNU の `HASH_ALGO_BLAKE2 || HASH_ALGO_CKSUM`)。
    pub(crate) fn has_length(self) -> bool {
        matches!(self, Mode::Cksum | Mode::B2sum)
    }

    /// ヘルプの文面。
    pub(crate) fn help(self) -> String {
        let Some(algo) = self.fixed_algo() else {
            return CKSUM_HELP.to_owned();
        };
        let prog = self.prog();
        let reference = match self {
            Mode::Md5sum => "RFC 1321",
            Mode::Sha1sum => "FIPS-180-1",
            Mode::Sha224sum => "RFC 3874",
            Mode::B2sum => "RFC 7693",
            _ => "FIPS-180-2",
        };
        let mut s = format!(
            "Usage: {prog} [OPTION]... [FILE]...\n\
             Print or check {} ({}-bit) checksums.\n\
             \n\
             With no FILE, or when FILE is -, read standard input.\n",
            algo.tag(),
            algo.bits()
        );
        if self.has_length() {
            s.push_str(
                "\nMandatory arguments to long options are mandatory for short options too.\n",
            );
        }
        s.push_str(
            "  -b, --binary          read in binary mode\n\
             \x20 -c, --check           read checksums from the FILEs and check them\n",
        );
        if self.has_length() {
            s.push_str(
                "  -l, --length=BITS     digest length in bits; must not exceed the max for\n\
                 \x20                         the blake2 algorithm and must be a multiple of 8\n",
            );
        }
        s.push_str(STANDALONE_HELP_TAIL);
        s.push_str(&format!(
            "\nThe sums are computed as described in {reference}.\n{STANDALONE_HELP_NOTE}"
        ));
        s
    }
}

const STANDALONE_HELP_TAIL: &str = "      --tag             create a BSD-style checksum
  -t, --text            read in text mode (default)
  -z, --zero            end each output line with NUL, not newline,
                          and disable file name escaping

The following five options are useful only when verifying checksums:
      --ignore-missing  don't fail or report status for missing files
      --quiet           don't print OK for each successfully verified file
      --status          don't output anything, status code shows success
      --strict          exit non-zero for improperly formatted checksum lines
  -w, --warn            warn about improperly formatted checksum lines

      --help        display this help and exit
      --version     output version information and exit
";

const STANDALONE_HELP_NOTE: &str = "\
When checking, the input should be a former output of this program.
The default mode is to print a line with: checksum, a space,
a character indicating input mode ('*' for binary, ' ' for text
or where binary is insignificant), and name for each FILE.

Note: There is no difference between binary mode and text mode on GNU systems.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

const CKSUM_HELP: &str = "\
Usage: cksum [OPTION]... [FILE]...
Print or verify checksums.
By default use the 32 bit CRC algorithm.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -a, --algorithm=TYPE  select the digest type to use.  See DIGEST below.
      --base64          emit base64-encoded digests, not hexadecimal
  -c, --check           read checksums from the FILEs and check them
  -l, --length=BITS     digest length in bits; must not exceed the max for
                          the blake2 algorithm and must be a multiple of 8
      --raw             emit a raw binary digest, not hexadecimal
      --tag             create a BSD-style checksum (the default)
      --untagged        create a reversed style checksum, without digest type
  -z, --zero            end each output line with NUL, not newline,
                          and disable file name escaping

The following five options are useful only when verifying checksums:
      --ignore-missing  don't fail or report status for missing files
      --quiet           don't print OK for each successfully verified file
      --status          don't output anything, status code shows success
      --strict          exit non-zero for improperly formatted checksum lines
  -w, --warn            warn about improperly formatted checksum lines

      --debug           indicate which implementation used
      --help        display this help and exit
      --version     output version information and exit

DIGEST determines the digest algorithm and default output format:
  sysv      (equivalent to sum -s)
  bsd       (equivalent to sum -r)
  crc       (equivalent to cksum)
  md5       (equivalent to md5sum)
  sha1      (equivalent to sha1sum)
  sha224    (equivalent to sha224sum)
  sha256    (equivalent to sha256sum)
  sha384    (equivalent to sha384sum)
  sha512    (equivalent to sha512sum)
  blake2b   (equivalent to b2sum)
  sm3       (only available through cksum)

When checking, the input should be a former output of this program,
or equivalent standalone program.

fast-shell: <https://github.com/EnSharper/fast-shell>
";
