# env

環境を変更してコマンドを実行する。COMMAND が無ければ変更後の環境を出力する。GNU coreutils 9.4 の `env` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-i`, `--ignore-environment`, `-` | 空の環境から始める (`-` は最初のオペランドのときだけ) |
| `-u`, `--unset=NAME` | 変数を削除する (`-i` があれば無視する) |
| `-0`, `--null` | 環境を出力するとき、各行を改行ではなく NUL で終える (COMMAND とは併用できない) |
| `-C`, `--chdir=DIR` | COMMAND を実行する前に作業ディレクトリを移る (COMMAND が必要) |
| `-S`, `--split-string=S` | S を引数に分割して残りの引数の前に置く (シバン行で複数の引数を渡す用途) |
| `--default-signal[=SIG]` | SIG の処理を既定に戻し、ブロックを解除する (SIG を省略したらすべてのシグナル) |
| `--ignore-signal[=SIG]` | SIG を無視する |
| `--block-signal[=SIG]` | SIG をブロックする |
| `--list-signal-handling` | 無視・ブロックされているシグナルを標準エラーに表示する |
| `-v`, `--debug` | 各段階の処理を標準エラーに表示する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- GNU の短いオプションは `"+C:iS:u:v0"` (に空白類の文字を加えたもの) なので、`POSIXLY_CORRECT` に関わらず
  最初のオペランド以降はすべてオペランド。オペランドは `NAME=VALUE` (`=` を含む間) に続けて COMMAND と ARG。
- `NAME=VALUE` は glibc の `putenv` と同じく、同じ名前の要素があればその位置で置き換え、無ければ末尾に加える
  (`=VALUE` のように名前が空でもよい)。`-u` の名前が空か `=` を含めば `cannot unset 'a=b': Invalid argument`。
- `-S` の文字列: 空白類で区切る。`'…'`・`"…"` の中は区切らない。引数の先頭の `#` 以降はコメント。
  `\"`・`\#`・`\$`・`\'`・`\\`・`\f`・`\n`・`\r`・`\t`・`\v`・`\_` (引用符の外では区切り、`"…"` の中では空白)・
  `\c` (以降を無視) のエスケープと、`${VARNAME}` の展開 (env を起動したときの環境の値。`'…'` の中を除く) を行う。
  分割した引数から (それまでのオプションの指定を保ったまま) オプションの解析をやり直す。誤りは
  `no terminating quote in -S string` などのメッセージで終了コード 125。
- SIG はシグナル名 (大文字・小文字を区別せず、`SIG` を付けてもよい。`RTMIN+n`・`RTMAX-n` も可) か番号。
  `,` で区切って複数指定でき、空の SIG は何もしない。番号はシェルの `$?` を想定して 0x7F (255 以上なら 0xFF) で
  切り詰める (`130` は INT)。不正な SIG は `'X': invalid signal` と `Try ...` で終了コード 125。
- 引数を省略した `--default-signal`・`--ignore-signal` は、変更できないシグナル (KILL・STOP) の失敗を無視する。
  明示した場合は `failed to set signal action for signal 9: Invalid argument` で終了コード 125。
- コマンドは `execvp` で実行する (変更後の `PATH` で探す)。終了コード: env 自体のエラーは 125、
  実行できなければ 126 (`env: '/etc': Permission denied`)、見つからなければ 127
  (名前に空白類を含めば `use -[v]S to pass options in shebang lines` も表示する)、それ以外は COMMAND の終了コード。
- `-v` の出力・エラーメッセージの引用符は、起動したときのロケールによる (UTF-8 なら ‘…’)。
- 環境の出力の書き込みに失敗したら `env: write error: ...` で終了コード 125 (`>/dev/full`、`>&-`)。
- 標準エラーへの書き込み (エラーメッセージ・`-v` の出力) に失敗していたら、GNU の `close_stdout` と
  同じく、終了するときの終了コードを 125 にする (`env /nonexistent 2>&-`・`env -i -v 2>/dev/full`。
  コマンドを実行できた場合はその終了コード)。
- Unix では、起動時に閉じていた標準入出力 (`>&-` 等) は GNU と同じく閉じたまま COMMAND に渡す
  (`fsh_common::stdfds` が起動時に埋めた `/dev/null` を `exec` の直前に閉じる)。

## 高速化の方法

実行時間はほぼ起動時間なので、起動処理を減らしている。

- `#![no_main]` で Rust の標準の起動処理を省く (詳細は [true の README](../true/README.md) を参照)。
  標準の起動処理は SIGPIPE を無視に変え、それが `exec` したコマンドに引き継がれてしまう点でも、
  省く必要がある (環境を出力するときだけ SIGPIPE を無視する)。
- 環境は libc の `environ` を直接変更し (`putenv`・`unsetenv`)、そのまま `execvp` する。
  環境を出力するときは `environ` を複製せずに読み (`fsh_common::environ`)、まとめて 1 回の `write` で書く。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。環境変数は約 190 個)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `env` | 1.3 ms ± 0.7 | 1.4 ms ± 0.3 |
| `env -i A=1 /bin/true` | 2.1 ms ± 0.7 | 2.3 ms ± 0.6 |
| `env -S 'A=1 /bin/true'` | 2.3 ms ± 0.8 | 2.4 ms ± 0.5 |

差はばらつきの範囲内 (`true`・`printenv` と同じく、`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均では 0.1 ms ほど遅い)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows**: COMMAND は子プロセスとして起動し、終了を待ってその終了コードを返す (`exec` は無い)。
  環境は `std::env::vars_os` の順に持ち、名前の大文字・小文字を区別しない (`-u path` で `Path` を削除する)。
  空の名前 (`=VALUE`) は `cannot set '': Invalid argument` (終了コード 125)。
  シグナルのオプションは SIG の確認だけ行い (名前は MSVC の `INT`・`ILL`・`ABRT`・`FPE`・`SEGV`・`TERM`・`BREAK`)、
  処理やマスクは変更しない。`--list-signal-handling` は何も表示しない。
  コマンドの起動に失敗したときのメッセージは Windows の文面 (見つからなければ終了コード 127、それ以外は 126)。
  コマンドは `std::process::Command` の規則で探す (変更後の `PATH` に加えて、env 自身のディレクトリ・
  作業ディレクトリ・システムのディレクトリ・親の `PATH` も探すため、`-i` の後でも見つかることがある)。
  コマンドの実行中は env 自身は Ctrl+C を無視し、コマンドの終了を待ってその終了コードを返す。
- **macOS**: シグナル名の表は BSD の番号で持つ (リアルタイムシグナルは無い)。
- **SIGPIPE**: 環境の出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
  親が SIGPIPE を無視している場合も同じ (GNU は `env: write error: Broken pipe` で終了コード 125)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ロケール**: 引用符の種類は環境変数 (`LC_ALL`・`LC_CTYPE`・`LANG`) の名前で決める
  (ロケールがインストールされているかは確認しない)。
- **ヘルプ・バージョン**: 文面は独自 (`env (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
