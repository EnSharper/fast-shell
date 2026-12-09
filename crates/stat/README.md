# stat

ファイルやファイルシステムの状態を表示する。GNU coreutils 9.4 の `stat` と互換。

## 使い方

```
stat [OPTION]... FILE...
```

## 対応オプション

| オプション | 内容 |
|---|---|
| `-L`, `--dereference` | シンボリックリンクをたどる |
| `-f`, `--file-system` | ファイルではなく、ファイルを含むファイルシステムの状態を表示する |
| `--cached=MODE` | 属性のキャッシュの使い方 (`always`・`never`・`default`。statx の `AT_STATX_*`) |
| `-c`, `--format=FORMAT` | 既定の書式の代わりに `FORMAT` を使い、ファイルごとに改行を付ける |
| `--printf=FORMAT` | `--format` と同じだが、バックスラッシュのエスケープを解釈し、改行を付けない |
| `-t`, `--terse` | 簡潔な形式で表示する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- 書式の指定子はファイルが `%a %A %b %B %C %d %D %f %F %g %G %h %i %m %n %N %o %r %R %s %t %T %u %U %w
  %W %x %X %y %Y %z %Z` と `%Hd %Ld %Hr %Lr`、ファイルシステムが `%a %b %c %d %f %i %l %n %s %S %t %T`
  (GNU と同じ)。それ以外の文字は `?` になる。
- 指定子の前には printf のフラグ (`'-+ #0I`)・幅・精度を書ける。GNU と同じく指定子ごとに使えるフラグだけを
  残す (文字列は `-` だけ、符号付きの数は `'-+ 0`、符号無しの数は `'-0`、8 進数・16 進数は `-#0`)。
  文字列の精度はバイト数で切り詰める。
- 秒数の指定子 (`%W %X %Y %Z`) の精度は小数部の桁数 (`%.Y` は 9 桁、10 桁以上は 0 を補う)。幅は小数部を
  含めた全体の幅で、GNU の `out_epoch_sec` の計算 (整数部の幅を計算し直して、残りを小数部の後ろの空白で
  埋める) をそのまま移植している。負の時刻の小数部も GNU と同じ (`-0.500` 等)。
- 人が読む形式の時刻 (`%w %x %y %z`) は `YYYY-MM-DD hh:mm:ss.nnnnnnnnn +zzzz` (環境変数 `TZ` に従う。
  地方時に変換できなければ GNU と同じくエポックからの秒数)。生成時刻が無ければ `%w` は `-`、`%W` は `0`。
- `%N` は名前を引用し、シンボリックリンクなら ` -> ` とリンク先を続ける。`-c`・`--printf` の書式に `%N` の
  並びがあれば環境変数 `QUOTING_STYLE` (`literal`・`shell`・`shell-always`・`shell-escape`・
  `shell-escape-always`・`c`・`c-maybe`・`escape`・`locale`・`clocale`。一意な省略形も可) の方式で引用し、
  無ければ `shell-escape-always`、不正なら `stat: ignoring invalid value of environment variable
  QUOTING_STYLE: 'x'` を表示して `shell-escape-always`。既定の書式 (と `%0N` のように `%N` の並びが無い書式)
  では引用しない。gnulib の `quotearg` の移植 (`fsh_common::quotearg`) を使う。
