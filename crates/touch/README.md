# touch

各ファイルのアクセス時刻と更新時刻を変える (無いファイルは空のファイルとして作る)。GNU coreutils 9.4 の `touch` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-a` | アクセス時刻だけを変える |
| `-c`, `--no-create` | ファイルを作らない |
| `-d`, `--date=STRING` | 今の時刻の代わりに STRING の日時を使う |
| `-f` | 何もしない (互換のため) |
| `-h`, `--no-dereference` | シンボリックリンクが指す先ではなく、リンク自体の時刻を変える (ファイルは作らない) |
| `-m` | 更新時刻だけを変える |
| `-r`, `--reference=FILE` | 今の時刻の代わりに FILE の時刻を使う |
| `-t STAMP` | 今の時刻の代わりに `[[CC]YY]MMDDhhmm[.ss]` の時刻を使う |
| `--time=WORD` | 変える時刻 (`access`・`atime`・`use` は `-a`、`modify`・`mtime` は `-m`) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- **時刻の指定**: `-d` は gnulib の `parse_datetime`、`-t` と古い形式は `posixtime` と同じ解釈
  (`fsh_common::datetime`。date と共通)。`-t` は値を読んだ時点で解析し、不正なら `invalid date format 'X'` で
  直ちに終了する (後ろの不正なオプションより先に報告する)。`-d` は全部のオプションを読んでから解析する。
  `-t` は秒が 60 なら次の秒とし、存在しない日時 (2 月 30 日など) は拒む。世紀を省略した年は 69〜99 が 19xx、
  00〜68 が 20xx。月日時分だけなら今年。
- **`-r` と `-d` の併用**: `-r` のファイルの時刻 (`-h` なら `lstat`) を基準にした相対的な時刻にする
  (`-a`・`-m` で選んだ方だけを解析する)。`-t` と `-r`・`-d` の併用は `cannot specify times from more than one source`。
- **`-d now`**: `-a`・`-m` が無く、結果が今の時刻と同じで、本当に今の時刻を指す文字列なら、指定が無いのと同じに扱う
  (時刻に NULL を渡すので、所有者でなくても書き込めるファイルなら成功する。GNU と同じ判定)。
- **古い形式** `touch MMDDhhmm[YY] FILE...`: `-t`・`-d`・`-r` が無く、オペランドが 2 つ以上あり、`_POSIX2_VERSION` が
  200112 より前 (既定は 200809 なので通常は無効) のときだけ、最初のオペランドを時刻とみなす。年は 69〜99 だけを受け付ける
  (`PDS_PRE_2000`)。`POSIXLY_CORRECT` が無ければ `warning: 'touch 0102030499' is obsolete; use 'touch -t 199901020304.00'` を出す。
- **ファイルの扱い** (Unix): GNU と同じシステムコールを同じ順で使う。
  - `-c`・`-h` が無ければ `open (O_WRONLY | O_CREAT | O_NONBLOCK | O_NOCTTY, 0666)` で開いて (作られるファイルの
    モードは `0666 & ~umask`) fd 0 に付け替え (`fd_reopen`)、`futimens` してから閉じる。FIFO は読み手を待たない。
    閉じるのに失敗したら `failed to close`。
  - 開けなかった場合と `-c`・`-h` のときは `utimensat (AT_FDCWD, FILE, ..., -h ? AT_SYMLINK_NOFOLLOW : 0)`。
  - 時刻を変えられなければ、開くのに失敗していればその理由で `cannot touch 'F'` (ディレクトリで `EISDIR` のときを除く)、
    そうでなければ `setting times of 'F'`。`-c` で `ENOENT` なら黙って飛ばす。失敗したファイルがあっても残りを処理し、
    終了コード 1 で終わる。
  - 時刻を指定しない場合 (`-a`・`-m` も無い) は時刻に NULL を渡す (書き込めれば所有者でなくても成功する)。
    指定した場合や片方だけの場合は `UTIME_NOW`・`UTIME_OMIT` を使うので、所有者でなければ `Operation not permitted`。
- **`-`**: 標準出力のファイルの時刻を `futimens (1, ...)` で変える。閉じた標準出力では `setting times of '-': Bad file descriptor`
  (`-c` なら黙って成功)。
- エラーメッセージのファイル名は GNU の `quoteaf` と同じ形、日時の文字列は `quote` と同じ形 (UTF-8 のロケールでは ‘…’) で引用する。

## 高速化の方法

実行時間はほぼ起動時間とファイルごとのシステムコールだけなので、次のようにしている。

- 起動処理を減らす (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- ファイルごとのシステムコールを GNU と同じ最小限にする (`openat`・`dup2` (最初だけ)・`utimensat`・`close`)。
  ファイル名の C 文字列はスタックの領域に作り、ファイルごとのメモリの確保を避ける。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の処理と同時に動いているため
ばらつきが大きい)。5000 ファイルは `d/f0000` 〜 `d/f4999` を引数に並べたもの (作成は毎回ディレクトリを作り直す)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `touch f` (既存の 1 ファイル。起動時間) | 2.0 ms ± 1.4 | 2.1 ms ± 1.4 |
| `touch -d '2001-02-03 04:05:06' f` | 2.4 ms ± 1.5 | 2.2 ms ± 1.3 |
| `touch -t 200102030405 f` | 1.9 ms ± 1.2 | 2.5 ms ± 1.7 |
| `touch d/f0000 ... d/f4999` (既存の 5000 ファイルの更新) | 12.8 ms ± 2.7 | 11.3 ms ± 3.1 |
| `touch -c -d 2001-01-01 d/f0000 ... d/f4999` | 7.4 ms ± 1.9 | 8.3 ms ± 2.8 |
| `touch d/f0000 ... d/f4999` (5000 ファイルの作成) | 620 ms ± 155 | 628 ms ± 135 |

差はばらつきの範囲内 (作成はファイルシステムの処理が大半を占める)。システムコールの列はファイルごとに GNU と同じ。

## GNU との差異

- **Windows** (Unix の動作を近似する):
  - 時刻は `SetFileTime` (std の `File::set_times`) で変える。分解能は 100 ナノ秒。扱える時刻は、`-t`・`-d` の暦の日時と
    古い形式が 1970〜3000 年 (UCRT の `_mktime64` による。date と同じ。範囲外は `invalid date format`)、`-d @秒数` と `-r` が
    1601 年以降 (それより前はファイルごとに `Invalid argument` 相当のエラー)。今の時刻 (`UTIME_NOW` 相当) はファイルごとに `SystemTime::now()` を使う。
  - ファイルはまず書き込み用に開いて (無ければ作る) その時刻を変える。開けなければ (読み込み専用の属性・ディレクトリ・`-c`・`-h`)、
    `FILE_WRITE_ATTRIBUTES` と `FILE_FLAG_BACKUP_SEMANTICS` (ディレクトリ用) で開き直して変える。
    `-h` では `FILE_FLAG_OPEN_REPARSE_POINT` を付けてシンボリックリンク (リパースポイント) 自体を変える。
  - FIFO・`O_NONBLOCK`・`O_NOCTTY`・umask に相当するものは無い。作られるファイルの属性は OS の既定。
    ディレクトリかどうかは、開くのに失敗した理由ではなく `metadata` で判定する。エラーの文言は OS のもの。
  - 時刻を指定しない場合も今の時刻を明示的に設定する (Unix のような「書き込めれば所有者でなくても成功する」区別は無い)。
  - ハンドルを閉じるときのエラーは報告しない。
- **macOS**: Unix と同じく `open`・`futimens`・`utimensat` を使う (macOS 10.13 以降)。`open` が末尾の `/` に返すエラーなど、
  OS ごとの errno は OS に従う (GNU も同じ)。
- **32 ビットの Linux (i686)**: `time_t` が 32 ビットなので、2038 年以降・1901 年より前の時刻は `-d`・`-t` で
  `invalid date format`、`-r` のファイルの時刻なら `failed to get attributes of ...: Value too large for defined data type`
  で何もせずに終了する
  (GNU も 32 ビットの `time_t` でビルドした場合は同じ範囲に制限される)。
- **閉じた標準入出力**: 起動時に閉じていた fd 0〜2 は `fsh_common::stdfds` が `/dev/null` で埋めるが、ファイルを処理する
  直前に `stdfds::reclose` で閉じ直し、GNU と同じ fd の状態にする。そのため `touch /dev/stdin <&-` は GNU と同じく
  `No such file or directory` で失敗し (`/dev/null` の時刻を変えない)、閉じた標準出力での `-` は `Bad file descriptor`
  (`-c` なら黙って成功) になる。GNU と同じく fd 0 に開き直すので、`/dev/stdin` を 2 回指定したときなどの結果も同じ。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`touch (fast-shell) <バージョン>`)。`Usage:` の行のプログラム名は
  常に `touch` (GNU は起動時の名前)。メッセージの翻訳には対応しない。
