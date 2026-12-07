# timeout

時間を制限してコマンドを実行する。GNU coreutils 9.4 の `timeout` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--preserve-status` | 時間切れでもコマンドの終了コードで終了する |
| `--foreground` | 自分のプロセスグループを作らず、時間切れのシグナルはコマンドだけに送る |
| `-k`, `--kill-after=DURATION` | 時間切れのシグナルを送ってから DURATION 後にまだ動いていれば SIGKILL を送る |
| `-s`, `--signal=SIGNAL` | 時間切れで送るシグナル (既定は TERM。名前か番号) |
| `-v`, `--verbose` | シグナルを送るたびに `sending signal TERM to command 'X'` を標準エラーに出す |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オプションは最初のオペランド (DURATION) までしか解釈しない (GNU の `getopt` の `+`。`POSIXLY_CORRECT` に
  関係なく同じ)。`timeout 1 ls -l` の `-l`、`timeout 1 -- x` の `--` はコマンドの引数。
- オプションのエラーは現れた順にその場で報告する (`-k x --help` は `invalid time interval 'x'`)。
  オペランドが 2 つ未満ならメッセージを出さず `Try 'timeout --help' ...` だけを出す (GNU と同じ)。
  エラーの終了コードは 125。
- DURATION は sleep と同じ形 (`fsh_common::xstrtod::strtod`。小数・指数・16 進・`inf`、あふれ・
  アンダーフローも受け付ける) に接尾辞 `s`・`m`・`h`・`d` を 1 文字付けられる。負の数・NaN は不正。
  0 は時間切れにしない (`-k 0` は SIGKILL を送らない)。
- SIGNAL は `fsh_common::signal::operand2sig` (大文字・小文字を区別しない名前、`SIG` 付き、番号は
  0x7F / 0xFF で切り詰め、`0`・`EXIT` も受け付ける)。不正なら `'X': invalid signal`。
- 終了コード: 時間切れなら 124 (`--preserve-status` ならコマンドの値)、コマンドが見つからなければ 127、
  実行できなければ 126 (`failed to run command 'X': 理由`)、それ以外はコマンドの終了コード。
  コマンドがシグナルで終わった場合は、時間切れでなければコアダンプを止めて (`prctl (PR_SET_DUMPABLE, 0)`、
  macOS では `RLIMIT_CORE` を 0) 同じシグナルで timeout 自身も終わる。時間切れなら 128 + シグナル番号
  (SIGKILL で終わったら `--preserve-status` が無くても 137)。

### Unix での動作

GNU 9.4 の timeout.c と同じ順序・同じシステムコールで動く。

1. `--foreground` でなければ `setpgid (0, 0)` で自分のプロセスグループを作る。
2. SIGALRM・SIGINT・SIGQUIT・SIGHUP・SIGTERM と `-s` のシグナルにハンドラーを設定し (無視されていても
   設定する。`SA_RESTART`)、SIGTTIN・SIGTTOU を無視、SIGCHLD に空のハンドラーを設定して止めを外す。
3. コマンドを起動する。GNU は `fork` して子で SIGTTIN・SIGTTOU を既定に戻して `execvp` する。
   fast-shell は Linux では速い `posix_spawnp` (glibc は `clone (CLONE_VM | CLONE_VFORK)` を使い、ページ
   テーブルを複製しない) で、SIGTTIN・SIGTTOU を既定に戻して (`POSIX_SPAWN_SETSIGDEF`) 起動する。
   起動に失敗したら (コマンドが無い・実行できない・`#!` の無いスクリプト (`ENOEXEC`) など)、GNU と同じ
   `fork`・`execvp` で起動し直し、エラーの表示・終了コード・`/bin/sh` での実行を GNU と同じにする。
   macOS では常に `fork`・`execvp`。
4. 親は SIGALRM の止めを外してタイマーを設定する。Linux は `timer_create (CLOCK_REALTIME)`・
   `timer_settime` (ナノ秒単位に切り上げ)、macOS は `setitimer` (マイクロ秒単位)、失敗したら `alarm`。
