# cp

ファイルとディレクトリをコピーする。GNU coreutils 9.4 (上流) の `cp` と互換。

コピーの本体 (GNU の `copy.c`・`cp-hash.c`・`force-link.c` に当たる) はこのクレートのライブラリとして
公開し、mv (別のファイルシステムへの移動) と install から使えるようにしている (下の「ライブラリ」を参照)。
cp のコマンドの部分 (GNU の `cp.c`) は `cp::run`。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-a`, `--archive` | `-dR --preserve=all` と同じ (属性の保存の失敗の一部を表示しない) |
| `--attributes-only` | 内容をコピーせず、属性だけをコピーする (既存の作る先は切り詰めない) |
| `--backup[=CONTROL]`, `-b` | 既存の作る先のバックアップを作る (`none`/`off`・`simple`/`never`・`existing`/`nil`・`numbered`/`t`) |
| `-S`, `--suffix=SUFFIX` | 単純なバックアップの接尾辞 (既定は `~`) |
| `--copy-contents` | `-R` で特殊なファイル (FIFO・デバイス) の内容をコピーする |
| `-d` | `--no-dereference --preserve=links` と同じ |
| `--debug` | コピーの方法を表示する (`-v` を含む) |
| `-f`, `--force` | 既存の作る先を開けなければ削除して作り直す |
| `-i`, `--interactive` | 置き換える前に問い合わせる |
| `-H` | コマンドラインのシンボリックリンクだけ辿る |
| `-l`, `--link` | コピーせずにハードリンクを作る |
| `-L`, `--dereference` | シンボリックリンクを常に辿る |
| `-n`, `--no-clobber` | 既存のファイルを置き換えない (`not replacing 'X'` を表示して終了コード 1。前の `-i` より優先し、`-u` を無効にする) |
| `-P`, `--no-dereference` | シンボリックリンクを辿らない |
| `-p` | `--preserve=mode,ownership,timestamps` と同じ |
| `--preserve[=ATTR_LIST]` | 属性を保存する (`mode`・`ownership`・`timestamps`・`links`・`context`・`xattr`・`all`) |
| `--no-preserve=ATTR_LIST` | 属性を保存しない |
| `--parents` | コピー元の名前全体を作る先のディレクトリの下に作る (`--path` は古い別名) |
| `-R`, `-r`, `--recursive` | ディレクトリを再帰的にコピーする |
| `--reflink[=WHEN]` | クローン (CoW) によるコピー (`auto`・`always`・`never`。値を省けば `always`) |
| `--remove-destination` | 開く前に既存の作る先を削除する |
| `--sparse=WHEN` | 疎なファイルの作り方 (`never`・`auto`・`always`) |
| `--strip-trailing-slashes` | コピー元の末尾の `/` を除く |
| `-s`, `--symbolic-link` | コピーせずにシンボリックリンクを作る |
| `-t`, `--target-directory=DIRECTORY` | コピー先のディレクトリ |
| `-T`, `--no-target-directory` | コピー先を常に普通のファイルとして扱う |
| `--update[=UPDATE]`, `-u` | 置き換える既存のファイル (`all`・`none`・`older`。値を省けば `older`) |
| `-v`, `--verbose` | コピーしたファイルを表示する |
| `-x`, `--one-file-system` | 別のファイルシステムのディレクトリの中へ進まない |
| `-Z`, `--context[=CTX]` | SELinux のコンテキスト (SELinux には対応しないので、GNU の無効な環境と同じく `-Z` は無視し、`--context=CTX` は警告して無視する) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

## 処理

GNU の `copy_internal`・`copy_reg`・`copy_dir`・`same_file_ok`・`do_copy`・`make_dir_parents_private`・
`re_protect` などを、システムコールの順序とエラーメッセージを含めてそのまま移植している。主な点:

- **作る先の決め方**: `-t DIR`、または最後のオペランドがディレクトリとして開ければ (`O_PATH | O_DIRECTORY`)
  その中に作る。3 つ以上のオペランドで最後がディレクトリでなければ `target 'X': Not a directory`。
  コピー元の最後の要素の `..` は `.` にする (`cp -R src/.. dst` は `dst` へ)。作る先のディレクトリは
  記述子で開き (macOS は `O_SEARCH`。読み取りの権限の無いディレクトリも開ける)、その中の名前は `*at` のシステムコールで扱う。
- **既存の作る先**: `'A' and 'B' are the same file` (GNU の `same_file_ok` の判定をすべて移植)、
  `cannot overwrite directory`・`cannot overwrite non-directory`、`-i` の問い合わせ (`overwrite 'X'? `、
  書き込めないファイルでは `unwritable 'X' (mode 0444, r--r--r--); try anyway? `・`-f` 等では
  `replace 'X', overriding mode ...`)、`--update` (作る先の更新時刻が元以上なら飛ばす)、`-n`
  (`not replacing 'X'`。終了コード 1。`--backup` とは同時に指定できない)・`--update=none`
  (黙って飛ばす。`--debug` では `skipped 'X'`)、`--remove-destination`・`-f`
  (開けなければ削除して `removed 'X'`)、ぶら下がったシンボリックリンクへの書き込みの拒否
  (`not writing through dangling symlink`。`POSIXLY_CORRECT` があれば辿って書く)。
- **コマンドラインの複数のファイル**: 同じコピー元を 2 回指定したら `warning: source file 'X' specified
  more than once`、この実行で作ったファイルを置き換えようとしたら `will not overwrite just-created`、
  作ったシンボリックリンクを通して書こうとしたら `will not copy 'X' through just-created symlink`
  (GNU の `src_info`・`dest_info`)。
- **ディレクトリ**: `-r` が無ければ `-r not specified; omitting directory`。項目は GNU と同じく i ノード
  番号の順に処理する (gnulib の `savedir (SAVEDIR_SORT_FASTREAD)`)。自分自身の中へのコピーは
  `cannot copy a directory, 'X', into itself, 'Y'`、シンボリックリンクの輪は
  `cannot copy cyclic symbolic link`。作ったディレクトリは最初は自分に書き込み・検索の権限を付けて作り、
  中身をコピーしてから権限を戻す。
- **ハードリンク**: `--preserve=links` (`-a`・`-d`) では、コピー元の i ノードと作った先の名前を
  対応付け、同じ i ノードに再び出会ったらハードリンクを作る (GNU の `remember_copied`)。`-l` は
  ハードリンク、`-s` はシンボリックリンクを作る (相対名のシンボリックリンクは現在のディレクトリにだけ
  作れる)。既存の作る先の置き換えは同じディレクトリの一時的な名前 (`CuXXXXXX`) で作ってから名前を変える。
- **特殊なファイル**: `-R` では FIFO・デバイス・ソケットを作り直し (`mknodat`)、そうでなければ (または
  `--copy-contents` では) 内容を通常のファイルとしてコピーする。
- **バックアップ**: 共通の [`fsh_common::backup`](../fsh-common/src/backup.rs) の `backup_file_rename`
  を使う (番号付きの名前の競合の再試行を含む)。`-v` では ` (backup: 'X')` を付ける。コピーに失敗したら
  元に戻す (`cannot un-backup`・`(unbackup)`)。`cp -f --backup a a` は `a` のバックアップを作る。
  バックアップを作ると元が失われる場合は `backing up 'X' might destroy source;  'Y' not copied`。
- **内容のコピー** (Linux): GNU と同じく、まず `FICLONE` でクローンを試し (`--reflink=never` 以外)、
  穴を探さない場合は `copy_file_range`、使えなければ (`EXDEV`・`ENOSYS` 等) `read`・`write` にする。
  元が疎らしい (`st_blocks` が大きさより小さい) 場合は `SEEK_DATA`・`SEEK_HOLE` でデータの範囲だけを
  コピーし、`--sparse=always` ではブロックの大きさ分のゼロの並びも穴にする (`fallocate` の
  `PUNCH_HOLE`)。`--debug` の表示 (`copy offload: yes, reflink: unsupported, sparse detection: no` 等)
  は GNU と同じ値になる。バッファの大きさは GNU の `io_blksize`・`buffer_lcm` と同じ。
- **属性の保存**: 時刻はナノ秒まで (`futimens`・`utimensat`)、所有者 (`fchown`。失敗したらグループだけ
  試す。root でなければ `EPERM` は無視する)、モード (`fchmod` してから ACL の拡張属性
  `system.posix_acl_*` をコピーする。gnulib の `qcopy_acl` の xattr の版)、拡張属性 (libattr の
  `attr_copy_fd` と同じく `/etc/xattr.conf` で `permissions`・`skip` とされたものを除く)。エラーの表示の
  出し分け (`-a` は `ENOTSUP` 等を表示しない、`--preserve=xattr` はすべて表示して失敗とする、
  `failed to preserve ownership for`・`preserving permissions for`・`preserving times for`・
  `clearing permissions for` 等) も GNU と同じ。
- **--parents**: 途中のディレクトリを作り (`-v` では `a -> dst/a` の形)、コピーの後で属性を直す。
- **32 ビットの glibc (i686 等)**: GNU (`_TIME_BITS 64`) と同じく 2038 年より後の時刻を扱う。`stat` は
  `statx` で取り (カーネルが対応していない `ENOSYS` か、seccomp 等で拒まれた `EPERM` なら
  `fstatat64`。ただし glibc の 32 ビットの `fstatat64` も内部で `statx` を使うため、seccomp の `EPERM` では
  GNU と同じく失敗する)、時刻の設定は `__utimensat64`・`__futimens64` を使う (glibc 2.34 以降が要る)。
- **エラーメッセージ・終了コード**: GNU と同じ文面 (ファイル名の引用は `quoteaf`・`quotef`・`quote` の
  別まで合わせる)。`-v` の書き込みエラーは `write error`、`-i` で読んだ標準入力の後始末は ln と同じ。

## ライブラリ (mv・install から使う)

- `cp::options::CpOptions`: GNU の `struct cp_options`。`CpOptions::default_for(privileged)` が
  `cp_options_default`、`CpOptions::cp_default(posixly_correct)` が cp の `cp_option_init`。
  `move_mode`・`no_copy`・`install_mode`・`set_mode`・`mode`・`stdin_tty`・`last_file`・
  `rename_errno` など mv・install の項目も持つ。
- `cp::copy::Copier`: コピーの状態。`Copier::new(options, Reporter::new(prog, utf8, verbose))` で作り
  (`use_stdout` が偽なら `-v`・`--debug` 等の標準出力への表示は捨てる)、
  `copy(src, dst_name, &dst_dir, rel_off, DstState::Unknown)` (GNU の `copy`) を呼ぶ。`dst_name[rel_off..]` が
  `dst_dir` からの相対名 (`rel_off` は `dst_name.len()` 以下)。`DstState` は GNU の `nonexistent_dst`
  (`Unknown`・`Missing`・`MissingOrDanglingSymlink`)、結果の `CopyResult` は `ok`・`copy_into_self`・
  `rename_succeeded`。`dest_info_init`・`src_info_init`・`forget_created`・`cached_umask` と、
  表示 (`Copier::rep`。`error`・`print`・`finish`) と問い合わせの読み手 (`Copier::input`) も公開する。
- `cp::sys::Dir`: 作る先のディレクトリ (`Dir::cwd()`・`Dir::target_directory_operand(name)`)。
- mv の名前の変更 (`renameatu (..., RENAME_NOREPLACE)`)・`abandon_move`・`cannot move ... to a
  subdirectory of itself`・`inter-device move failed` などの `move_mode` の部分も移植してある
  (mv を実装するときに検証する)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
  libselinux・libacl・libattr を読み込まない (拡張属性・ACL はシステムコールを直接呼ぶ)。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- システムコールの順序・回数は GNU とほぼ同じ (下の「計測結果」の 2 点を除く。`strace` で確認)。内容のコピーはカーネルの中で行う
  (`copy_file_range`。GNU と同じ)。
- 再帰の 1 段あたりのスタックを GNU と同じ程度にする (エラーの表示の書式は別の関数に分け、
  NUL 終端の名前のスタックのバッファはインライン展開しない関数に置く。1000 段の木のコピーに要る
  スタックは GNU と同じ 1.25 MiB)。
- ファイルごとのメモリの確保を減らす (システムコールに渡す NUL 終端の名前は短ければスタックに作る、
  データのバッファを使い回す)。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。ext4。他の作業と並行しているため
ばらつきが大きい)。各回の前に `--prepare` で作る先を消して `sync` する。

| コマンド | GNU | fast-shell |
|---|---|---|
| `cp big out` (512 MiB の乱数、10 回) | 141.2 ms ± 18.1 | 127.5 ms ± 8.4 |
| `cp -r tree out` (300 個のディレクトリに 30000 個の小さなファイル、計 118 MiB、10 回) | 8.00 s ± 0.71 | 6.93 s ± 1.08 |
| `cp -a tree out` (同上、10 回) | 8.05 s ± 1.19 | 8.54 s ± 0.66 |
| `cp sparse out` (2 GiB の疎なファイル、データは 64 MiB、10 回) | 17.8 ms ± 1.5 | 16.3 ms ± 0.3 |
| `cp --sparse=always big out` (512 MiB、ゼロの並びを探す、10 回) | 177.2 ms ± 5.7 | 175.4 ms ± 1.9 |
| `cp small out2` (起動時間、300 回) | 1.4 ms ± 0.1 | 1.3 ms ± 0.1 |

どれも時間のほとんどはカーネルの中 (システム時間) で、差はばらつきの範囲内 (小さなファイルの木は
書き戻しの影響で回ごとの差が大きい)。システムコールは GNU とほぼ同じで、次の 2 つだけ減らしている
(結果と `--debug` の表示は変わらない):

- `--reflink=auto` (既定) で `FICLONE` が `EOPNOTSUPP`・`ENOTTY` (作る先のファイルシステムの性質で
  決まるエラー) で失敗したら、同じコピー元・作る先のデバイスの組では呼ばずに同じ失敗とする (そのために
  作る先の `fstat` をクローンの前に行う)。`EXDEV` は bind mount (Linux 5.18 未満)・overlayfs などで
  同じデバイスの組でも結果が変わりうるので覚えない。`--reflink=always` では常に呼ぶ。
- 128 KiB 未満の通常のファイルでは `posix_fadvise (SEQUENTIAL)` を省く。

1000 個のファイルの木の `strace -c` では、GNU の 12 回/ファイルに対して 10 回/ファイル。

## GNU との差異

- **-n (Ubuntu の /usr/bin/cp との違い)**: 上流の GNU 9.4 と同じく、既存のファイルを置き換えずに
  `not replacing 'X'` を表示して終了コード 1 にする (`-n --backup` は
  `options --backup and --no-clobber are mutually exclusive`、`-n` の後の `--update=...` は無視する)。
  Debian・Ubuntu の coreutils 9.4 (`cp-n.diff` を適用した `/usr/bin/cp`) は `-n` を `--update=none` と
  同じ扱いにして (黙って飛ばして終了コード 0。`--backup`・後の `--update` と組み合わせられる)、
  `warning: behavior of -n is non-portable and may change in future; use --update=none instead` を
  表示するため、`-n` の動作だけはそちらと異なる。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージ・問い合わせの先頭は常に `cp:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`cp (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
- **SELinux**: 対応しない (SELinux が無効な環境の GNU と同じ動作。`--preserve=context` は
  `cannot preserve security context without an SELinux-enabled kernel`)。
- **--update の時刻の比較**: 作る先のファイルシステムの時刻の精度をナノ秒とみなして比べる (gnulib の
  `utimecmp` は精度を推定し、`-p` では元の時刻をその精度に切り詰めてから比べる。ext4・tmpfs・XFS・Btrfs
  など精度がナノ秒のファイルシステムでは同じ結果)。
- **拡張属性の設定**: `/etc/xattr.conf` のパターンは `*`・`?` だけを扱う (libattr は `fnmatch`)。
- **一時的な名前**: `-l`・`-s` で既存の作る先を置き換えるときの `CuXXXXXX` の乱数は GNU と異なる。
- **SIGPIPE**: `-v` の出力先のパイプが閉じられた場合、シグナルで終了せず静かに続ける。
- **同じ名前の判定の失敗**: 親ディレクトリを `stat` できない場合 (GNU は起こらないはずとして終了する)、
  同じ名前ではないものとして続ける。
- **macOS**: クローン (`fclonefileat`)・`fcopyfile` は使わず、`read`・`write` (疎なファイルは
  `SEEK_DATA`・`SEEK_HOLE`) でコピーする (`--debug` は `reflink: unsupported`)。拡張属性・ACL は
  コピーせず (GNU を libattr 無しでビルドした場合と同じ。`--preserve=xattr` は
  `cannot preserve extended attributes, cp is built without xattr support`)、モードは `chmod` で設定する。
- **Windows**: 近似で動かす。
  - 内容は `read`・`write` でコピーする (穴は作らない。`CopyFileExW` は使わない)。
  - モードは読み取り専用の属性だけを扱う (書き込みのビットがすべて無ければ読み取り専用)。所有者・
    拡張属性・ACL は保存しない (所有者の変更は何もせずに成功とする)。時刻は `SetFileTime`
    (`File::set_times`) で設定する。
  - FIFO・デバイスは作れない (`cannot create special file`)。シンボリックリンクは、値をリンクの親
    ディレクトリから解決した先がディレクトリならディレクトリのシンボリックリンクにする (作るには
    管理者の権限か開発者モードが要る)。`-l` でシンボリックリンク自体へのハードリンクは作らず、
    シンボリックリンクとしてコピーする (GNU の `CAN_HARDLINK_SYMLINKS` が偽の場合)。
  - デバイスと i ノード番号はボリュームのシリアル番号とファイルのインデックスで代用する。取得できない
    場合は、別のファイルを同じファイルとみなさないよう、プロセスの中で一意な値にする。
  - ディレクトリの項目は読んだ順に処理する。

## 最初の PR に入れたもの・残したもの

- 入れたもの: 上の全オプション、Linux での `copy_file_range`・`FICLONE`・`SEEK_DATA`/`SEEK_HOLE`・
  `--sparse`・`--debug`、属性 (モード・所有者・ナノ秒の時刻・拡張属性・POSIX ACL) の保存とエラーの
  出し分け、ハードリンク・シンボリックリンク・特殊なファイル・`--parents`・バックアップ、mv・install から
  使うライブラリの形。
- 残したもの: macOS の `fclonefileat`・`fcopyfile`・ACL (`ACL_TYPE_EXTENDED`)、Windows の
  `CopyFileExW` (属性・ストリームの複製)、SELinux、utimecmp の時刻の精度の推定。
