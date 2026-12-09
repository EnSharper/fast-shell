# uptime

現在時刻・起動してからの時間・ログインしているユーザーの数・ロードアベレージを 1 行で表示する。
GNU coreutils 9.4 の `uptime` と互換 (procps の `uptime` とは別物で、オプションも書式も異なる)。

utmp の読み込みは [who](../who/README.md) のライブラリ (`who::run_uptime`。gnulib の `readutmp.c` に
当たる部分) と共有し、このクレートはそれを呼ぶだけになっている。utmp の読み方・macOS の扱いは
who の README を参照。

```console
$ uptime
 16:19:25  up   8:29,  0 users,  load average: 3.78, 4.16, 2.78
```

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オペランドが無ければ既定の utmp (`/var/run/utmp`。macOS は `/var/run/utmpx`) を読み、プロセスが
  無くなった記録を除く。1 つならそのファイル (`/var/log/wtmp` など) を読む。2 つ以上は
  `extra operand` (2 つ目を表示) で終了コード 1。
- GNU の `parse_gnu_standard_options_only` と同じく、最初に現れたオプションだけを解釈する
  (`uptime a --help` はヘルプ)。`POSIXLY_CORRECT` なら最初のオペランドで解析を止める。

## 出力の書式

` HH:MM:SS  up <起動してからの時間>,  <N> users,  load average: <1 分>, <5 分>, <15 分>` (GNU と同じ)。

- 現在時刻は地方時 (`TZ` に従う)。
- 起動してからの時間は、1 日未満なら `up  %2d:%02d` (`up   8:29`)、1 日なら `up 1 day %2d:%02d`、
  2 日以上なら `up N days %2d:%02d`。
- ユーザー数は利用者の記録 (`USER_PROCESS` で名前が空でないもの) の数。1 なら `1 user`。
- ロードアベレージは `getloadavg` (glibc では `sysinfo`) の値を `%.2f` で書く (偶数への丸め。
  小数点は `LC_NUMERIC` に従う)。得られなければその部分を出さない。
- 起動時刻は utmp の起動時刻の記録 (`BOOT_TIME`。複数あれば最後のもの) から得る。既定の utmp を読んだ
  ときに記録が無ければ、who と同じく推定した起動時刻を使う (Linux は `/var/lib/systemd/random-seed`
  等の更新時刻か `CLOCK_BOOTTIME`、macOS は `kern.boottime`)。
- 起動時刻が分からなければ (記録が無い・時刻が 0)、`uptime: couldn't get boot time` を表示し、
  `up ???? days ??:??` にして終了コード 1。起動時刻が未来なら、メッセージは出さずに
  `up ???? days ??:??` にして終了コード 1。
  - GNU と同じく、メッセージにはその時点の `errno` を添える。ファイルを開けなければ
    `: No such file or directory` など、読めなければ (ディレクトリ) `: Is a directory`。読み込みで
    エラーが無ければ、`setlocale (LC_ALL, "")` が残した `errno` (ロケールのファイルが無い環境で
    `LANG=C.UTF-8` などなら `: No such file or directory`、C ロケールなら何も付かない) や、glibc が
    `/var/log/wtmpx` などの有無を確かめた `access` の `errno` が付く。これも GNU と同じになるように
    再現している。この再現は glibc 2.39 で確かめた挙動 (EOF のときに `errno` を戻す、`access` を 1 回
    呼ぶ) に依っており、glibc の版によっては GNU が添える `errno` が変わり得る。
- 書き込みに失敗したら `uptime: write error: ...` で終了コード 1。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- utmp を 1 回の読み込みで読む (glibc の `getutxent` は 1 件ごとにロック・`alarm`・`pread` を行う。
  who の README を参照)。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 (ソースからビルドしたもの) との比較 (Linux x86-64、4 コアの
VM。他の作業と並行して計測したため、ばらつきが大きい)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `uptime` (utmp なし。2000 回) | 1.1 ms ± 0.2 | 1.3 ms ± 0.2 |
| `uptime FILE` (5 件。2000 回) | 1.2 ms ± 0.4 | 1.3 ms ± 0.2 |
| `uptime FILE` (100,001 件、38 MB。20 回) | 131.1 ms ± 2.8 | 28.8 ms ± 5.6 |

起動時間の差は、`libgcc_s.so` のコンストラクタの `cpuid` の分 (who と同じ)。大きな utmp では GNU の約 4.5 倍速い。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows**: utmp もロードアベレージも無い。既定の utmp (オペランド無し) なら、起動時刻を
  `GetTickCount64` (起動してからの時間) から求める (gnulib の native Windows 版は `C:\pagefile.sys` の
  更新時刻を使う)。現在時刻は `GetLocalTime`。出力は `up ...,  0 users` で終わる
  (`getloadavg` が失敗したときの GNU の書式)。ファイルを指定すると起動時刻が分からず終了コード 1。
  確かめたのはビルドだけ。
- **macOS**: 起動時刻が分からない場合、`getutxent` の読み込みで起きた `errno` は再現しない
  (`setlocale` の後の `errno` だけを添える)。ロードアベレージは
  libc の `getloadavg`。確かめたのはビルドだけ。
- **翻訳**: メッセージ・`day`/`days`・`user`/`users` の翻訳には対応しない (GNU も翻訳が無ければ英語)。
- **utmp のロック・SIGPIPE・不正なオプションの表示・プログラム名**: who の README の「GNU との差異」と同じ。
- **ヘルプ・バージョン**: 文面は独自 (`uptime (fast-shell) <バージョン>`)。
