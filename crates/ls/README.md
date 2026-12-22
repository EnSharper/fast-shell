# ls (dir・vdir)

ディレクトリの内容を一覧表示する。GNU coreutils 9.4 の `ls`・`dir`・`vdir` と互換。

3 つのコマンドは GNU と同じく 1 つの実装 (このクレートのライブラリ) を共有し、既定の表示だけが異なる
(`crates/dir`・`crates/vdir` は `ls::main` を呼ぶだけ)。

| コマンド | 既定の表示形式 | 既定の引用の方式 | `-q` の既定 |
|---|---|---|---|
| `ls` | 端末なら複数列 (`-C`)、そうでなければ 1 列 (`-1`) | 端末なら `shell-escape`、そうでなければ `literal` | 端末なら有効 |
| `dir` | 複数列 (`-C`) | `escape` (`-b`) | 無効 |
| `vdir` | 詳細 (`-l`) | `escape` (`-b`) | 無効 |

## 対応オプション

GNU 9.4 の全オプションに対応する。

| オプション | 内容 |
|---|---|
| `-a`, `--all` / `-A`, `--almost-all` | `.` で始まる項目も表示する / `.`・`..` を除いて表示する |
| `--author` | `-l` で作成者 (Linux では所有者と同じ) も表示する |
| `-b`, `--escape` / `-N`, `--literal` / `-Q`, `--quote-name` | `escape` / `literal` / `c` の引用 |
| `--quoting-style=WORD` | `literal`・`locale`・`shell`・`shell-always`・`shell-escape`・`shell-escape-always`・`c`・`c-maybe`・`escape`・`clocale` |
| `-q`, `--hide-control-chars` / `--show-control-chars` | 表示できない文字を `?` にする / しない |
| `--block-size=SIZE`, `-k`, `--kibibytes` | 大きさ・ブロック数の単位 (`human_options` と同じ解釈) |
| `-h`, `--human-readable` / `--si` | 1024 / 1000 の累乗の単位で表示する |
| `-B`, `--ignore-backups` / `-I`, `--ignore=PATTERN` / `--hide=PATTERN` | 項目を表示しない (`fnmatch` の `FNM_PERIOD`) |
| `-c` / `-u` / `--time=WORD` | 状態の変更時刻 / アクセス時刻 / 時刻の種類 (`atime`・`ctime`・`mtime`・`birth` と別名) |
| `-C` / `-x` / `-m` / `-1` / `-l` / `--format=WORD` | 列 (縦に並べる) / 列 (横に並べる) / カンマ区切り / 1 列 / 詳細 |
| `--color[=WHEN]` | 色を付ける (`LS_COLORS` の解釈と既定の色、`auto` は端末のときだけ) |
| `-d`, `--directory` | ディレクトリの中身ではなくディレクトリ自身を表示する |
| `-D`, `--dired` | Emacs の dired 向けの出力 (名前の位置の一覧) |
| `-f` | `-a -U` と同じ (色・ハイパーリンク・`-s` を無効にし、`-l` を取り消す) |
| `-F`, `--classify[=WHEN]` / `--file-type` / `-p` / `--indicator-style=WORD` | 種類を表す記号 (`*/=>@|`) を付ける |
| `--full-time` | `-l --time-style=full-iso` と同じ |
| `-g` / `-o` / `-G`, `--no-group` / `-n`, `--numeric-uid-gid` | 所有者・グループを表示しない / 番号で表示する (`-l` を含む) |
| `--group-directories-first` | ディレクトリを先に並べる |
| `-H`, `--dereference-command-line` / `--dereference-command-line-symlink-to-dir` / `-L`, `--dereference` | シンボリックリンクをたどる |
| `--hyperlink[=WHEN]` | 名前を `file://` のハイパーリンク (OSC 8) にする |
| `-i`, `--inode` / `-s`, `--size` | i ノード番号 / 割り当てたブロック数を表示する |
| `-R`, `--recursive` | 再帰的に表示する (輪は `not listing already-listed directory`) |
| `-r` / `-S` / `-t` / `-U` / `-v` / `-X` / `--sort=WORD` | 逆順 / 大きさ / 時刻 / 並べない / 版 (`filevercmp`) / 拡張子 / `width` を含む指定 |
| `--time-style=STYLE` | `full-iso`・`long-iso`・`iso`・`locale`・`+FORMAT` (`posix-` の接頭辞、改行で古い時刻と最近の時刻を分ける) |
| `-T`, `--tabsize=COLS` / `-w`, `--width=COLS` | タブの間隔 / 表示の幅 (0 は無制限) |
| `-Z`, `--context` | セキュリティコンテキストを表示する (SELinux が無ければ `?`) |
| `--zero` | 各行を NUL で終える |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

