# dirname

ファイル名から最後の要素を取り除いたディレクトリ部分を出力する。GNU coreutils 9.4 の `dirname` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-z`, `--zero` | 各行を改行ではなく NUL で終える |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- 複数の NAME をそれぞれ処理する。`POSIXLY_CORRECT` のときは最初の NAME 以降をすべて NAME とする。
- gnulib の `dir_len` と同じく、最後の要素とその前の余分な `/` を取り除く (`a//b//c//` → `a//b`)。
  先頭の `/` (根) は残す (`/`、`//`、`//a` → `/`)。`/` を含まない名前と空文字列は `.`。
- ファイル名は (UTF-8 ロケールでも) バイト列として扱う。非 UTF-8 のバイトもそのまま出力する。
- エラーメッセージ、終了コードも GNU と同じ。書き込みに失敗したら `dirname: write error: ...` で終了コード 1。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- 出力はまとめて 1 回の `write` で書く。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `dirname /usr/bin/sort` | 1.0 ms ± 0.2 | 1.1 ms ± 0.3 |
| `dirname` (3000 個の NAME) | 1.9 ms ± 0.4 | 2.1 ms ± 0.4 |

差はばらつきの範囲内 (`libgcc_s.so` のコンストラクタの `cpuid` と、引数の `OsString` への複製の分だけ平均ではやや遅い)。
上の値は v0.1.0-alpha.2 での計測。`libgcc_s.so` の分と引数の複製は、その後に取り除いた ([true の README](../true/README.md)・
`fsh_common::argv` を参照)。

## GNU との差異

- **Windows のパス**: GNU を Windows 向けにビルドした場合と同じく、Windows では `/` に加えて `\` も区切りとし、
  ドライブ名 (`C:`) を残す (`dirname 'C:\a\b'` は `C:\a`、`dirname 'C:\a'` は `C:\`、`dirname 'C:a'` は `C:`)。
  詳細は [basename の README](../basename/README.md) を参照。Unix では Linux の GNU と同じく `/` だけを区切りとする。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`dirname (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
