# test / [

条件式を評価し、結果を終了コード (真は 0、偽は 1、構文エラーは 2) で返す。
GNU coreutils 9.4 の `test` と `[` と互換。1 つのクレート (`fsh-test`) から 2 つの実行ファイルを作る。

| 実行ファイル | ソース | 内容 |
|---|---|---|
| `test` | `src/main.rs` | `test EXPRESSION` |
| `[` | `src/bin/lbracket.rs` | `[ EXPRESSION ]`。Cargo の bin 名に `[` は使えない (クレート名と同じく識別子に限られる) ため `lbracket` としてビルドし、配布物 (`dist/package.sh`) で `[` に名前を付け替える |

式の解析と評価は `src/lib.rs` (GNU の `src/test.c` の移植)、ファイルの検査は `src/files.rs` にある。

## 対応する式

GNU と同じ (`[ --help` を参照)。

- 文字列: `STRING`、`-n STRING`、`-z STRING`、`S1 = S2`、`S1 == S2`、`S1 != S2`
- 整数: `-eq -ne -lt -le -gt -ge`。被演算子の前後の空白 (空白・タブ) と先頭の `+` を許す。
  GNU と同じく文字列のまま比べるため、桁数に上限が無い (`99999999999999999999 -gt 1` も比べられる)。
  `-l STRING` は STRING の長さ (バイト数) になる。
- ファイル: `-b -c -d -e -f -g -G -h -k -L -N -O -p -r -s -S -t -u -w -x`、`F1 -ef F2`、`F1 -nt F2`、`F1 -ot F2`
- 論理: `! EXPR`、`EXPR -a EXPR`、`EXPR -o EXPR`、`( EXPR )`

解析は GNU と同じ再帰下降で、次の点も GNU に合わせている。

- 引数の個数による POSIX の規則 (1〜4 個の特例。`test ! = x` や `test ( = )` の解釈など)。
- `-a`・`-o` は短絡評価しない (後ろの項のエラーも報告する)。
- エラーメッセージ (`missing argument after 'X'`、`'X': unary operator expected`、`'X': binary operator expected`、
  `invalid integer 'X'`、`extra argument 'X'`、`')' expected`、`')' expected, found 'X'`、`-nt does not accept -l`、
  `[` の `missing ']'`) と終了コード 2。引用符は GNU の `quote` と同じく、UTF-8 のロケールでは `‘…’` になる。
- `test` は `--help`・`--version` を受け付けない (空でない文字列として真になる)。`[` は引数が `--help` か
  `--version` の **1 つだけ**のときに限り受け付ける (`[ --help ]` は文字列、`[ --he` は `missing ']'`)。
- `--help`・`--version` の書き込みに失敗した場合は、GNU と同じく終了コード 2 (`TEST_FAILURE`) で終了する。

### ファイルの検査 (Unix)

GNU と同じシステムコールで判定する。

- `-h`・`-L` は `lstat`、それ以外と `-nt`・`-ot`・`-ef` は `stat` (シンボリックリンクをたどる)。
- `-r`・`-w`・`-x` は実効 ID で判定する。glibc の Linux では GNU と同じく `euidaccess` を呼ぶ (実 ID と実効 ID が
  等しければ `access` と同じ)。それ以外の Unix (macOS 等) では `faccessat (AT_FDCWD, FILE, MODE, AT_EACCESS)`。
- `-O`・`-G` は `geteuid`・`getegid` と比べる。`-N` は最終変更の時刻が最終アクセスの時刻より後か (ナノ秒まで比べる)。
- `-nt` は「左辺があり、右辺が無いか右辺より新しい」、`-ot` は「右辺があり、左辺が無いか左辺より古い」。
- `-t FD` は `isatty`。FD が負や `INT_MAX` を超える値なら偽。

## 高速化の方法

実行時間はほぼ起動時間だけなので、`true` と同じく `#![no_main]` で Rust の標準の起動処理を省いている
(理由は [true の README](../true/README.md) を参照)。`--help`・`--version` を書くときだけ SIGPIPE を無視する。

### 計測結果

