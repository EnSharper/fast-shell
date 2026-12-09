# users

ログインしているユーザーの名前を、並べ替えて空白で区切って表示する。GNU coreutils 9.4 の `users` と互換。

utmp の読み込みは [who](../who/README.md) のライブラリ (`who::run_users`。gnulib の `readutmp.c` に
当たる部分) と共有し、このクレートはそれを呼ぶだけになっている。utmp の読み方・macOS と Windows の
扱い・GNU との差異は who の README を参照。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オペランドが無ければ既定の utmp (`/var/run/utmp`) を読み、プロセスが無くなった記録を除く。1 つなら
  そのファイル (`/var/log/wtmp` など) を読む。2 つ以上は `extra operand` (2 つ目を表示) で終了コード 1。
- 利用者の記録 (`USER_PROCESS` で名前が空でないもの) の名前を、末尾の空白を除いて `strcmp` の順
  (バイト順) に並べる。同じ名前も繰り返す。1 件も無ければ何も表示しない。
- GNU の `parse_gnu_standard_options_only` と同じく、最初に現れたオプションだけを解釈する
  (`users a --help` はヘルプ)。`POSIXLY_CORRECT` なら最初のオペランドで解析を止める。
- 書き込みに失敗したら `users: write error: ...` で終了コード 1。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`)。utmp を 1 回の読み込みで読む (who の README を参照)。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の作業と並行して
計測したため、ばらつきが大きい)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `users` (utmp なし。3000 回の中央値、括弧内は最小) | 1.60 ms (0.85) | 2.88 ms (0.97) |
| `users FILE` (100,000 件の wtmp。20 回の平均) | 152.8 ms ± 5.9 | 43.4 ms ± 4.4 |

起動時間の差はばらつきの範囲内 (最小値では `libgcc_s.so` のコンストラクタの `cpuid` の分 0.1 ms ほど遅い)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

who の README の「GNU との差異」(utmp のロック・macOS・Windows・SIGPIPE など) と同じ。
ヘルプ・バージョンの文面は独自 (`users (fast-shell) <バージョン>`)。
