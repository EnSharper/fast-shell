# install

ファイルをコピーして、モード・所有者・グループを設定する。GNU coreutils 9.4 の `install` と互換。

コピーの本体は [cp のライブラリ](../cp/README.md#ライブラリ-mvinstall-から使う) (`cp::copy::Copier`) を
GNU の install.c の `cp_option_init` と同じ設定 (`install_mode`・`set_mode`・`mode = 0600`・
`unlink_dest_before_opening`・`dereference = always`・`copy_as_regular`) で使う。このクレートは
GNU の install.c (所有者・モード・時刻の設定、`-C` の比較、strip) と、`-d`・`-D` で使う gnulib の
`make_dir_parents`・`mkancesdirs`・`dirchownmod` を移植している。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--backup[=CONTROL]`, `-b` | 既存の作る先のバックアップを作る (`none`/`off`・`simple`/`never`・`existing`/`nil`・`numbered`/`t`) |
| `-S`, `--suffix=SUFFIX` | 単純なバックアップの接尾辞 (既定は `~`。`-S` だけでもバックアップを作る) |
| `-c` | 無視する |
| `-C`, `--compare` | コピー元と作る先の内容・所有者・モードが同じなら作る先を変えない |
| `-d`, `--directory` | オペランドをディレクトリとして、途中も含めて作る |
| `-D` | 作る先の途中のディレクトリ (`-t` ではそのディレクトリ全体) を作ってからコピーする |
| `--debug` | コピーの方法を表示する (`-v` を含む) |
| `-g`, `--group=GROUP` | グループ (名前か数値) |
| `-m`, `--mode=MODE` | モード (chmod と同じ書式。既定は `rwxr-xr-x`) |
| `-o`, `--owner=OWNER` | 所有者 (名前か数値) |
| `-p`, `--preserve-timestamps` | コピー元のアクセス時刻・更新時刻を作る先に付ける |
| `-s`, `--strip` | 作る先に strip を実行する |
| `--strip-program=PROGRAM` | strip に使うプログラム |
| `-t`, `--target-directory=DIRECTORY` | コピー先のディレクトリ |
| `-T`, `--no-target-directory` | 作る先を常に普通のファイルとして扱う |
| `-v`, `--verbose` | 作ったファイル・ディレクトリを表示する |
| `--preserve-context`, `-Z`, `--context[=CTX]` | SELinux のコンテキスト (対応しない。GNU の SELinux が無効な環境と同じく、`--preserve-context`・`--context=CTX` は警告して無視し、`-Z` は黙って無視する) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

## 処理

GNU の install.c の `main`・`install_file_in_file`・`install_file_in_dir`・`need_copy`・
`change_attributes`・`change_timestamps`・`strip`・`get_ids` を、処理の順序とエラーメッセージを
含めて移植している。主な点:

- **引数の検査の順序**: `-d` と `-s`・`-t` の組み合わせ、`--backup` の値、オペランドの数、`-T`・`-t`・
  最後のオペランドがディレクトリか (`target 'X': Not a directory`・`failed to access 'X'`)、`-m` の値
  (`invalid mode`)、`--strip-program` だけの警告、`-C` と `-p`・`-s` の組み合わせ、`-C` と特殊なビットの
  警告、`-o`・`-g` の名前 (`invalid user`・`invalid group`) の順に調べる (GNU と同じ)。
- **モード**: `-m` は gnulib の `mode_compile`・`mode_adjust` と同じ ([`fsh_common::modechange`])。
  ファイルは `mode_adjust (0, false, 0, ...)`、ディレクトリは `mode_adjust (0, true, 0, ...)` で、
  ディレクトリでは指定しなかった set-user-ID・set-group-ID を保つ。GNU と同じく最初に `umask (0)` する。
- **所有者・グループ**: 名前で引けなければ数値として読む (gnulib の `xstrtoumax` の基数 0。`0x10`・
  `010` も受け付け、`4294967295` (`(uid_t) -1`) は「変えない」になる)。`chown` してから `chmod` する。
- **-C**: GNU の `need_copy` と同じ判定 (どちらかが通常のファイルでない、特殊なビットがある、大きさ・
  モード・所有者 (指定が無ければ実ユーザー ID)・グループが違う、内容が違う、ならコピーする)。
- **-s**: `strip_program` を子プロセスで実行する (`PATH` を探す)。`-` で始まる名前には `./` を付ける。
  失敗したら作ったファイルを削除して `strip process terminated abnormally` (実行できなければその前に
  `cannot run 'X': ...`)。
- **-p**: 通常のファイルは cp のライブラリが時刻をコピーし、strip した場合と通常のファイル以外
  (`/dev/null` 等) は後から `utimensat` で設定する (GNU と同じ)。
- **-d**: gnulib の `make_dir_parents` (`preserve_existing` は偽) と同じく、既存のディレクトリにも
  モード (と `-o`・`-g`) を設定する。`-o`・`-g` があれば最初はグループ・その他の権限を外して作り、
  特殊なビットを付ける場合は最初はグループ・その他の書き込みを外して作る。エラーメッセージの名前の引用
  (`quote`) と、途中のディレクトリで失敗したときにそこまでの名前を表示する点も GNU と同じ。
- **-d・-D のディレクトリの辿り方 (Unix)**: GNU は途中のディレクトリへ `chdir` しながら作る (gnulib の
  `savewd`・`mkancesdirs`)。ここでは作業ディレクトリを変えず、要素ごとに `mkdirat (親, 要素)` してから
  `openat (親, 要素, O_RDONLY | O_DIRECTORY | O_NOCTTY | O_NONBLOCK)` で開き、次の要素はその記述子からの
  相対名で扱う。この実行で作った要素は `O_NOFOLLOW` で開く (GNU の `SAVEWD_CHDIR_NOFOLLOW`) ので、作った
  直後にシンボリックリンクへ差し替えられても辿らずに失敗し (`ELOOP`・`ENOTDIR`)、リンクの先には作らない。
  `-d` の最後の要素も同じく開いた記述子で `fstat`・`fchown`・`fchmod` する (GNU と同じ)。既存の
  ディレクトリ (シンボリックリンクを含む) は GNU と同じく辿る。`chdir` と同じく、入るディレクトリの検索の
  権限 (`faccessat (X_OK, AT_EACCESS)`) も確かめる。
- **-D**: 途中のディレクトリを `rwxr-xr-x` で作り (`-v` では `install: creating directory 'X'`)、
  `-t` のディレクトリが無ければ最初のファイルの前に作る (最初のファイルで失敗したら、以降のファイルは
  黙って失敗とする。GNU と同じ)。
- **コピー**: 既存の作る先は開く前に削除する (`-v` では `removed 'X'`)。ディレクトリは
  `omitting directory 'X'`。バックアップ・`--debug`・同じファイルの検査・作ったばかりのファイルの
  上書きの検査は cp のライブラリのもの (GNU の copy.c と同じ)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 内容のコピーは cp のライブラリ (`copy_file_range`・`FICLONE`。GNU と同じ)。
- `-C` の内容の比較は 64 KiB ずつ読む (GNU は 4 KiB)。
- `-d`・`-D` の途中のディレクトリは、最後の途中のディレクトリまでを一度に開ける (ディレクトリで検索の
  権限がある) なら、1 つずつ作る手順を省く (途中はすべて既存なので、GNU の手順でもすべて `EEXIST` になり、
  既存のディレクトリはシンボリックリンクを辿って入り、何も表示しない。結果は同じ)。そうでなければ GNU と
  同じ手順で 1 つずつ作る。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。ext4。他の作業と並行しているため
ばらつきが大きい)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `install big out` (512 MiB の乱数、20 回。各回の前に `out` を消して `sync`) | 147.4 ms ± 9.9 | 150.9 ms ± 8.5 |
| `install -C big same` (512 MiB の同じ内容のファイルとの比較、10 回) | 181.0 ms ± 1.9 | 166.4 ms ± 9.8 |
| `install -t dst src/*` (1000 個の小さなファイル、40 回) | 187.3 ms ± 17.0 | 183.3 ms ± 40.5 |
| `install -d dirs/a/b/1 ... dirs/a/b/300` (40 回) | 7.1 ms ± 1.4 | 7.1 ms ± 1.4 |
| `install small out2` (起動時間、300 回) | 1.6 ms ± 0.3 | 1.5 ms ± 0.3 |

どれも時間のほとんどはカーネルの中 (システム時間) で、差はばらつきの範囲内。システムコールの回数は
1000 個のファイルで GNU の 16 回/ファイルに対して 15 回/ファイル、`-d` で GNU の約 11 回/ディレクトリ
(途中のディレクトリごとの `mkdir`・`open`・`fchdir`・`close`) に対して約 7 回/ディレクトリ。

## GNU との差異

- **作業ディレクトリ (Unix)**: GNU の `-d`・`-D` は途中のディレクトリへ `chdir` するが、ここでは
  記述子で辿る (上の「処理」を参照)。作られるもの・エラーメッセージ・終了コードは同じ。開くのが `EACCES`
  で失敗するディレクトリ (読み取りの権限が無い) は、GNU は `chdir` するが、ここでは検索だけのために開く
  (Linux の `O_PATH`・macOS の `O_SEARCH`。macOS 13 未満で `O_SEARCH` が `EINVAL` なら `O_RDONLY`)。
  `-d` の最後の要素がそのようなディレクトリなら、Linux では `O_PATH` で開いた記述子で `fstat`・
  `fchownat (AT_EMPTY_PATH)`・`fchmodat2 (AT_EMPTY_PATH)` (使えなければ `/proc/self/fd/N` の `chmod`) する
  (GNU は名前で設定するので、すり替えの競合が残る)。Linux 以外では、この経路は GNU と同じく名前
  (親の記述子からの相対名) で設定する (作った要素ならシンボリックリンクを辿らない)。作業ディレクトリが
  読めない場合の GNU の子プロセスでの処理も無い (必要ない)。`-D` で途中を作った後のコピーは GNU と同じく
  名前全体で行う。
- **Windows の -d・-D**: 記述子からの相対名の操作が無いため、先頭からの名前で作る (名前全体が
  `MAX_PATH` を超えると失敗しうる)。ドライブ名 (`C:`。gnulib の `FILE_SYSTEM_PREFIX_LEN`) と UNC の
  `\\server\share`、デバイスパスの `\\?\C:`・`\\.\C:`・`\\?\UNC\server\share` は、途中のディレクトリとして
  作らずに飛ばす (gnulib はドライブ名だけを飛ばす)。区切りが重ならない通常の形では mkdir と同じ
  (区切りが重なる形の扱いは mkdir と違う)。
- **モードの設定**: GNU の `change_attributes` は `chmodat` (シンボリックリンクを辿る) だが、
  ここではシンボリックリンクを辿らない `lchmodat` を使う。作る先はこの時点で常に通常のファイルなので
  結果は同じ。
- **-C の作る先の読み取り**: GNU は作る先のディレクトリの記述子からの相対名で開くが、ここでは名前全体で
  開く。
- **strip の実行**: GNU は `fork` した子で `execlp` し、失敗したら子が `cannot run` を表示して終わる。
  ここでは `std::process::Command` で起動し、起動に失敗したら親が同じメッセージを表示する (表示と
  終了コードは同じ)。シバンの無い実行ファイルは、glibc の `execvp` と同じく `/bin/sh` で実行し直す
  (`Command` は `posix_spawnp` を使うことがあり、その場合は `ENOEXEC` で失敗するため)。`-s` では GNU と
  同じく `SIGCHLD` を既定の動作に戻す。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージ・`creating directory` の先頭は常に `install:` (GNU は起動時のパス
  `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`install (fast-shell) <バージョン>`)。メッセージの翻訳には
  対応しない。
- **SELinux**: 対応しない (SELinux が無効な環境の GNU と同じ動作。`setdefaultfilecon` も行わない)。
- **cp のライブラリ由来の差異**: [cp の README](../cp/README.md#gnu-との差異) を参照 (macOS・Windows の
  コピーの方法、`-v` の出力先が閉じられた場合の SIGPIPE など)。
- **Windows**: 近似で動かす。所有者・グループは数値だけを受け付けて何もしない (名前は
  `invalid user`)、モードは読み取り専用の属性だけを扱う、`-C` の所有者の比較は UID・GID を 0 とみなす。

## 最初の PR に入れたもの・残したもの

- 入れたもの: 上の全オプション、`-d`・`-D` のディレクトリの作成とモード・所有者の設定、`-C`、strip、
  バックアップ (cp のライブラリ)、GNU と同じエラーメッセージと検査の順序。
- 残したもの: SELinux。
