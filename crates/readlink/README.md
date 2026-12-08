# readlink

シンボリックリンクの値、または正規化したファイル名を出力する。GNU coreutils 9.4 の `readlink` と互換。

正規化 (`-f`・`-e`・`-m`) は [realpath](../realpath/README.md) のライブラリ (`realpath::canon`。gnulib の
`canonicalize_filename_mode` の移植) を使う。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-f`, `--canonicalize` | すべての要素のシンボリックリンクをたどって正規化する。最後の要素以外が存在しなければならない |
| `-e`, `--canonicalize-existing` | 同上。すべての要素が存在しなければならない |
| `-m`, `--canonicalize-missing` | 同上。要素が存在しなくてもよい |
| `-n`, `--no-newline` | 最後の区切り (改行) を出力しない |
| `-q`, `--quiet`, `-s`, `--silent` | ほとんどのエラーメッセージを表示しない (既定) |
| `-v`, `--verbose` | エラーメッセージを表示する |
| `-z`, `--zero` | 各行を改行ではなく NUL で終える |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オプションが無ければ `readlink(2)` の値をそのまま出力する。シンボリックリンクでなければ失敗する
  (`-v` なら `readlink: FILE: Invalid argument`)。
- `-f`・`-e`・`-m` は最後に指定したものが有効。`-q`・`-s`・`-v` も最後に指定したものが有効で、既定では
  エラーメッセージを表示しない (終了コードは 1 つでも失敗すれば 1)。
- 引数が複数なら `-n` を無視し、`readlink: ignoring --no-newline with multiple arguments` を表示する
  (`-q` でも表示する)。
- エラーメッセージのファイル名の引用 (`fsh_common::quote`)、空の引数 (ENOENT)、`POSIXLY_CORRECT`
  (オペランドの後ろのオプションもオペランドにする) も GNU と同じ。
- 書き込みに失敗したら `readlink: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。

## 高速化の方法

- `-f`・`-e`・`-m` は realpath と同じ正規化を使う (現在のディレクトリを 1 回だけ求め、ディレクトリとして
  使われる位置の `readlink`・`faccessat` の結果を覚えておく。詳細は [realpath の README](../realpath/README.md))。
  `find /usr` の先頭 1500 件で `readlink` は GNU 8856 回、本実装 1601 回。
- 出力は 64 KiB のバッファにまとめて書く。起動処理を減らしている (`#![no_main]`。詳細は
  [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の処理と同時に動いているため
ばらつきが大きい)。`list0` は `find /usr -print0` の出力 (107,475 件。xargs は 47 回に分けて起動する)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `xargs -0 -a list0 readlink -f` | 392.7 ms ± 71.1 | 251.1 ms ± 21.6 |
| `xargs -0 -a list0 readlink` | 160.3 ms ± 15.1 | 197.9 ms ± 20.2 |
| `readlink -f /usr/bin/ls` (`-N`、1000 回) | 1.0 ms ± 0.3 | 1.2 ms ± 0.2 |
| `readlink LINK` (`-N`、1000 回) | 0.9 ms ± 0.1 | 1.3 ms ± 0.3 |

- `-f` は約 1.6 倍速い。
- オプションなしは引数ごとに `readlink` を 1 回呼ぶだけなので減らせるシステムコールが無く、起動
  (`libgcc_s.so` の読み込みとバイナリの大きさ) と、引数を `OsString` に複製する分だけ GNU より遅い。

## GNU との差異

- **Windows**: オプションなしは `std::fs::read_link` の値をそのまま出力する (シンボリックリンク・ジャンクション
  以外は失敗する)。`-f`・`-e`・`-m` の扱いは [realpath の README](../realpath/README.md) の「GNU との差異」を参照。
- **閉じられた標準エラー出力**: `2>&-` で起動して警告 (`ignoring --no-newline ...`) を表示しようとした場合、
  GNU は終了時の `close_stdout` で終了コードを 1 にする。本実装は終了コードを変えない
  (例: `readlink -n a b 2>&-` は GNU が 1、本実装は 0)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`readlink (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