環境変数 `COLUMNS`・`TABSIZE`・`QUOTING_STYLE`・`TIME_STYLE`・`LS_BLOCK_SIZE`・`BLOCK_SIZE`・`BLOCKSIZE`・
`LS_COLORS`・`COLORTERM`・`TERM` (色の既定の判断に dircolors の既定のデータベースの `TERM` の一覧を使う)・
`TZ`・`POSIXLY_CORRECT` (オプションの並べ替えをしない。ブロックの既定の単位を 512 にする) も GNU と同じく扱う。
エラーの終了コード (軽い問題は 1、コマンドラインの引数に関わる問題・不正な引数は 2、`--sort` などの値の誤りは 1) も同じ。

## 実装

GNU の `ls.c` の構造 (ファイルの表 `cwd_file`、並べた順 `sorted_file`、後で表示するディレクトリの
スタック `pending_dirs`、`gobble_file`・`print_dir`・`extract_dirs_from_files` など) をそのまま移している。

- 引数の解釈 (`src/args.rs`) は `decode_switches`。オプションを前から順に処理し、誤りはその場で終了する。
- ファイル名の引用は gnulib の `quotearg_buffer_restyled` の移植 (`fsh_common::quotearg`。`set_char_quoting` で
  加える文字 (`quote_these_too`) も扱う)。`-q` の `?` への置き換え、
  `shell` 系の外側の引用符の分だけ字下げを揃える処理 (`align_variable_outer_quotes`) も GNU と同じ。
- 色 (`src/colors.rs`) は `parse_ls_color`・`get_funky_string` と既定の色 (dircolors.hin)。拡張子の大文字・
  小文字の扱い (`exact_match`) も同じ。
- 時刻 (`src/timefmt.rs`) は `fsh_common::strftime` (gnulib の `nstrftime`) を使い、よく使う書式は直接書く。
- 版の比較は sort の `-V` と同じ gnulib の `filevercmp` (`fsh_common::filevercmp`)。
- 名前の比較は GNU と同じく `strcoll` (ロケールの `LC_COLLATE` が C・POSIX・C.UTF-8 ならバイトの比較と同じなので
  `strcoll` を呼ばない)。`setlocale (LC_ALL, "")` をして、`MB_CUR_MAX` に当たる文字コードの判断と
  `hard_locale (LC_TIME)` (`posix-` の接頭辞の扱い) も実際のロケールで行う。
- ACL の有無 (`+`) は gnulib の `file_has_acl` (Linux の `listxattr`。NFSv4 の ACL の自明さの判定を含む)、
  セキュリティコンテキスト (`.`・`-Z`) は libselinux の `getfilecon` と同じく拡張属性 `security.selinux`。

## 高速化の方法

- 出力は 64 KiB のバッファに溜めて書き出す (GNU は stdio)。
- 項目の情報はディレクトリの記述子からの相対で取る (`statx (dirfd, name)`。GNU は `dir/name` のパス)。
- SELinux が動いていないとき (`/sys/fs/selinux` が selinuxfs でないとき。起動時に 1 回調べる。読み取り
  専用や `/etc/selinux/config` が無くても、カーネルの LSM がラベルを返しうるので動いているとみなす)、
  `-l` の拡張属性の確認を 1 回の `llistxattr` にまとめる (GNU は
  `lgetxattr ("security.selinux")` と `listxattr` の 2 回)。一覧に `security.selinux` があるときだけ値を読む。
  一覧を取れなければ GNU と同じ順で個別に調べ直す (エラーの扱いを変えないため)。これで `-l` のシステムコールが
  1 項目あたり 3 回から 2 回になる。SELinux が有効なときは、FUSE・ラベルの無い NFS・CIFS・9p などで LSM が
  一覧に無いラベルを返すため、GNU と同じく常に `getfilecon` に当たる読み込みをする (ACL の確認だけ一覧を使う)。