- `--printf` のエスケープは `\a \b \e \f \n \r \t \v \" \\`、`\NNN` (8 進数 1〜3 桁)、`\xHH` (16 進数 1〜2 桁)。
  それ以外は `stat: warning: unrecognized escape '\q'` を表示してその文字を出力し、末尾の `\` は
  `stat: warning: backslash at end of format` を表示して `\` を出力する。
- `%%` は `%`、書式の末尾の `%` 1 文字はそのまま出力する。`%5%` や末尾の `%-` のようにフラグ等の付いた
  `%`・不完全な指定は `stat: '%5%': invalid directive` で終了コード 1 (それまでの出力は書き出す)。
- 既定の書式は GNU と同じ。デバイスファイル (ブロック・キャラクタ) では `Device type: %Hr,%Lr` の行を使う。
  SELinux が有効なら (libselinux の `is_selinux_enabled` と同じ判定。読み書きできる selinuxfs があり、
  `/etc/selinux/config` があれば) 既定の書式に `Context: %C`、
  `-t` の書式に `%C` を加える。
- `-` は標準入力を調べる (Linux は `statx (0, "", AT_EMPTY_PATH)`。起動時に閉じていれば
  `cannot stat standard input: Bad file descriptor`)。`-f` では
  `using '-' to denote standard input does not work in file system mode` で失敗する。
- エラーは `cannot statx 'f': 理由` (Linux。それ以外は `cannot stat`)、
  `cannot read file system information for 'f': 理由`、`cannot read symbolic link 'l': 理由`、
  `failed to get security context of 'f': 理由` (GNU と同じく出力は `?`)、`failed to canonicalize 'f': 理由`
  (`%m`) 等。失敗したファイルがあれば終了コード 1。
- オプションの解析は GNU の `getopt_long` と同じ (オペランドの後ろのオプション、`--`、`POSIXLY_CORRECT`、
  長いオプションの省略形)。`--cached` の不正な値は GNU と同じ一覧を表示して終了コード 1。
- 書き込みに失敗したら `stat: write error: 理由` で終了コード 1。GNU と同じく、エラーメッセージの前の書き出しで
  失敗して最後に書き出すものが無ければ原因を付けない (`stat -c %n f nonexist >/dev/full`)。読み手が終了した
  場合 (EPIPE) は静かに終了する。

### GNU の挙動をそのまま再現している点

- `%0N` のように、`%N` に文字列では使えないフラグがちょうど 1 つ付いていると、シンボリックリンクの
  リンク先の後ろに `s` が付く (GNU が 1 回目の出力で書き換えた書式を 2 回目に使い回すため)。
- 書式に `%N` という 2 文字の並びが無ければ (`%-20N` 等) `QUOTING_STYLE` を読まず、引用しない。
- `%m` (マウントポイント) は GNU と同じく、bind マウントの元をマウントの一覧
  (`/proc/self/mountinfo`) から探し、無ければ作業ディレクトリを移しながら親をたどって
  デバイス番号が変わる所を探す。元の作業ディレクトリは gnulib の `save_cwd` と同じく、検索用に開いた
  記述子 (Linux は `O_PATH`。読めないディレクトリでもよい) か、開けなければ `getcwd` の名前で戻る。
- 時差が 0 でタイムゾーンの略称が `-` で始まる場合 (`TZ=Factory`、`TZ='<-00>0'`) は、`%z` を `-0000` と
  表示する (gnulib の `nstrftime` と同じ)。
- 幅・精度が巨大な指定 (`%1500000000s`・`%.99999999999999999999Y` 等) も GNU と同じバイト数を出力する。
  埋め草はメモリに溜めず、出力のバッファの大きさずつ書き出す (32 ビットのターゲットでも動く)。
  `INT_MAX` を超える幅・精度は glibc の printf と同じく何も出力しない (精度は `out_epoch_sec` と同じく
  `INT_MAX` で頭打ちにしてから使う)。

## プラットフォームごとの扱い

- **Linux (glibc)**: GNU と同じく `statx` を使う (`--cached` に応じて `AT_STATX_DONT_SYNC`・
  `AT_STATX_FORCE_SYNC` を付け、`never` 以外では `AT_NO_AUTOMOUNT` を付ける。マスクは書式から GNU と同じく
  求める)。カーネルが `statx` に対応していなければ glibc が `fstatat64` で代わりに取る (生成時刻は `-`)。
  古い Docker などの seccomp が `statx` を `EPERM` で拒む場合も、x86-64・aarch64 などの 64 ビットでは
  glibc と同じく `fstatat64` で取る (`--cached=always`・`never` は glibc と同じく `Invalid argument` に
  なる。GNU は `cannot statx 'f': Operation not permitted` で失敗する。下の「GNU との差異」)。
  32 ビットの glibc では `fstatat64` も内部で `statx` を使うため、seccomp の `EPERM` では GNU と同じく
  失敗する。i686 でも `statx` と `statfs64` で 64 ビットの値を取る。ファイルシステムの種類名 (`%T`) は GNU の
  `human_fstype` の表 (132 種類) と同じで、無ければ `UNKNOWN (0x...)`。`%i` は `f_fsid` の 2 つの語を
  GNU と同じ順に連結する。
- **macOS**: `lstat`・`stat`・`fstat` を使い、生成時刻は `st_birthtime` (gnulib の `get_stat_birthtime` と
  同じく、0 秒や範囲外のナノ秒は不明として `%w` を `-`、`%W` を `0` にする)。`--cached` は使わない。
  ファイルシステムの情報は `statfs` で、種類名は `f_fstypename`、`%l` (名前の最大長) は GNU と同じく `?`、
  `%S` は `f_bsize`。`%C` は `Operation not supported` で失敗する。bind マウントは無いため `%m` は親を
  たどる方法だけで求める。
- **Windows** (合理的な近似):
  - `GetFileInformationByHandle` で情報を取る。デバイス番号 (`%d`・`%D`) はボリュームのシリアル番号
    (`%Hd` は 0、`%Ld` はシリアル番号)、i ノード番号はファイルインデックス、リンク数は実際の値。
  - モードは gnulib の Windows 用の `stat` と同じ規則で属性から作る (ディレクトリは `0777`、ファイルは
    `0666`、読み取り専用なら書き込みを落とし、`.exe`・`.com`・`.bat`・`.cmd` は実行可能)。リパースポイントは
    `-L` が無ければシンボリックリンク (`0777`) として扱う。パイプ等の情報を取れないものは FIFO とする。
  - 所有者・グループの ID は 0、名前は `UNKNOWN`。`%o` は 4096、`%b` はサイズを 512 バイト単位に
    切り上げた値。生成時刻は作成日時、`%z`・`%Z` (状態の変更時刻) は更新時刻と同じ。
  - 地方時は Windows のタイムゾーンの設定で変換する (環境変数 `TZ` は見ない)。
  - `-f` は `GetDiskFreeSpaceW` (クラスタのサイズ)・`GetDiskFreeSpaceExW` (容量。クラスタのサイズで
    割ってブロック数にする。32 ビットで頭打ちにならず、使える量はクォータを反映する)・
    `GetVolumeInformationW` で取る (ブロックサイズはクラスタのサイズ、
    `%i` はボリュームのシリアル番号、`%l` は名前の最大長、`%T` はファイルシステムの名前 (`NTFS` 等)、
    `%t` は `?`、`%c`・`%d` は 0)。`%m` はボリュームのルート (`C:\` 等)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
  GNU は SELinux のために `libselinux` と `libpcre2-8` を動的リンクするが、fast-shell は読み込まない。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- ユーザー名・グループ名 (`getpwuid`・`getgrgid`) の結果を ID ごとに覚え、ファイルごとに
  `/etc/passwd`・`/etc/group` を読み直さない (GNU は毎回引く)。
- 人が読む形式の時刻は、直前と同じ秒なら地方時への変換をやり直さない。数値・文字列の整形は printf を
  通さずに直接バッファに書く。
- 出力は 64 KiB のバッファに溜めて書き出す。
- ユーザー名・グループ名の検索結果は `BTreeMap` に覚える (`HashMap` の乱数の初期化を避ける)。

### 計測結果

hyperfine (`-N`、200 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の作業と並行して
計測したため、ばらつきが大きい)。`(5000)` は 1 つのディレクトリの 5000 個の小さなファイルを一度に指定した場合。

| コマンド | GNU | fast-shell |
|---|---|---|
| `stat FILE...` (5000) | 39.6 ms ± 6.4 | 10.1 ms ± 2.0 |
| `stat -c %s FILE...` (5000) | 5.5 ms ± 1.1 | 5.4 ms ± 1.1 |
| `stat -t FILE...` (5000) | 10.7 ms ± 1.6 | 8.9 ms ± 1.6 |
| `stat -c '%U:%G %y' FILE...` (5000) | 26.1 ms ± 4.0 | 5.6 ms ± 1.0 |
| `stat f1` | 1.5 ms ± 0.3 | 1.4 ms ± 0.2 |
| `stat -c %s f1` | 1.4 ms ± 0.3 | 1.4 ms ± 0.3 |
| `stat -f /` | 1.4 ms ± 0.3 | 1.4 ms ± 0.7 |

既定の書式とユーザー名・時刻を含む書式では、名前の検索と時刻の変換を省くことで 4 倍前後速い。
`-c %s` のように `statx` だけで済む書式はシステムコールの時間が大半で、GNU と同程度。

## GNU との差異

- **ロケール**: 数値の桁区切り (`'` フラグ) は入れず、小数点は常に `.` (C・C.UTF-8 ロケールと同じ)。
  桁区切りや `,` の小数点を使うロケールでは GNU と異なる。メッセージは翻訳しない。
  UTF-8 の文字の表示可否 (`%N` の引用) は `fsh_common::quote` と同じ近似 (C1 制御文字・行/段落区切り・
  非文字を表示できないとし、未割り当ての文字は表示できるとする)。
- **SELinux**: コンテキスト (`%C`) は Linux では `security.selinux` 拡張属性を直接読む
  (`getxattr`・`lgetxattr`)。libselinux の mcstrans による変換はしない。
- **seccomp で拒まれた `statx`**: 古い Docker などの seccomp が `statx` を `EPERM` で拒む環境では、std と
  同じく不正な引数での `statx` が `EFAULT` にならないことで見分けて `fstatat64` に戻す (GNU は glibc の
  `statx` が `EPERM` を返すので失敗する)。32 ビットの glibc では `fstatat64` も内部で `statx` を使うため、
  GNU と同じく失敗する。`fstatat64` に戻せるのは x86-64・aarch64 などの 64 ビットだけ。
- **i686 (32 ビットの `time_t`)**: 2038 年以降など `time_t` に収まらない時刻は地方時に変換できないため、
  `%x` 等はエポックからの秒数で表示する (GNU は 64 ビットの `time_t` でビルドされていれば変換する)。
- **Windows・macOS**: 上記「プラットフォームごとの扱い」のとおり。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
