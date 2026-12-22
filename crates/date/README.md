# date

日時を表示・設定する。GNU coreutils 9.4 の `date` と互換。

## 使い方

```
date [OPTION]... [+FORMAT]
date [-u|--utc|--universal] [MMDDhhmm[[CC]YY][.ss]]
```

## 対応オプション

| オプション | 内容 |
|---|---|
| `-d`, `--date=STRING` | 今の時刻の代わりに `STRING` の表す時刻を表示する |
| `--debug` | 日時の解釈の過程と注意を標準エラーに表示する |
| `-f`, `--file=DATEFILE` | `DATEFILE` (`-` は標準入力) の各行を `-d` と同じく解釈して表示する |
| `-I[FMT]`, `--iso-8601[=FMT]` | ISO 8601 の形式 (`date`・`hours`・`minutes`・`seconds`・`ns`) |
| `--resolution` | 時刻の分解能を表示する |
| `-R`, `--rfc-email` (`--rfc-822`・`--rfc-2822`) | RFC 5322 の形式 |
| `--rfc-3339=FMT` | RFC 3339 の形式 (`date`・`seconds`・`ns`) |
| `-r`, `--reference=FILE` | `FILE` の更新時刻を表示する |
| `-s`, `--set=STRING` | `STRING` の表す時刻にシステムの時計を設定する |
| `-u`, `--utc`, `--universal` (`--uct`) | UTC で表示・設定する (`TZ=UTC0` と同じ) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- **書式** (`+FORMAT`): gnulib の `nstrftime.c` (`fprintftime`) を移植している (`fsh_common::strftime`。`crates/fsh-common/src/strftime.rs`)。
  すべての指定子 (`%N`・`%q`・`%s`・`%P`・`%k`・`%l`・`%:z`・`%::z`・`%:::z` などの GNU 拡張を含む)、
  フラグ (`-` `_` `0` `+` `^` `#`)・幅 (`INT_MAX` で頭打ち)・修飾子 (`E`・`O`) を GNU と同じに扱う。
  不正な指定 (`%Q`・`%5%`・`%:x`・`%::::z`・末尾の `%`) は GNU と同じく `%` からそのまま出力する。
  GNU (gnulib) が libc の strftime に任せる指定 (曜日・月の名前、`%c`・`%x`・`%X`・`%r`・`%p`、`E`・`O` の
  修飾子) も同じく libc に任せ (曜日・月の名前と AM/PM は C ロケールの表から引く。結果は同じ)、幅とフラグは
  gnulib と同じく後から付ける。`%-N` は GNU と同じく分解能に合わせた桁数 (`%9N` 等) にする。
  巨大な幅 (`%2147483647d`) も GNU と同じバイト数を、メモリに溜めずに出力する。