hyperfine (`-N`、ウォームアップ 200 回、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。
他の作業と並行して計測したため、ばらつきが大きい)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `test` (引数なし) | 1.1 ms ± 0.2 | 1.4 ms ± 0.3 |
| `test 1 -lt 2` | 1.2 ms ± 0.3 | 1.3 ms ± 0.3 |
| `test -f file` | 1.2 ms ± 0.3 | 1.3 ms ± 0.4 |
| `[ -d dir -a -x exe ]` | 1.1 ms ± 0.3 | 1.2 ms ± 0.7 |
| `[ a = b ]` | 1.4 ms ± 0.8 | 1.4 ms ± 0.7 |

上の値は v0.1.0-alpha.2 での計測。差はばらつきの範囲内だが、平均では 0.1〜0.3 ms ほど遅かった。`true` と同じく、
差は Rust の実行ファイルが読み込んでいた `libgcc_s.so` のコンストラクタの `cpuid` によるもので、その後に取り除いた
([true の README](../true/README.md) を参照)。当時はシステムコールも `libgcc_s.so` の読み込みの分だけ多かった
(`test -f FILE` で GNU の 35 回に対して 43 回) が、今は 34 回で GNU と同程度 (fsh-common の起動前の初期化の
`poll` が 1 回多く、GNU が終了時に行う標準出力・標準エラーの `close` が無い)。式の評価そのものの時間は計測できないほど短い。

## GNU との差異

- **エラーメッセージのプログラム名**: GNU は起動された名前 (`argv[0]`。`/usr/bin/test` で起動すると
  `/usr/bin/test: ...`) を表示するが、他のコマンドと同じく常に `test:` / `[:` を表示する。
- **ヘルプ・バージョン**: 文面は独自 (`[ (fast-shell) <バージョン>`、ヘルプの末尾)。メッセージの翻訳には対応しない。
- **起動時に閉じていた標準入出力**: 閉じていた fd 0〜2 は fsh-common (`fsh_common::stdfds`) が起動前に
  `/dev/null` で埋めるため、その fd を指すファイルは存在する扱いになる。例えば `test -e /dev/fd/1 >&-`、
  `test -e /dev/fd/0 <&-`、`test -c /dev/stdout >&-`、`test -w /dev/stderr 2>&-`、`test /dev/fd/1 -ef /dev/null >&-` は
  GNU では偽 (1) だが、fast-shell では真 (0) になる。
- **SIGPIPE**: `[ --help` の出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **ロケール**: 引用符の種類 (`'…'` か `‘…’`) は fsh-common と同じく環境変数 (`LC_ALL`・`LC_CTYPE`・`LANG`) の
  名前で判定する (ロケールがインストールされていなくても UTF-8 として扱う)。
- **Windows**: Unix のファイルの属性が無いため、次のように近似する。
  - `-r` はファイルがあれば真。`-w` は読み取り専用の属性が無ければ真 (ディレクトリは常に真)。
    `-x` はディレクトリか、拡張子が `PATHEXT` (無ければ `.COM;.EXE;.BAT;.CMD;...`) にあれば真。
  - `-O`・`-G` はファイルがあれば真 (所有者は自分とみなす)。
  - `-S`・`-c`・`-b`・`-p`・`-u`・`-g`・`-k` は常に偽。
  - `-s` はディレクトリでは常に偽 (Windows ではディレクトリの大きさが 0 になるため)。
  - `-ef` はボリュームのシリアル番号とファイルのインデックス (`GetFileInformationByHandle`) を比べる。
  - `-t` は fd 0〜2 (標準入力・標準出力・標準エラー) だけを調べ、それ以外は偽。
  - `-l STRING` の長さは UTF-8 にしたときのバイト数。
- **Windows の `[`**: Windows の配布物には `[.exe` を収録しない。PowerShell では `[` が型の構文になり
  コマンドとして呼べず、名前がワイルドカードとして解釈されるため起動スクリプト (`fast-shell.ps1`) とも衝突する。
  cmd.exe でも使い道が無い (Git Bash の `[` はシェルの組み込みが使われる)。`cargo build` では `lbracket.exe` が作られる。