- 名前のバイト順の並べ替えは、全部の名前に共通の接頭辞の次の 8 バイトを並べ替えの対象と一緒に持ち、それが
  等しいときだけ名前を比べる (比較のたびに名前を読みに行かない)。
- 名前は 1 つのバッファに続けて置き (名前ごとにメモリを確保しない)、リンク先などの一部のファイルだけが持つ
  情報は別に確保して、項目ごとの情報を小さくする。
- 英数字と安全な記号だけの名前は、引用も `?` への置き換えも要らず表示幅も長さと同じなので、先に判定して
  引用と幅の計算を省く (常に引用符を付ける方式を除く)。
- 複数列の列の数は、多い方から順に試して、収まった時点で決める (GNU は全部の列の数を並行して試す)。
- 大きさ・ブロック数は、単位の変換だけで済む場合は `human_readable` を通さずに書く。
- 所有者・グループの名前は表示幅と一緒に ID ごとに覚え、直前のファイルと同じ ID なら探さない。時刻の変換は、
  直前のファイルと同じ秒なら省く。
- `-l` の 1 行は使い回すバッファで組み立てる。`literal` の引用 (端末でない場合の既定) は何もしないので呼ばない。
- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`、ウォームアップ 3 回) による GNU coreutils 9.4 との比較 (Linux x86-64・ext4、4 コアの VM。
キャッシュに載った状態。他の作業と並行して計測したため、ばらつきが大きい)。交互に 40 回の平均 ± 標準偏差、
`LC_ALL=C.UTF-8`、出力は `/dev/null`。どのディレクトリも 30,000 個のファイルで、`big` は `e00000` の形の名前
(更新時刻はほぼ同じ秒)、`times` は同じ形の名前で更新時刻がすべて異なる、`src` は
`some_module_name_N.component.rs`、`quoted` は空白と日本語を含む名前。単位は ms。

| コマンド | GNU | fast-shell |
|---|---|---|
| `ls big` | 30.0 ± 4.5 | 18.1 ± 2.5 |
| `ls -C big` | 33.6 ± 6.2 | 17.0 ± 3.5 |
| `ls -1U big` | 11.9 ± 2.0 | 9.4 ± 1.9 |
| `dir big` | 35.2 ± 6.0 | 16.8 ± 2.7 |
| `ls -l big` | 119.9 ± 18.6 | 83.7 ± 12.2 |
| `ls -l times` | 108.1 ± 17.4 | 88.3 ± 14.2 |
| `ls src` | 37.2 ± 5.2 | 23.7 ± 3.1 |
| `dir src` | 48.1 ± 7.7 | 24.2 ± 3.5 |
| `ls -C quoted` | 47.8 ± 7.2 | 20.8 ± 3.1 |

名前だけの表示は、並べ替え・引用・列の計算を減らしたぶん 1.6〜2.3 倍速い。`ls -1U` は時間の大半が
ディレクトリの読み込み、`-l` は大半がシステムコール (`statx` と拡張属性の確認) なので差は小さい (2〜4 割)。

## プラットフォームごとの扱い

- **Linux**: 上記のとおり。生成時刻 (`--time=birth`) は `statx` で取り、取れなければ GNU と同じく `?` を表示する。
  カーネルが `statx` に対応しなければ glibc と同じく `fstatat64` で取る。古い Docker などの seccomp が `statx` を
  `EPERM` で拒む場合も、x86-64・aarch64 などの 64 ビットでは `fstatat64` に戻す (GNU は
  `cannot access 'X': Operation not permitted` になる。下の「GNU との差異」)。32 ビットの glibc では
  `fstatat64` も内部で `statx` を使うため、seccomp の `EPERM` では GNU と同じく失敗する。
- **macOS**: 項目の情報は `fstatat` (生成時刻は `st_birthtime`)。ACL と SELinux は扱わない (ACL の `+` は
  付かず、`-Z` は `?`)。
- **`fnmatch`** (`--ignore`・`--hide`・`-B` と `TERM` の照合): glibc の Linux では GNU と同じく glibc の
  `fnmatch` を呼ぶ。それ以外 (macOS・Windows 等) では `fsh_common::fnmatch` (glibc 2.39 の `fnmatch` の移植。
  照合順序・文字の種類は C・C.UTF-8 のロケールのもの) を使う (GNU の ls も glibc 以外では gnulib の
  `fnmatch` を使う)。
- **Windows** (合理的な近似):
  - ディレクトリは `std::fs::read_dir` で読み、`.`・`..` を補う。
  - モードは gnulib の Windows 用の `stat` と同じ規則で属性から作る (読み取り専用なら書き込みの権限を落とす。
    `.exe`・`.com`・`.bat`・`.cmd` は実行可能。リパースポイントはシンボリックリンク)。
  - 所有者・グループは ID 0 として番号で表示する (名前は引かない)。リンク数は 1、i ノード番号は無い (`-i` は `?`)。
    `-R` の輪の検出には `GetFileInformationByHandle` のボリュームのシリアル番号とファイルインデックスを使う。
  - 状態の変更時刻 (`-c`) は更新時刻、生成時刻は作成日時。ブロック数は大きさを 512 バイト単位に切り上げた値。
  - ACL・セキュリティコンテキストは扱わない。名前はバイト順で並べる (`strcoll` を使わない)。
  - 色はエスケープシーケンスをそのまま出力する (Windows 10 以降のコンソール・Windows Terminal で表示できる)。
    端末の幅は `GetConsoleScreenBufferInfo` で取る。ハイパーリンクのホスト名は `COMPUTERNAME`。
  - タイムゾーンは `TZ` ではなく OS の設定に従う (`fsh_common::datetime` の Windows の実装)。
  - `-R` で辿るディレクトリの名前の組み立て (`file_name_concat`) と `.`・`..` の判定は、GNU を Windows 向けに
    ビルドした場合と同じく `\` も区切りとし、ドライブ名 (`C:`) を飛ばす (`fsh_common::filename`)。表示する名前を
    つなぐ区切りは GNU と同じく `/`。

## GNU との差異

- **シグナル**: GNU は端末に色を付けて出力している途中で `SIGINT`・`SIGTSTP` などを受けると色を既定に戻してから
  終了・停止するが、こちらはシグナルを捕まえない (出力の途中で止めると端末の色が残りうる)。
- **SIGPIPE**: 出力先のパイプが閉じられたら、シグナルで終了せず、それまでの終了コードで静かに終了する。
- **書き込みのエラー**: `write error` には常に原因 (`No space left on device` など) を付ける (GNU は stdio の
  バッファの書き出しの時機によって付かないことがある)。
- **ロケール**: 書式の最初の `%b` (既定の書式の月) は、GNU の `abmon_init`・`abformat_init` と同じく
  ロケールの月の略称 (`nl_langinfo (ABMON_1 + i)`) を幅を揃えて使う (ja_JP・de_DE・ar_SA・en_US の UTF-8 で
  GNU と一致を確認した)。それ以外の名前 (2 つ目以降の `%b`、幅や修飾の付いた `%5b`・`%-b`・`%^b`、`%B`・`%a`・`%A`・`%p`) は C ロケールのもの
  (`fsh_common::strftime`。`%c`・`%x` などは libc に任せるのでロケールのもの)。`--time-style=locale` は翻訳の無い
  既定の書式 (C・C.UTF-8 の GNU と同じ)。`wcwidth`・`iswprint` は `unicode-width` と Rust の `char` の分類で
  近似する (`-q` の `?` の置き換えと列の幅の計算)。
- **ケーパビリティ** (`LS_COLORS` の `ca`): 調べない (libcap を使わずにビルドした GNU と同じ。この環境の GNU も同じ)。
- **SELinux**: コンテキストは拡張属性の値をそのまま表示する (mcstrans の変換をしない。SMACK は扱わない)。
- **seccomp で拒まれた `statx`**: 古い Docker などの seccomp が `statx` を `EPERM` で拒む環境では、std と
  同じく不正な引数での `statx` が `EFAULT` にならないことで見分けて `fstatat64` に戻す (GNU は glibc の
  `statx` が `EPERM` を返すので項目の情報を取れない)。32 ビットの glibc では `fstatat64` も内部で `statx`
  を使うため、GNU と同じく失敗する。`fstatat64` に戻せるのは x86-64・aarch64 などの 64 ビットだけ。
- **`--hyperlink` の絶対パス**: gnulib の `canonicalize_filename_mode (CAN_MISSING)` と同じくシンボリックリンクを
  たどるが、20 個を超えるリンクの輪の判定は (親のパス, 残りの名前) で行う (GNU は親の (デバイス, i ノード番号))。
- **i686 (32 ビットの `time_t`)**: 2038-01-19 03:14:07 (UTC) より後や 1901 年より前の時刻は地方時に変換
  できないため、秒数をそのまま表示する (`localtime_rz` が失敗した場合の GNU の表示と同じ。64 ビットの `time_t`
  でビルドした GNU は日時を表示する)。項目の情報は `statx` で 64 ビットの時刻として取るので、並べ替えは正しい。
- **長いパス**: 項目の情報をディレクトリの記述子からの相対で取るため、GNU が `dir/name` のパスで
  `File name too long` になる深さでも情報を取れる (拡張属性とハイパーリンクはパスで扱うので GNU と同じ)。
  そのため `-l` では、GNU が `cannot access 'X': File name too long` を表示して項目を `d????????? ? ? ? ?` と
  表示するところ、こちらは項目の情報を表示し、ACL の取得の失敗として `ls: X: File name too long` を表示する
  (終了コードはどちらも 1)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面の末尾とバージョンの書式は独自 (`ls (fast-shell) <バージョン>`)。
- **Windows・macOS**: 上記「プラットフォームごとの扱い」のとおり。

## 差分検証

`/tmp` に作った木 (空白・改行・タブ・制御文字・非 UTF-8・全角の名前、`'`・`"`・`\`・`:`・`*`・`=`・`|`・`@`・`~`
などを含む名前、壊れた・輪になった・ディレクトリへのシンボリックリンク、ハードリンク、setuid・setgid・sticky・
他人が書けるディレクトリ、FIFO・ソケット・デバイス、2020 年・未来・1970 年・同じ秒で異なるナノ秒の時刻、
5 GiB の疎なファイル、読めない・検索できないディレクトリ、ACL・`security.selinux` を付けたファイル) と
`/usr/bin`・`/dev`・`/proc/1`・`/etc`・`/` で、標準出力・標準エラー・終了コードを GNU と比べた。
オプションの組み合わせ・`LC_ALL=C`・`C.UTF-8`・`TZ`・`COLUMNS`・`TABSIZE`・`QUOTING_STYLE`・`TIME_STYLE`・
`LS_BLOCK_SIZE`・`BLOCK_SIZE`・`LS_COLORS`・`TERM`・`POSIXLY_CORRECT` を変えた 1,347 通り (パイプ)、擬似端末
(幅 1・40・80・150、`COLUMNS` との組み合わせ) での 228 通り、`nobody` で実行した権限の無いディレクトリの 52 通りが
一致した (`/proc` のリンク数など、実行のたびに変わる値を除く)。`localedef` で作った ja_JP・en_US・de_DE・ar_SA の
UTF-8 ロケール (`LOCPATH`) でも `-l`・`-lu`・`-lt`・`-C`・`-x`・`--time-style` の各種と `TZ` の組み合わせ 88 通りを比べ、
上記の 2 つ目以降の `%b` の 6 通りを除いて一致した。
