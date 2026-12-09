# nohup

ハングアップ (SIGHUP) を無視してコマンドを実行する。標準入出力が端末なら付け替える。GNU coreutils 9.4 の `nohup` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- GNU と同じく `getopt_long` を (`"+"` で) 1 回だけ呼ぶので、最初の要素で結果が決まる。最初の要素が
  オペランドならそこから後ろはすべて COMMAND と ARG (`nohup ls --help` は ls のヘルプ)、オプションなら
  その結果になる (`nohup --help --foo` はヘルプ)。短いオプションは無い (`invalid option -- 'n'`)。
- COMMAND が無ければ `missing operand` と `Try ...`。

## 動作

GNU の `nohup.c` と同じ順に、標準入出力のそれぞれが端末かどうかで次のように処理する。

1. 標準入力が端末なら `/dev/null` を**書き込み専用**で開いて付け替える (COMMAND が読むとエラーになる)。
   標準出力・標準エラーがどちらも端末でなければ `nohup: ignoring input` と表示する。
2. 標準出力が端末なら `nohup.out` (カレントディレクトリ) に追記するよう付け替える。開けなければ
   `$HOME/nohup.out` を試す (`HOME` の末尾の `/` は gnulib の `file_name_concat` と同じくまとめる)。
   新しく作るファイルのモードは umask に関わらず 0600 (既存のファイルのモードは変えない)。
   `nohup: ignoring input and appending output to 'nohup.out'` (標準入力が端末でなければ
   `appending output to ...`) と表示する。どちらも開けなければ、それぞれの `failed to open ...: <理由>` を
   表示して nohup 自体のエラーで終了する。標準出力が閉じていて (`>&-`) 標準エラーが端末の場合は、
   標準出力は閉じたまま `nohup.out` を開き、標準エラーだけをそこに向ける。
3. 標準エラーが端末なら標準出力 (2 で付け替えた先) に向ける。標準出力が端末でなければ
   `nohup: redirecting stderr to stdout` (標準入力も端末なら `ignoring input and redirecting stderr to stdout`) と表示する。
4. SIGHUP を無視に設定して COMMAND を `execvp` で実行する。

- メッセージは付け替える前の標準エラーに書く。ファイル名は常に引用符で囲む (`quoteaf`。UTF-8 のロケールでも '…')。
- メッセージを標準エラーに書けなかったら、COMMAND を実行せずに nohup 自体のエラーで終了する (GNU の `ferror (stderr)`)。
- 終了コード: nohup 自体のエラーは 125 (`POSIXLY_CORRECT` があれば POSIX の定めどおり 127)、COMMAND を実行
  できなければ 126、見つからなければ 127、それ以外は COMMAND の終了コード。実行できなかったときの
  `failed to run command 'CMD': <理由>` は、元の標準エラーに戻せた場合だけ表示する (元の標準エラーが端末なら端末に出る)。
- `--help`・`--version` の書き込みに失敗したら `nohup: write error: ...` で nohup 自体のエラー。
- 標準エラーへの書き込みに失敗していたら、終了コードを nohup 自体のエラーにする (GNU の `close_stdout`)。
- Unix では、起動時に閉じていた標準入出力 (`<&-` 等) は GNU と同じく閉じたまま COMMAND に渡す。

## 高速化の方法

実行時間はほぼ起動時間なので、起動処理を減らしている。

- `#![no_main]` で Rust の標準の起動処理を省く (詳細は [true の README](../true/README.md) を参照)。
  標準の起動処理は SIGPIPE を無視に変え、それが `exec` したコマンドに引き継がれてしまう点でも、
  省く必要がある (`--help` 等を出力するときだけ SIGPIPE を無視する)。
- 付け替えは libc の `open`・`dup2` で直接行い、子プロセスを作らずに `execvp` で COMMAND に置き換わる。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。標準入出力は端末ではない)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `nohup true` | 1.9 ms ± 0.3 | 2.1 ms ± 0.3 |

差はばらつきの範囲内 (`true`・`env` と同じく、`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均では 0.2 ms ほど遅い)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows**: 端末はコンソールで判断し、標準入出力の付け替えは同じ規則で子プロセスの標準入出力に対して行う
  (標準入力は GNU と同じく `NUL` を書き込み専用で開き、読むとエラーになるようにする)。`$HOME/nohup.out` は
  GNU と同じく `HOME` だけを見る (無ければ `USERPROFILE` は見ずに失敗する)。新しく作る `nohup.out` のモードは指定しない。
  COMMAND は自分のコンソールウィンドウを持たない子プロセス (`CREATE_NO_WINDOW`。見えないコンソールを新しく持つ) として
  起動し、nohup はその終了を待って終了コードを返す (`exec` は無い)。
  - コンソールを閉じたとき・ログオフ・シャットダウン (SIGHUP に当たる) は nohup だけが終了し、COMMAND は
    別のコンソールにいるので終了しない。
  - Ctrl+C・Ctrl+Break は COMMAND には直接届かないため、nohup が受けたら COMMAND を `TerminateProcess` で
    止めてから終了する (Unix で SIGINT がフォアグラウンドのコマンドに届くのに合わせる)。COMMAND が起動した
    孫のプロセスは止めない。
  - COMMAND が起動するコンソールプログラムは見えないコンソールを受け継ぐので、新しいウィンドウは出ない。
  - コマンドの起動に失敗したときのメッセージは Windows の文面 (見つからなければ終了コード 127、それ以外は 126)。
- **SIGPIPE**: `--help` 等の出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **プログラム名**: GNU の `getopt` のエラーは `argv[0]` をそのまま表示する。本実装は常に `nohup` と表示する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
