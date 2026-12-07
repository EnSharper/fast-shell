//! 組み込みの既定のデータベース (`src/dircolors.hin`) を GNU coreutils 9.4 の `src/dcgen` と
//! 同じ規則で変換し、`$OUT_DIR/dircolors.db` に書き出す。
//!
//! `dcgen` (Perl) は各行の改行を取り除き (`chomp`)、空白とタブの並び (`[[:blank:]]+`) を
//! 1 つの空白に置き換え、偽になる行 (空の行と `0`) を捨てる。ここでは残った行をそれぞれ改行で
//! 終えて書き出す (`dircolors --print-database` の出力と同じ内容になる)。

use std::path::PathBuf;

fn main() {
    #[expect(
        clippy::disallowed_macros,
        reason = "ビルドスクリプトの cargo への指示は標準出力に書く"
    )]
    {
        println!("cargo:rerun-if-changed=src/dircolors.hin");
    }
    let dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR が無い"));
    let hin = std::fs::read(dir.join("src/dircolors.hin")).expect("src/dircolors.hin を読めない");
    let mut db = Vec::with_capacity(hin.len());
    let mut lines: Vec<&[u8]> = hin.split(|&c| c == b'\n').collect();
    // 改行で終わるファイルの最後の空の要素は行ではない
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    for line in lines {
        let start = db.len();
        let mut blank = false;
        for &c in line {
            if c == b' ' || c == b'\t' {
                blank = true;
                continue;
            }
            if blank {
                db.push(b' ');
                blank = false;
            }
            db.push(c);
        }
        if blank {
            db.push(b' ');
        }
        // Perl で偽になる行 (空の行と `0`) は捨てる
        if db[start..].is_empty() || &db[start..] == b"0" {
            db.truncate(start);
            continue;
        }
        db.push(b'\n');
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR が無い"));
    std::fs::write(out.join("dircolors.db"), db).expect("dircolors.db を書けない");
}