5. ハンドラーのシグナルと SIGCHLD を止め、`waitpid (WNOHANG)` と `sigsuspend` を繰り返して子を待つ。
6. ハンドラー (GNU の `cleanup`) は、時間切れ (SIGALRM) なら `-s` のシグナルに読み替え、`-k` があれば
   SIGKILL のタイマーを設定してから、子に直接、続いてプロセスグループ全体 (`kill (0, sig)`。自分では先に
   そのシグナルを無視する) に送り、SIGKILL・SIGCONT 以外なら SIGCONT も送る (`--foreground` では子だけ)。
   timeout が受けた SIGINT・SIGTERM 等も同じく子に転送する。`fork` から戻る前に受けたら `128 + sig` で終わる。

標準エラーへの書き込み (`-v` の表示やエラーメッセージ) に失敗したら、GNU の `close_stdout` と同じく
終了コード 125 で終わる (`timeout -v 0.1 sleep 1 2>&-` は 124 でなく 125。コマンドを起動できなかった
子でも同じ)。

GNU と同じ動作をそのまま再現しているため、次の指定では GNU と同じく終わらない・止まる:
`-s CHLD` (時間切れで SIGCHLD を無視にするので子の終了に気づかない)、`-s STOP`
(プロセスグループの timeout 自身も止まる)。

`prctl (PR_SET_PDEATHSIG)` は 9.4 では使っていないので使わない (timeout が SIGKILL 等で終わっても
コマンドは動き続ける。GNU と同じ)。

`-v` の表示はハンドラーの中でメモリを確保しないよう、シグナル番号ごとの文面を起動時に作っておき、
`write` 1 回で書く。

### Windows での動作

シグナルとプロセスグループが無いので次のように近似する。

- コマンドを子プロセスとして起動し、`--foreground` でなければ Job Object に入れる (コマンドが後で起動する
  プロセスも同じ Job に入る)。時間切れになったら `TerminateJobObject` (`--foreground` ならコマンドだけを
  `TerminateProcess`) で終了させる。終了コードは 128 + シグナル番号 (TERM なら 143)。
- `-s 0` では何もしない。`-k` は最初の終了で止まらなかった場合 (`-s 0` のとき) に、その秒数の後で
  終了コード 137 で終了させる。
- Ctrl+C はコマンドにも届くので、timeout 自身は無視してコマンドの終了を待つ。
- 指定できるシグナルは MSVC の表 (`INT`・`ILL`・`ABRT`・`FPE`・`SEGV`・`TERM`・`BREAK`) と番号だけ。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- Linux ではコマンドを `posix_spawnp` (vfork 相当) で起動し、`fork` のページテーブルの複製を省く
  (上の「Unix での動作」を参照)。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `timeout 10 true` (5000 回) | 2.5 ms ± 0.6 | 2.3 ms ± 0.5 |
| `timeout x true` (引数のエラー。起動だけ、5000 回) | 1.3 ms ± 0.4 | 1.4 ms ± 0.4 |

すぐ終わるコマンドを包んだときのオーバーヘッドは GNU と同等 (別の回の計測では 2.4 ms ± 0.5 と
2.4 ms ± 0.6 で差は無かった)。`fork` を `posix_spawnp` にした分で、起動の遅さ (`libgcc_s.so` の
読み込み。true の README を参照) を打ち消している。他の作業と CPU を共有する VM での計測なので、
ばらつきが大きい。

## GNU との差異

- **起動直後のシグナル**: GNU では `fork` から `exec` までの間に子がシグナル (SIGINT 等) を受けると、
  子に残った cleanup のハンドラーが `128 + シグナル番号` で子を終了させる。Linux の fast-shell は
  `posix_spawnp` の間シグナルを止めるので、そのシグナルは `exec` した後のコマンドに届く (コマンドが
  既定の動作で終われば timeout も同じシグナルで終わる)。起動のごく短い間だけの差。
- **小数点**: 常に `.` で解析する (GNU の `cl_strtod` はロケールの小数点 (`de_DE` なら `,`) も受け付ける)。
- **32 ビットの `time_t`**: i686 の Linux では libc クレートの `time_t` が 32 ビットなので、タイマーに
  設定できる最大の長さは 2^31 秒になる (それより長い DURATION はその長さに切り詰める)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示する (GNU は生のバイト)。
- **ヘルプ・バージョン**: 文面は独自 (`timeout (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
  `--help`・`--version` の出力先のパイプが閉じられた場合はシグナルで終了せず終了コード 0 で終了する。
- **Windows**: 上の「Windows での動作」の近似。Job Object に入れるのはコマンドの起動の直後なので、
  起動から Job に入るまでの間にコマンドが起動したプロセスは Job に入らない。
