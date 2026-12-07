//! コマンドライン引数の 1 回目の解析 (GNU coreutils 9.4 の stty.c の `main` の getopt のループ)。
//!
//! GNU は `getopt_long (…, "-agF:", …)` を `opterr = 0` で呼び、解釈できない引数
//! (オペランド・不明なオプション・引数の無い `-F` など) に出会うと、その引数を丸ごと残して
//! 次の引数から getopt を初めからやり直す。解釈できたオプションは引数の並びから消し、
//! 残ったものを 2 回目の解析 (設定の適用) に回す。
//!
//! - 短いオプションのまとまり (`-ag`) の途中で不明な文字に出会った場合も、まとまり全体を残す
//!   (それまでに解釈した `-a` 等は有効なまま。`stty -all` は `-a` が効いて
//!   `when specifying an output style, modes may not be set` になる)。
//! - 先頭が `-` の getopt (`RETURN_IN_ORDER`) なので `POSIXLY_CORRECT` の影響を受けない。
//! - `--` は getopt を終える。`--` とその後ろは消されずに 2 回目の解析に回るが、
//!   `--` より前に解釈できない引数が無ければ「引数なし」(設定の表示) のまま。
//! - `drain` と `-drain` は解釈できない引数でも「引数なし」の判定に数えない。

use std::ffi::OsString;

use fsh_common::osstr;

/// 1 回目の解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Run(Options),
}

/// オプションと、2 回目の解析に回す引数。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `-a` / `--all`。
    pub all: bool,
    /// `-g` / `--save`。
    pub save: bool,
    /// `-F` / `--file` の値。
    pub file: Option<OsString>,
    /// `---debug`。
    pub dev_debug: bool,
    /// 解釈できない引数が無かった (`drain` / `-drain` を除く)。
    pub noargs: bool,
    /// 引数 (プログラム名を除く)。getopt が解釈して消したものは `None`。
    pub settings: Vec<Option<Vec<u8>>>,
}

/// 1 回目の解析のエラー (`-F` が 2 回指定された)。GNU は `Try …` を付けずに終了する。
#[derive(Debug, PartialEq, Eq)]
pub struct OnlyOneDevice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Long {
    All,
    Save,
    File,
    Debug,
    Help,
    Version,
}

/// GNU と同じ並び。
const LONG_OPTS: [(&str, Long); 6] = [
    ("all", Long::All),
    ("save", Long::Save),
    ("file", Long::File),
    ("-debug", Long::Debug),
    ("help", Long::Help),
    ("version", Long::Version),
];