- **日時の文字列** (`-d`・`-f`・`-s`): gnulib の `parse-datetime.y` を移植している (`fsh_common::datetime::parse_datetime`)。
  字句解析・単語の表 (月・曜日・単位・相対語・タイムゾーンの略称 (`JST`・`EST`・`CEST` 等 47 個と
  `UTC`・`GMT`・`UT`、軍用の 1 文字)・意味動作・`parse_datetime_body` をそのまま移植し、構文解析は Bison が
  生成した LALR(1) の表 (gnulib の `parse-datetime.c`。31 個の shift/reduce 衝突の解決を含む) と同じ表で
  駆動する (スタックの上限 20 も同じ)。相対的な表現 (`next tuesday`・`2 days ago`・`last month`・
  `+1 week`・`tomorrow`・`now`・`fortnight`)、`@秒数` (小数も)、ISO 8601、`TZ="..."` で始まる文字列、
  数値のタイムゾーン (`+0900`・`-05:30`・`UTC+3`)、地方のタイムゾーンの略称 (`TZ` の今と 3 四半期先の
  略称。夏時間の判定に使う)、括弧のコメント、2 桁の年 (69〜99 は 19xx)、夏時間の境目の存在しない時刻の
  エラー、桁あふれの検出も GNU と同じ。`--debug` の出力 (`date: parsed date part: ...`・
  `date: error: invalid date/time value:` 等) も GNU と同じ文面にしている。
  `fsh_common::datetime` に置いて touch (`-d`・`-t`) と共有している。
- **タイムゾーン**: gnulib の `time_rz.c` と同じく、TZ 環境変数を一時的に書き換えて libc の `localtime_r`・
  `mktime` を呼ぶ (`fsh_common::datetime::tm`)。IANA の名前・POSIX 形式 (`EST5EDT,M3.2.0,M11.1.0`)・不正な値・空の値の
  解釈は libc に任せるので GNU と同じになる。glibc の `mktime` は前回の結果を覚えていて曖昧な時刻
  (夏時間の終わりの重なり) の解釈に影響するため、`%s` も GNU と同じく `mktime` で求め直し、呼び出しの
  回数を GNU に合わせている。
- **`date MMDDhhmm[[CC]YY][.ss]`**: gnulib の `posixtm.c` を移植している (`fsh_common::datetime::posixtm`。2 桁の年は
  69〜99 が 19xx、`.60` は次の秒)。`-s` とともに、時計を設定し (Linux は `clock_settime`、権限が無ければ
  `date: cannot set date: Operation not permitted`)、設定の成否によらずその時刻を表示する。
- **エラー**: `invalid date '...'`、`time '...' is out of range`、`the argument '...' lacks a leading '+';`、
  `multiple output formats specified`、`extra operand '...'`、
  `the options to specify dates for printing are mutually exclusive`、
  `the options to print and set the time may not be used together`、`--iso-8601`・`--rfc-3339` の不正な値
  (GNU と同じ一覧)、`-f` の開けない・読めないファイル (`date: f: No such file or directory`・
  `date: 'standard input': read error: ...`)、`-r` の調べられないファイル。終了コードも GNU と同じ。
  `-f` の解釈できない行は C の文字列と同じく最初の NUL までを表示する (解釈も NUL まで)。
- オプションの解析は GNU の `getopt_long` と同じ (オペランドの後ろのオプション、`--`、`POSIXLY_CORRECT`、
  長いオプションの省略形と曖昧さ (`--rfc`))。
- 書き込みに失敗したら `date: write error: 理由` で終了コード 1。`-f` では GNU と同じく失敗した後も最後の
  行まで解釈を続けて `invalid date` を表示し、最後のエラーメッセージの後に書く出力が無ければ理由を付けない
  (GNU の `close_stream` が errno を 0 にするため)。読み手が終了した場合 (EPIPE) は静かに
  終了する (GNU は SIGPIPE で終了する)。

## プラットフォームごとの扱い

- **Linux (glibc)**: 上記のとおり。i686 は `time_t` が 32 ビットなので、GNU を 32 ビットの `time_t` で
  ビルドした場合と同じく、日時の文字列の数や結果が `time_t` に収まらなければ `invalid date`
  (`-d @3000000000`・`-d '2038-01-19 03:14:07 UTC +10 seconds'`)、`-r` 等の時刻を地方時に変換できなければ
  `time '...' is out of range` になる (64 ビットの `time_t` の GNU とは異なる)。
- **macOS**: libc の `localtime_r`・`mktime`・`timegm`・`tzset`・`strftime` を使う (GNU を macOS でビルド
  した場合と同じく、libc に任せる指定は macOS の strftime の結果になる)。時計の設定は `settimeofday`。
- **Windows** (合理的な近似):
  - 地方時は UCRT の `_localtime64_s`・`_mktime64`・`_tzset` で変換する。TZ は UCRT が解釈できる形
    (`PST8PDT`・`UTC0` など。夏時間は米国の規則) だけを扱い、IANA の名前 (`Asia/Tokyo`) は使えない。
    TZ が無ければ Windows のタイムゾーンの設定に従う。扱える時刻は 1970〜3000 年。
  - UCRT の `struct tm` には UTC からの差と略称が無いため、gnulib の `HAVE_TM_GMTOFF` が無い場合と同じく
    差は地方時と UTC の差から、略称は `_get_tzname` で求める。
  - libc の strftime に任せる指定は glibc の C ロケールの結果を真似る (年は 4 桁に埋める。扱える範囲では
    glibc と同じ)。
  - 時計の設定 (`-s`・`MMDDhhmm`) は gnulib と同じく対応せず、`cannot set date: Function not implemented`
    で失敗する (時刻は表示する)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- `-f` では行ごとに今の時刻とその 3 四半期先を地方時に変換する (地方のタイムゾーンの略称を求めるため)。
  同じ TZ と時刻の変換結果を覚えておき、使い回す (GNU は毎回 `localtime_r` を呼ぶ)。glibc では `mktime` が
  返す `struct tm` が `localtime_r` の結果と同じなので、それも覚えておき、続く表示の変換を省く。
- `-f` では行ごとにメモリを確保しない。タイムゾーンの略称は 22 バイトまで構造体の中に持ち、構文解析の
  スタックは行の間で使い回す (`dates.txt` の 10 万行で確保の回数が約 236 万回から 32 回になる)。
- 曜日・月の名前と AM/PM は libc の strftime を呼ばずに表から引く。
- 出力は 64 KiB のバッファに溜めて書き出す。入力は 256 KiB のバッファで読む。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の作業と並行して
計測したため、ばらつきが大きい)。`dates.txt` は 10 万行 (`@秒数`・`2024-MM-DD hh:mm:ss`・`N days ago`・
`2023-06-DD 12:00 UTC +N hours` を 1/4 ずつ)、`TZ=Asia/Tokyo`。`-f` の行は交互に 40 回の平均 ± 標準偏差。

| コマンド | GNU | fast-shell |
|---|---|---|
| `date` | 3.1 ms ± 2.1 | 3.1 ms ± 2.0 |
| `date +%s` | 3.6 ms ± 2.4 | 3.5 ms ± 1.8 |
| `date -d '2024-01-01 12:00 +1 day'` | 3.2 ms ± 1.9 | 3.7 ms ± 2.3 |
| `date -f dates.txt` | 309.3 ms ± 60.8 | 133.3 ms ± 28.2 |
| `date -u -f dates.txt +%s` | 251.1 ms ± 46.5 | 127.1 ms ± 24.3 |
| `date -f dates.txt -Ins` | 336.2 ms ± 68.9 | 151.8 ms ± 24.9 |

1 回の起動はほぼ起動時間だけで GNU と同程度 (ばらつきの範囲)。`-f` は地方時の変換の使い回し、
メモリの確保の少なさ、書式化の軽さで 2 倍前後速い。

## GNU との差異

- **ロケール**: C・POSIX・C.UTF-8 だけを対象にし、メッセージは翻訳しない。`setlocale` を呼ばないため、
  `LC_TIME` によらず、曜日・月の名前も `%c`・`%x`・`%X`・`%r`・`%p` も既定の書式も C ロケールの結果になる
  (GNU は既定の書式に `nl_langinfo (_DATE_FMT)` を使う)。UTF-8 ロケールではエラーメッセージの引用符が
  `‘…’` になる (GNU と同じ)。
- **`--help`・`--version`**: 文面は fast-shell のもの。
- **EPIPE**: GNU は SIGPIPE で終了するが、他のコマンドと同じく静かに終了コード 0 (またはそれまでの結果) で
  終了する。
- **i686・Windows**: 上記「プラットフォームごとの扱い」のとおり。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
