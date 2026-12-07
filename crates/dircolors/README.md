# dircolors

`LS_COLORS` 環境変数を設定するシェルのコードを出力する。GNU coreutils 9.4 の `dircolors` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-b`, `--sh`, `--bourne-shell` | Bourne shell の形式 (`LS_COLORS='...';` と `export LS_COLORS`) で出力する |
| `-c`, `--csh`, `--c-shell` | C shell の形式 (`setenv LS_COLORS '...'`) で出力する |
| `-p`, `--print-database` | 組み込みの既定のデータベースを出力する |
| `--print-ls-colors` | 各設定をその色で表示した一覧を出力する (シェルの引用をしない) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- `FILE` を指定するとそのデータベースを読み (`-` は標準入力)、無ければ組み込みのデータベースを使う。
  `FILE` は 1 つまで。`-p` とは併用できない (`file operands cannot be combined with --print-database (-p)`)。
- `-b`・`-c` のどちらも無ければ環境変数 `SHELL` から推定する (最後の要素が `csh`・`tcsh` なら C shell、
  それ以外なら Bourne shell。末尾の `/` は取り除かないので `/bin/csh/` は Bourne shell)。
  `SHELL` が未設定か空なら `no SHELL environment variable, and no shell type option given` で終了コード 1。
- `-p`・`--print-ls-colors` と `-b`・`-c` の併用、`-p` と `--print-ls-colors` の併用は使い方のエラー (GNU と同じ文面)。
- 組み込みのデータベースは GNU 9.4 の `src/dircolors.hin` をそのまま [`src/dircolors.hin`](src/dircolors.hin) に置き、
  ビルド時に `build.rs` が GNU の `dcgen` と同じ規則 (空白とタブの並びを 1 つの空白にし、空の行を捨てる) で
  変換して埋め込む。`-p` の出力は GNU とバイト単位で一致する。
- データベースの解析は GNU の `dc_parse_stream` と同じ。
  - 行は C の文字列として扱う (NUL より後ろは無視)。空白は ASCII の `isspace` (CR も空白なので CRLF の行も読める)。
  - 空の行・`#` で始まる行は無視。キーワードの後ろの値は `#` の前までで、末尾の空白を除く。
    値が無ければ `FILE:LINE: invalid line;  missing second token` (空白 2 つ。GNU と同じ)。
  - キーワードは ASCII の大文字・小文字を区別しない。`.ext` は `*.ext=`、`*glob` はそのまま、
    `DIR`・`LINK` 等は `di`・`ln` 等の 2 文字の名前にする。`OPTIONS`・`COLOR`・`EIGHTBIT` は無視する。
  - `TERM`・`COLORTERM` の行は環境変数 `TERM` (空か未設定なら `none`)・`COLORTERM` (未設定なら空) を
    `fnmatch` (フラグ無し。glibc 2.39 の移植で、UTF-8 のロケールでは文字単位でも照合し、`POSIXLY_CORRECT` では
    `[^...]` を否定としない) で照合する。連続する `TERM`・`COLORTERM` の行のどれかが一致すれば、続く設定を使う。
  - 未知のキーワードは、一致した `TERM` の区間にあるときだけ `FILE:LINE: unrecognized keyword KEY` のエラーにする
    (最初の `TERM` の行より前や一致しない区間では黙って無視する。GNU と同じ)。
  - エラーがあれば何も出力せず終了コード 1 (エラーは見つけた順にすべて表示する)。
- シェルの形式の出力では、値の `'` を `'\''` に、`:`・`=` を (`\`・`^` のエスケープの直後でなければ) `\:`・`\=` にする。
- 読み込みエラーは `FILE: read error: ...` (ディレクトリなら `Is a directory`)、開けなければ `FILE: ...`。
  ファイル名は GNU の `quotef` と同じく必要なときだけシェルの形式でクォートする。
- 書き込みに失敗したら `dircolors: write error: ...` で終了コード 1。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
  シェルの起動時に `eval "$(dircolors)"` として毎回実行されるため、起動時間が実行時間のほとんどを占める。
- 組み込みのデータベースはビルド時に変換済みの形で埋め込む。
- ファイルは 256 KiB 単位で読み、`memchr` で行に分ける (行ごとの確保をしない)。値に特別な文字
  (`'`・`\`・`^`・`:`・`=`) が無ければ 1 回のコピーで出力に写す。出力はまとめて 1 回の `write` で書く。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。`LC_ALL=C`、`TERM=xterm-256color`)。
大きな入力は、既定のデータベース (`dircolors -p` の出力) を 35000 回繰り返した 183 MiB のファイル (`big_db`) と、
`.extN 01;M` の 800 万行 (136 MiB。`big_ext`)。

| コマンド | GNU | fast-shell | 比 |
|---|---|---|---|
| `dircolors -b` (組み込み、3000 回) | 1.4 ms ± 0.9 | 1.6 ms ± 0.9 | 0.86 倍 |
| `dircolors -p` (2000 回) | 1.1 ms ± 0.5 | 1.2 ms ± 0.2 | 0.97 倍 |
| `dircolors -b big_db` | 722 ms ± 24 | 288 ms ± 12 | 2.5 倍 |
| `dircolors -b big_ext` | 1178 ms ± 19 | 389 ms ± 6 | 3.0 倍 |
| `dircolors --print-ls-colors big_ext` | 1745 ms ± 61 | 419 ms ± 21 | 4.2 倍 |

起動時間の差はばらつきの範囲内 (`libgcc_s.so` の読み込みの分だけ平均ではやや遅い。システムコールは GNU の 37 回に対し 46 回)。

## GNU との差異

- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず静かに終了する。
- **閉じた標準入力** (`dircolors -b - <&-`): GNU と同じく `-: read error: Bad file descriptor` と
  `-: Bad file descriptor` (GNU の `fclose (stdin)` の失敗) を表示する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示する (GNU は生のバイト)。
- **ファイル名のクォート**: `'` と、`$'\n'` の形で表す表示できない文字の両方を含む名前 (`x'y⏎`) では、
  gnulib の quotearg がバッファを作り直すときに先頭に余分な `''` が付く (`'''x'\''y'$'\n'`) が、
  本実装 (`fsh_common::quote`) は付けない (`'x'\''y'$'\n'`)。他のコマンドと共通の差異。
- **ヘルプ・バージョン**: 文面は独自 (`dircolors (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
- **macOS**: 動作は Linux と同じ。`fnmatch` は glibc 2.39 の動作を再現するため、macOS の libc の `fnmatch`
  とは細部 (角括弧の式の扱い等) が異なりうるが、GNU coreutils を glibc で動かした場合と同じ結果になる。
- **Windows**: `SHELL` は通常設定されていないため、`-b`・`-c`・`--print-ls-colors` のどれかを指定する必要がある
  (GNU と同じ動作)。`SHELL` の最後の要素の区切りには `\` も使い、先頭のドライブ名 (`C:`) は飛ばす
  (gnulib の `last_component` の Windows での動作と同じ)。`csh.exe` のような拡張子付きの名前は C shell と
  みなさない。ファイル名は UTF-8 に変換して表示し、エラーメッセージは OS の文言になる。
  ディレクトリを指定した場合は Unix と同じく `read error: Is a directory` と表示する。

## 共通化の候補

- `src/dircolors.hin` (FSF の all-permissive の許諾。著作権表示と許諾文を残せば改変・配布してよい) と `build.rs` の変換は、`ls` の既定の色 (`LS_COLORS` が無い場合) でも使える。
- `src/fnmatch.rs` は du (`crates/du/src/exclude.rs`) の `fnmatch` の写し。
