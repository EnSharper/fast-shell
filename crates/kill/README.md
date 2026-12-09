# kill

プロセスにシグナルを送る・シグナルの一覧を表示する。GNU coreutils 9.4 の `kill` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-s`, `--signal=SIGNAL`, `-SIGNAL` | 送るシグナルを名前か番号で指定する (既定は TERM) |
| `-l`, `--list` | シグナル名の一覧を表示する。SIGNAL を指定したら名前と番号を相互に変換する |
| `-t`, `--table` | シグナルの番号・名前・説明の表を表示する |
| `-n SIGNAL` | `-s` と同じ (GNU で説明の無い bash 互換のオプション) |
| `-L` | `-t` と同じ (GNU で説明の無い procps 互換のオプション) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- SIGNAL は `fsh_common::signal::operand2sig` で解釈する (GNU の `operand2sig`)。名前は大文字・小文字を
  区別せず、`SIG` を付けてもよい (`hup`・`SIGHUP`)。`RTMIN`・`RTMIN+N`・`RTMAX-N`・`EXIT` (0) も受け付ける。
  番号は終了ステータス (`$?`) とみなして 0x7F (255 以上は 0xFF) で切り詰める (`130` は INT、`137` は KILL、
  `256` は 0)。名前の無い番号 (Linux の 32・33 など) と不正な名前は `'X': invalid signal`。
- `-l SIGNAL...`: 数字で始まるものは名前を、それ以外は番号を 1 行ずつ出力する。不正なものは報告して飛ばし、
  終了コード 1。`-t SIGNAL...` はその行だけの表 (`0` を指定すれば `EXIT` の行も出る)。
- PID は `strtoimax` と同じ規則 (先頭の空白・符号を許す) で読み、`int` に収まらないもの・数字の後ろに余りが
  あるものは `'X': invalid process id`。負の PID はプロセスグループ、0 は自分のプロセスグループ、-1 は
  送れるすべてのプロセス (`kill(2)` のとおり)。送れなければ `'PID': No such process` などを表示して続け、
  終了コード 1。
- 使い方のエラーは終了コード 1 (`no process ID specified`、`multiple signals specified`、
  `cannot combine signal with -l or -t`、`multiple -l or -t options specified`)。
- 書き込みに失敗したら `kill: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。

### オプションの解釈 (GNU の癖の再現)

GNU は `-9`・`-HUP` を「省略可能な引数を取る短いオプション」(`"0::1::…Z::"`) として glibc の
`getopt_long` に解析させ、その後の `optind` とポインタの位置で意味を決める。結果が glibc の引数の並べ替えの
途中の状態に依存するため、汎用の `fsh_common::getopt` ではなく glibc の `_getopt_internal_r`
(`exchange` による並べ替え、`first_nonopt`・`last_nonopt` の管理) をこのクレートに移して同じ結果にしている。

- `-SIGNAL` は 1 つ目の引数のときだけシグナルの指定。数字で始まる `-N` がそれ以外の位置にあれば、そこから後ろを
  PID とみなして解析を終える (`kill -s 9 -123` はプロセスグループ 123 に送る)。このとき、それより前の
  オペランドは並べ替えの前なので捨てられる (`kill 100 -123` は 100 に送らず、プロセスグループ 123 にだけ送る。
  GNU と同じ)。`POSIXLY_CORRECT` があれば最初のオペランドで解析を終えるので、`kill 100 -123` は両方に送る。
- 英字で始まる `-SIGNAL` は、要素の先頭にないと `invalid option -- H` (引用符なし。`-lHUP` など)。
- `-l` の後ろの `-9` は 2 つ目の引数なのでオペランドになり、`'-9': invalid signal`。

## 高速化の方法

一度に送るシグナルや表示する一覧は小さいので、処理時間はほぼ起動時間で決まる。

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 出力はまとめて 1 回の `write` で書く。シグナルの送信は `kill(2)` を 1 回ずつ呼ぶだけ。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。
GNU はシステムの `/usr/bin/kill` (procps 版) ではなく、coreutils 9.4 をソースからビルドしたもの
(`--disable-nls`)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `kill -l` | 1.0 ms ± 0.2 | 1.1 ms ± 0.1 |
| `kill -t` | 1.0 ms ± 0.2 | 1.2 ms ± 0.4 |
| `kill -0 PID` (テストで起動した `sleep` の PID) | 1.0 ms ± 0.2 | 1.2 ms ± 0.2 |
| `kill -l 9 HUP RTMIN+3` | 1.0 ms ± 0.2 | 1.1 ms ± 0.2 |

GNU より 0.1〜0.2 ms 遅い。処理はどれも数マイクロ秒で、差は起動時間 (`libgcc_s.so` のコンストラクタの `cpuid` 。
true の README を参照) による。他の作業と CPU を共有する VM での計測なので、ばらつきが大きい。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **シグナルの説明 (`-t`)**: Unix では libc の `strsignal` の文面を使うが、`setlocale` を呼ばないので
  常に英語 (GNU はロケールに合わせて翻訳された文面になる)。
- **標準出力と標準エラーの順序**: `-l`・`-t` の出力はまとめて最後に書くので、端末に出したときに
  `kill -l 9 FOO 1` のエラー (`'FOO': invalid signal`) が一覧より先に表示される (GNU は標準出力が
  行バッファなので、行の順に交互に表示される)。リダイレクトした場合の内容は同じ。
- **ヘルプ・バージョン**: 文面は独自 (`kill (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
  `--help`・`--version`・`-l` の出力先のパイプが閉じられた場合はシグナルで終了せず静かに終了する。
- **Windows**: シグナルもプロセスグループも無いので次のように近似する。
  - 指定できるシグナルは MSVC の表 (`INT`・`ILL`・`ABRT`・`FPE`・`SEGV`・`TERM`・`BREAK`。番号は
    `signal.h` のもの) の名前と番号だけ (`-9`・`-KILL` は `invalid signal`)。
  - シグナル 0 は `OpenProcess` でプロセスを開けるか (存在して、問い合わせの権限があるか) だけを確かめる。
  - それ以外のシグナルは `TerminateProcess` でプロセスを終了させる。終了コードは Unix でシグナルで
    終わったときのシェルの値 (128 + シグナル番号。TERM なら 143。timeout と同じ)。
  - 0 以下の PID (プロセスグループ) には送れず、`The parameter is incorrect.` (`ERROR_INVALID_PARAMETER`)
    で失敗する。存在しない PID も同じメッセージになる (`OpenProcess` の失敗)。
  - `-t` の説明は gnulib の `strsignal` の英語の文面 (表に無い BREAK は `Unknown signal 21`)。
