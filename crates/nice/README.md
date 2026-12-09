# nice

優先度 (nice 値) を変えてコマンドを実行する。COMMAND が無ければ現在の nice 値を出力する。GNU coreutils 9.4 の `nice` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-n`, `--adjustment=N` | nice 値に整数 N を加える (既定は 10) |
| `-N`, `--N`, `-+N` (古い形式) | `-n N`・`-n -N`・`-n +N` と同じ |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- GNU と同じく引数を先頭から 1 つずつ解釈する。`-` (または `--`・`-+`) に数字が続く要素は古い形式の
  調整値で、それ以外は短いオプション `"+n:"` として読む。最初のオペランド以降はすべて COMMAND と ARG
  (`POSIXLY_CORRECT` に関わらない)。`--` の後ろもすべて COMMAND。調整値は最後の指定が使われる。
- 調整値は 10 進の整数 (前の空白・符号は可、後ろに文字があれば不可) で、`-39`〜`39` (`1 - 2 * NZERO`〜
  `2 * NZERO - 1`) に丸める。あふれる値 (`99999999999999999999`) も丸める。不正な値は
  `nice: invalid adjustment 'x'` で終了コード 125。値の検査は引数をすべて読んだ後に行う (`nice -n x --help` はヘルプ)。
- 調整値を指定して COMMAND が無ければ `a command must be given with an adjustment` と `Try ...` で終了コード 125。
- nice 値は GNU 9.4 と同じく `getpriority (PRIO_PROCESS, 0)` で現在の値を読み、`setpriority` で調整した値に変える
  (範囲外になる値はカーネルが丸める)。GNU は 3 引数の `setpriority` があれば `nice ()` を使わない (configure.ac の
  `HAVE_NICE`)。glibc・Apple の libc の `nice ()` は `EACCES` を `EPERM` に変えるため、使うと文面が変わる。
  現在の値を読めなければ `nice: cannot get niceness: ...` で終了コード 125。権限が無くて下げられない場合
  (`EPERM`・`EACCES`) は `nice: cannot set niceness: Permission denied` と警告して COMMAND を実行する。
  それ以外の `setpriority` の失敗は終了コード 125。警告を標準エラーに書けなかった場合も 125 で終了する (GNU の `ferror (stderr)`)。
- 終了コード: nice 自体のエラーは 125、COMMAND を実行できなければ 126 (`nice: '/etc': Permission denied`)、
  見つからなければ 127、それ以外は COMMAND の終了コード。
- エラーメッセージの引用符は、起動したときのロケールによる (UTF-8 なら ‘…’)。
- nice 値の出力の書き込みに失敗したら `nice: write error: ...` で終了コード 125 (`>/dev/full`、`>&-`)。
- 標準エラーへの書き込みに失敗していたら、終了コードを 125 にする (GNU の `close_stdout`。例: `nice nosuch 2>&-`)。
- Unix では、起動時に閉じていた標準入出力 (`>&-` 等) は GNU と同じく閉じたまま COMMAND に渡す。

## 高速化の方法

実行時間はほぼ起動時間なので、起動処理を減らしている。

- `#![no_main]` で Rust の標準の起動処理を省く (詳細は [true の README](../true/README.md) を参照)。
  標準の起動処理は SIGPIPE を無視に変え、それが `exec` したコマンドに引き継がれてしまう点でも、
  省く必要がある (nice 値を出力するときだけ SIGPIPE を無視する)。
- nice 値を変えた後は、子プロセスを作らずに `execvp` で COMMAND に置き換わる。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `nice` | 1.0 ms ± 0.2 | 1.3 ms ± 0.5 |
| `nice true` | 1.9 ms ± 0.4 | 2.1 ms ± 0.5 |
| `nice -n 5 true` | 1.9 ms ± 0.5 | 2.1 ms ± 0.4 |

差はばらつきの範囲内 (`true`・`env` と同じく、`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均では 0.2 ms ほど遅い)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows**: nice 値を優先度クラスに対応させる。現在のクラスから nice 値を読み (IDLE は 19、BELOW_NORMAL は 10、
  NORMAL は 0、ABOVE_NORMAL は -5、HIGH は -10、REALTIME は -20)、調整値を加えて -20〜19 に丸めた値のクラスで
  COMMAND を子プロセスとして起動する (15〜19 は IDLE、5〜14 は BELOW_NORMAL、-4〜4 は NORMAL、-9〜-5 は
  ABOVE_NORMAL、-19〜-10 は HIGH、-20 は REALTIME。REALTIME の権限が無ければ Windows が HIGH にする)。
  nice 自身は終了を待ってその終了コードを返す (`exec` は無い)。待つ間は Ctrl+C を無視する。
  コマンドの起動に失敗したときのメッセージは Windows の文面 (見つからなければ終了コード 127、それ以外は 126)。
  `cannot set niceness` の警告は出ない。
- **macOS**: nice 値の上限は 20 (カーネルの `PRIO_MAX`。`setpriority` がこの値に丸める)。GNU も同じ
  `setpriority` の経路なので結果は同じだが、`--help` の範囲の表示 (-20〜19) とは食い違う。
- **SIGPIPE**: nice 値の出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **プログラム名**: GNU の `getopt` のエラーは `argv[0]` をそのまま表示する (`/usr/bin/nice: invalid option -- 'x'`)。
  本実装は常に `nice` と表示する (他のコマンドと同じ)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