/// getopt_long と同じく、完全一致か一意な前置で長いオプションを探す。
fn lookup_long(name: &[u8]) -> Option<Long> {
    if let Some(&(_, id)) = LONG_OPTS.iter().find(|(n, _)| n.as_bytes() == name) {
        return Some(id);
    }
    let mut found = None;
    for &(n, id) in &LONG_OPTS {
        if n.as_bytes().starts_with(name) {
            if found.is_some() {
                // あいまい (空の名前 `--=x` のときだけ起きる)
                return None;
            }
            found = Some(id);
        }
    }
    found
}

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I) -> Result<Command, OnlyOneDevice>
where
    I: IntoIterator<Item = OsString>,
{
    let argv: Vec<Vec<u8>> = args
        .into_iter()
        .map(|a| osstr::to_bytes(&a).into_owned())
        .collect();
    let n = argv.len();
    let mut consumed = vec![false; n];
    let mut opts = Options {
        noargs: true,
        ..Options::default()
    };
    let set_file = |opts: &mut Options, value: &[u8]| {
        if opts.file.is_some() {
            return Err(OnlyOneDevice);
        }
        opts.file = Some(osstr::from_bytes(value));
        Ok(())
    };

    let mut pos = 0;
    'args: while pos < n {
        let arg = &argv[pos];
        if arg.as_slice() == b"--" {
            break;
        }
        // 解釈できない引数は残して、次の引数から getopt をやり直す
        let unrecognized = |opts: &mut Options| {
            if arg.as_slice() != b"-drain" && arg.as_slice() != b"drain" {
                opts.noargs = false;
            }
        };
        if arg.first() != Some(&b'-') || arg.len() == 1 {
            unrecognized(&mut opts);
            pos += 1;
            continue;
        }
        if let Some(body) = arg.strip_prefix(b"--") {
            let (name, value) = match body.iter().position(|&c| c == b'=') {
                Some(i) => (&body[..i], Some(&body[i + 1..])),
                None => (body, None),
            };
            let Some(id) = lookup_long(name) else {
                unrecognized(&mut opts);
                pos += 1;
                continue;
            };
            match (id, value) {
                (Long::File, Some(v)) => set_file(&mut opts, v)?,
                (Long::File, None) => {
                    if pos + 1 < n {
                        set_file(&mut opts, &argv[pos + 1])?;
                        consumed[pos] = true;
                        consumed[pos + 1] = true;
                        pos += 2;
                    } else {
                        unrecognized(&mut opts);
                        pos += 1;
                    }
                    continue;
                }
                // 引数を取らないオプションに `=` が付いている
                (_, Some(_)) => {
                    unrecognized(&mut opts);
                    pos += 1;
                    continue;
                }
                (Long::All, None) => opts.all = true,
                (Long::Save, None) => opts.save = true,
                (Long::Debug, None) => opts.dev_debug = true,
                (Long::Help, None) => return Ok(Command::Help),
                (Long::Version, None) => return Ok(Command::Version),
            }
            consumed[pos] = true;
            pos += 1;
            continue;
        }

        // 短いオプションのまとまり
        let mut i = 1;
        while i < arg.len() {
            let c = arg[i];
            i += 1;
            match c {
                b'a' => opts.all = true,
                b'g' => opts.save = true,
                b'F' => {
                    if i < arg.len() {
                        set_file(&mut opts, &arg[i..])?;
                    } else if pos + 1 < n {
                        set_file(&mut opts, &argv[pos + 1])?;
                        consumed[pos] = true;
                        consumed[pos + 1] = true;
                        pos += 2;
                        continue 'args;
                    } else {
                        unrecognized(&mut opts);
                        pos += 1;
                        continue 'args;
                    }
                    break;
                }
                _ => {
                    unrecognized(&mut opts);
                    pos += 1;
                    continue 'args;
                }
            }
        }
        consumed[pos] = true;
        pos += 1;
    }

    opts.settings = argv
        .into_iter()
        .zip(consumed)
        .map(|(a, c)| (!c).then_some(a))
        .collect();
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, OnlyOneDevice> {
        parse(args.iter().map(OsString::from))
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("{other:?}"),
        }
    }

    fn rest(o: &Options) -> Vec<Option<&str>> {
        o.settings
            .iter()
            .map(|s| s.as_deref().map(|b| std::str::from_utf8(b).unwrap()))
            .collect()
    }

    #[test]
    fn options() {
        let o = opts(&["-a"]);
        assert!(o.all && o.noargs && !o.save);
        assert_eq!(rest(&o), [None]);
        let o = opts(&["-g", "--all", "--sa"]);
        assert!(o.all && o.save && o.noargs);
        let o = opts(&["-F", "/dev/x", "-g"]);
        assert_eq!(o.file, Some("/dev/x".into()));
        assert_eq!(rest(&o), [None, None, None]);
        assert_eq!(opts(&["-gF/dev/y"]).file, Some("/dev/y".into()));
        assert_eq!(opts(&["--fi=a"]).file, Some("a".into()));
        assert_eq!(opts(&["--file", "b"]).file, Some("b".into()));
        assert!(opts(&["---d"]).dev_debug);
        assert_eq!(run(&["intr", "--he"]), Ok(Command::Help));
        assert_eq!(run(&["--v", "--help"]), Ok(Command::Version));
        assert_eq!(run(&["-F", "a", "--file=b"]), Err(OnlyOneDevice));
        assert_eq!(run(&["-Fa", "-Fb", "--help"]), Err(OnlyOneDevice));
    }

    #[test]
    fn settings_are_kept() {
        let o = opts(&["intr", "^C", "-icanon", "-F", "d", "--foo", "-ax"]);
        assert!(!o.noargs && o.all);
        assert_eq!(
            rest(&o),
            [
                Some("intr"),
                Some("^C"),
                Some("-icanon"),
                None,
                None,
                Some("--foo"),
                Some("-ax")
            ]
        );
        // 引数の無い -F / --file、引数を取らないオプションの `=`
        for a in ["-F", "--file", "--all=1", "--=x", "-", ""] {
            let o = opts(&[a]);
            assert!(!o.noargs, "{a}");
            assert_eq!(rest(&o), [Some(a)]);
        }
    }

    #[test]
    fn drain_and_double_dash() {
        let o = opts(&["-drain", "drain"]);
        assert!(o.noargs);
        let o = opts(&["--", "intr", "^C"]);
        assert!(o.noargs);
        assert_eq!(rest(&o), [Some("--"), Some("intr"), Some("^C")]);
        let o = opts(&["intr", "--", "-a"]);
        assert!(!o.noargs && !o.all);
    }
}
