# who

ログインしているユーザーなど、utmp の記録を表示する。GNU coreutils 9.4 の `who` と互換。

GNU と同じく、utmp の読み込み (gnulib の `readutmp.c`) を [users](../users/README.md)・
[pinky](../pinky/README.md)・[uptime](../uptime/README.md) と共有する (このクレートのライブラリの
`who::run_users`・`who::run_pinky`・`who::run_uptime` をそれぞれのクレートが呼ぶ)。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-a`, `--all` | `-b -d --login -p -r -t -T -u` と同じ |
| `-b`, `--boot` | 最後に起動した時刻 |
| `-d`, `--dead` | 終了したプロセス (`DEAD_PROCESS`) |
| `-H`, `--heading` | 見出しの行を表示する |
| `-l`, `--login` | ログインを待つプロセス (`LOGIN_PROCESS`) |
| `--lookup` | ホスト名を DNS (`getaddrinfo` の `AI_CANONNAME`) で正式な名前にする |
| `-m` | 標準入力の端末の記録だけ |
| `-p`, `--process` | init が起動したプロセス (`INIT_PROCESS`) |
| `-q`, `--count` | ログイン名と人数だけ |
| `-r`, `--runlevel` | 現在のランレベル |
| `-s`, `--short` | 名前・端末・時刻だけ (既定) |
| `-t`, `--time` | 最後に時計を変更した時刻 (`NEW_TIME`) |
| `-T`, `-w`, `--mesg`, `--message`, `--writable` | メッセージを受け付けるか (`+`・`-`・`?`) を付ける |
| `-u`, `--users` | ログインしているユーザー (アイドル時間と PID を付ける) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オペランドが無ければ既定の utmp (`/var/run/utmp`。macOS は `/var/run/utmpx`) を読み、プロセスが
  無くなった利用者の記録 (`kill (pid, 0)` が `ESRCH`) を除く。1 つならそのファイル (`/var/log/wtmp`
  など) を読み、除かない。2 つ (`who am i`・`who mom likes`) なら `-m` と同じ。3 つ以上は
  `extra operand` (3 つ目を表示) で終了コード 1。
- Linux では、開けない・読めないファイル (存在しない・ディレクトリ・パイプ等) は、glibc の `getutxent` と同じく
  記録が 0 件として扱う (エラーにしない)。末尾の大きさの足りない記録は無視する。glibc と同じく
  `/var/run/utmpx`・`/var/log/wtmpx` が無ければ `x` の無い方を、`/var/run/utmp`・`/var/log/wtmp` は
  `x` の付いた方があればそちらを読む。
- 既定の utmp を読んだとき (`-q` を除く)、gnulib と同じく起動時刻の記録が無ければ推定した記録を足す
  (Linux は `/var/lib/systemd/random-seed` 等・`/var/run/utmp` の更新時刻、それも無ければ現在時刻から
  起動してからの時間 (`CLOCK_BOOTTIME`) を引いた時刻。macOS は `kern.boottime`)。起動時刻の記録が
  1970 年の直後なら runlevel の記録の時刻にする (Raspbian の補正)。
- 時刻の書式は `LC_TIME` が C・POSIX なら `%b %e %H:%M`、それ以外なら `%Y-%m-%d %H:%M` (gnulib の
  `hard_locale`。`setlocale (LC_ALL, "")` の結果で判断するので、存在しないロケールは C 扱い)。
  地方時は `TZ` に従う (libc の `localtime_r`)。
- アイドル時間は端末 (`ut_line` が相対名なら `/dev/` の下。空白を含めばその後ろ) の最終アクセス時刻から
  求め、1 分未満は `.`、1 日以上・未来・起動より前は `old`、調べられなければ `?`。mesg の状態はグループの
  書き込み権限 (`S_IWGRP`) で決める (Ubuntu の GNU と同じく、端末のグループが `tty` かは確かめない)。
- ホストに `:` があれば X のディスプレイとして扱い、`--lookup` では `:` より前だけを解決する。
- 書き込みに失敗したら `who: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。
- エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。`POSIXLY_CORRECT` なら最初のオペランド以降は
  すべてオペランドとして扱う。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- utmp を 1 回の読み込みで読む。glibc の `getutxent` は 1 件ごとに `alarm`・`sigaction`・`fcntl` の
  ロックと解除・`pread` (約 9 回のシステムコール) を行うため、大きな wtmp で差が出る。記録の文字列は
  読み込んだバッファを指したまま扱い、複製しない。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の作業と並行して
計測したため、ばらつきが大きい)。起動時間は 3000 回の中央値 (括弧内は最小)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `who` (utmp なし) | 1.11 ms (0.84) | 1.54 ms (0.96) |
| `who -a` (utmp なし) | 1.34 ms (0.87) | 1.39 ms (0.99) |
| `who -a FILE` (30 件) | 1.24 ms (0.99) | 1.32 ms (1.08) |

起動時間の差はばらつきの範囲内 (最小値では `libgcc_s.so` のコンストラクタの `cpuid` の分 0.1 ms ほど遅い)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

大きな wtmp (100,000 件、38 MB。うち利用者の記録 66,667 件) を読む場合 (20 回の平均):

| コマンド | GNU | fast-shell |
|---|---|---|
| `who FILE` | 333.2 ms ± 40.0 | 116.6 ms ± 8.9 |
| `who -a FILE` | 389.5 ms ± 44.5 | 136.2 ms ± 12.3 |
| `who -q FILE` | 152.1 ms ± 14.4 | 39.1 ms ± 3.3 |

## GNU との差異

- **utmp のロック**: glibc の `getutxent` は記録を読むたびに読み込みのロック (`fcntl` の `F_SETLKW`。
  10 秒で諦める) を取る。fast-shell はロックを取らずにファイルを読む (書き込み中の記録を読む可能性がある)。
- **systemd-logind**: GNU 9.4 は gnulib の設定次第で systemd-logind からログインの情報を得るが、比較した
  Ubuntu の GNU は libsystemd を使わずに utmp のファイルを読む。fast-shell もファイルだけを読む。
- **macOS**: libc の `utmpxname`・`getutxent` で読む (gnulib と同じ)。`x` で終わらないファイル名は
  `utmpxname` が受け付けず、既定の `/var/run/utmpx` を読む (gnulib と同じ)。`ut_exit` (`-d` の `term=`・`exit=`)
  は常に 0。確かめたのはビルドだけ。
- **Windows**: utmp が無いため、記録は常に 0 件 (`who` は何も表示せず、`who -q` は `# users=0`)。GNU の
  native Windows 版と違い、起動時刻の記録も足さない。ファイルを指定しても読まない。
- **存在しないロケール**: 時刻の書式は `setlocale` の結果で判断する (存在しなければ C 扱い) が、
  エラーメッセージの引用符 ('…' / ‘…’) は既存のコマンドと同じく環境変数の名前で判断するため、
  `LC_ALL=xx_YY.UTF-8` のような存在しない UTF-8 のロケールでは GNU ('…') と違い ‘…’ になる。
- **翻訳**: `system boot`・`LOGIN`・見出しなどの翻訳には対応しない。月の名前は C ロケールのものだけ
  (C・POSIX 以外のロケールでは数字の書式になるので影響しない)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `who:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`who (fast-shell) <バージョン>`)。
