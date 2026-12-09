# rm

ファイルやディレクトリを削除する。GNU coreutils 9.4 の `rm` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-f`, `--force` | 存在しないファイルを無視し、問い合わせない |
| `-i` | 削除のたびに問い合わせる |
| `-I` | 3 個より多いファイルを削除するとき、または再帰で削除するとき、最初に一度だけ問い合わせる |
| `--interactive[=WHEN]` | `never` (`no`・`none`)・`once` (`-I`)・`always` (`yes`。`-i`)。省略すると `always` |
| `--one-file-system` | 再帰で削除するとき、コマンドラインのファイルと別のファイルシステムのディレクトリを飛ばす |
| `--no-preserve-root` | `/` を特別に扱わない (省略形は受け付けない) |
| `--preserve-root[=all]` | `/` を削除しない (既定)。`all` ならコマンドラインのディレクトリが親と別のデバイスなら飛ばす |
| `-r`, `-R`, `--recursive` | ディレクトリとその中身を再帰的に削除する |
| `-d`, `--dir` | 空のディレクトリを削除する |
| `-v`, `--verbose` | 削除したファイルごとに `removed 'F'`・`removed directory 'D'` を標準出力に表示する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- GNU と同じく、試験用の隠しオプション `---presume-input-tty` (標準入力が端末であるとみなす) も受け付ける。
- オプションは GNU の `getopt_long` と同じく先頭から順に処理する。`-f`・`-i`・`-I`・`--interactive` は
  後のものが優先する (`-fi` は問い合わせ、`-if` は問い合わせない。`--interactive=never` は `-f` の
  「存在しないファイルを無視する」を取り消さない)。`POSIXLY_CORRECT` なら最初のオペランド以降は
  すべてオペランド。
- オペランドが無ければ `missing operand` で終了コード 1 (`-f` が有効なら何もせず成功)。
- 不正なオプションでは、GNU と同じく `-` で始まる名前の引数のうち存在する最初のものについて
  `Try 'rm ./-foo' to remove the file '-foo'.` を `Try 'rm --help' ...` の前に表示する。
- `--no-preserve-root` の省略形は `you may not abbreviate the --no-preserve-root option`、
  `--preserve-root=X` (`all` 以外) は `unrecognized --preserve-root argument: 'X'` で終了コード 1。
  `--interactive=X` の不正な値は gnulib の `XARGMATCH` と同じメッセージ。

### 削除の処理

GNU の remove.c (`rm_fts`・`prompt`・`excise`) と同じ判定・順序・メッセージにする。走査は共通の
[`fsh_common::fts`](../fsh-common/src/fts/mod.rs) で、GNU と同じく `FTS_PHYSICAL | FTS_NOSTAT` と
post-order で行う (`--one-file-system` なら `FTS_XDEV`)。

- シンボリックリンクは辿らず、リンク自体を削除する (`rm -r link` はリンクだけ消す。`rm -r link/` は
  GNU と同じく参照先の中身を消してから `link/` の削除で `Not a directory` になる)。
- ファイルはディレクトリの記述子からの相対名で `unlinkat`、ディレクトリは中身を消した後の
  post-order の訪問 (読めなかったディレクトリでも) で `unlinkat (AT_REMOVEDIR)` する。
  中のファイルは `d_type` でディレクトリでないとわかれば `stat` しない (GNU の `FTS_NOSTAT`)。
- `-r` も `-d` も無いディレクトリは `cannot remove 'D': Is a directory`、`-d` で空でなければ
  `Directory not empty`。
- コマンドラインの名前の最後の要素が `.`・`..` なら `refusing to remove '.' or '..' directory: skipping 'X'`。
- `-r` で `--preserve-root` (既定) なら、`/` と同じデバイス・i-node 番号のディレクトリを
  `it is dangerous to operate recursively on '/'` (別名なら `... on 'X' (same as '/')`) と
  `use --no-preserve-root to override this failsafe` を表示して飛ばす。`--preserve-root=all` なら、
  `X/..` を `lstat` して別のデバイスのディレクトリを `skipping 'X', since it's on a different device` と
  `and --preserve-root=all is in effect` で飛ばす (`lstat` できなければ `failed to stat 'X/..': skipping 'X'`)。
- `--one-file-system` では別のデバイスのディレクトリの中へ進まず、`skipping 'D', since it's on a
  different device` を表示する。
- 中のファイル (やディレクトリ) を削除できなかった、またはディレクトリの中へ進むのを断られた場合は、
  その祖先のディレクトリを問い合わせずに残す (GNU の `mark_ancestor_dirs`)。ファイルの削除を断った
  だけなら、GNU と同じく親のディレクトリの削除は問い合わせ、空でないので失敗する。
- 読めないディレクトリは中身を消せないまま `unlinkat (AT_REMOVEDIR)` を試み、空でない等で失敗すれば
  走査のエラー (`Permission denied` など) を表示する。
- `-f` では、削除が `ENOENT`・`ENOTDIR`・`EINVAL`・`EILSEQ` で失敗したものを無視する。
- 終了コードは、1 つでも削除に失敗すれば 1。問い合わせで断ったことは失敗にならない。

### 問い合わせ

- `-i`・`--interactive=always` では、すべてのファイルについて標準エラーに
  `rm: remove regular empty file 'F'? ` のように問い合わせる。ファイルの種類は gnulib の `file_type` と
  同じ表記 (`regular file`・`regular empty file`・`directory`・`symbolic link`・`fifo`・`socket`・
  `character special file`・`block special file` など)。書き込み禁止なら `remove write-protected ...`。
  空でないディレクトリは中へ進む前に `descend into directory 'D'? `
  (書き込み禁止なら `descend into write-protected directory`)、中身を消した後に
  `remove directory 'D'? ` と問い合わせる。空のディレクトリは `remove directory` だけを問い合わせ、
  認められたらそのまま削除する。`-d` で空の読めないディレクトリは
  `attempt removal of inaccessible directory 'D'? `。
- `-i` が無くても、標準入力が端末 (か `---presume-input-tty`) で `-f` でなければ、書き込み禁止の
  ファイル (シンボリックリンクを除く) だけ問い合わせる。書き込み禁止の判定は GNU と同じく
  `faccessat (W_OK, AT_EACCESS)` で、実効ユーザーが root なら常に書き込めるとみなす。
- `-I`・`--interactive=once` は、`-r` か 4 個以上のファイルのとき、処理の前に
  `rm: remove N arguments? ` (`-r` なら `... recursively? `。1 個なら `argument`) と一度だけ問い合わせ、
  断られたら何もせず成功する。
- 応答は標準入力から 1 行読み、末尾の改行を除いてロケールの肯定の応答に一致するか (`rpmatch`。C や
  C.UTF-8 では `^[yY]`) で判定する (gnulib の `yesno`)。読めなければ (EOF・読み込みエラー) 否定。
  Unix では環境変数のロケール (`newlocale`) で libc の `rpmatch` を呼ぶ。
- 標準入力は GNU の stdio と同じく 4096 バイトずつ読み、終了時に読み込んだが使わなかった分だけ位置を
  戻す (シーク可能な場合。GNU の `close_stdin`)。読み込みエラーが起きていれば終了時に
  `rm: error closing file` (起動時に閉じていた標準入力なら `error closing file: Bad file descriptor`) を
  表示して終了コード 1。

### 出力

- `-v` の出力は 64 KiB のバッファに溜めて書き出し、エラーメッセージを表示する前に書き出す (GNU の
  `error` と同じ順序)。標準出力が端末なら行ごとに書き出す。問い合わせは標準エラーに書き、標準出力は
  書き出さない (GNU と同じ)。
- 書き込みに失敗しても削除は続け、最後に `rm: write error: 理由` で終了コード 1 (原因の付け方は
  rmdir と同じ)。`-v` が無ければ標準出力を使わない。
- ファイル名はシェルに貼り付けられる形で引用する (GNU の `quoteaf`)。UTF-8 のロケールなら UTF-8 の
  文字をそのまま、C ロケールならエスケープする (`''$'\303\251'`)。

## ライブラリ (mv から使う)

削除の処理 (GNU の remove.c) はこのクレートのライブラリとして公開し、mv (別のファイルシステムへの
移動で、コピーした元を消す) から使う。rm のコマンドの部分は `rm::run`。

- `rm::remove_for_move(prog, files, utf8, sink)`: GNU の mv.c の `rm_option_init` の設定 (再帰的に削除し、
  空のディレクトリも消し、問い合わせない。`--preserve-root` は有効で `all` ではない) で `files` を削除する。
  エラーメッセージの先頭は `prog`。`/` の属性を得られなければ `Err` を返す (GNU は
  `failed to get attributes of '/'` で終了する)。
- `rm::Sink`: `-v` の表示 (`removed 'X'`・`removed directory 'X'`) とエラーメッセージの出力先。mv は
  コピーの表示 (`copied 'A' -> 'B'`) と同じバッファに書いて順序を保つ。rm 自身は `rm::StdoutSink`。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- 走査は fts の汎用の処理 (項目ごとの構造体の確保など) を使わない `fsh_common::fts` で行う。
  システムコールは GNU と同じか少ない (GNU の fts はディレクトリごとに `fcntl` で記述子を複製する)。
- `-f` や、標準入力が端末でない (問い合わせが起きない) 場合は、項目ごとに `unlinkat` しか呼ばない。
  端末かどうかや root かどうかは、必要になったときに 1 度だけ調べる。

### 計測結果

hyperfine (毎回 `--prepare` で木を作り直す。ext4 上) による GNU coreutils 9.4 との比較
(Linux x86-64、4 コアの VM。他の作業と並行しているためばらつきが大きい)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `rm -rf t` (1 つのディレクトリに空のファイル 10 万個、10 回) | 529.3 ms ± 38.5 (user 69.7 ms) | 464.6 ms ± 32.4 (user 18.8 ms) |
| `rm -r t` (100 ディレクトリ × 1000 ファイル、20 回) | 665.9 ms ± 196.8 (user 18.6 ms) | 478.4 ms ± 40.6 (user 10.9 ms) |
| `rm -rf t` (3000 階層、各階層にファイル 1 個、30 回) | 299.1 ms ± 72.3 | 285.1 ms ± 21.5 |
| `rm -- *` (引数 2 万個、シェルの展開を含む、15 回) | 90.1 ms ± 7.1 | 95.4 ms ± 14.8 |
| `rm -f nonexistent` (起動時間、1000 回) | 1.1 ms ± 0.3 | 1.2 ms ± 0.3 |

実行時間のほとんどはカーネルの `unlinkat` (システム時間) で、システムコールの数は GNU と同じか少ない
(10 万ファイルの木で `unlinkat` 100101 回・`getdents64` 202 回は同じ、`fcntl`・`brk` が少ない)。
ユーザー時間は GNU の 1/2〜1/4 (fts の項目ごとの確保が無い) だが、全体ではばらつきの範囲内の差が多い。
2 万個の引数・起動時間は差が無い (ばらつきの範囲内)。

## GNU との差異

- **プログラム名**: エラーメッセージ・問い合わせ・`Try 'rm ./-foo' ...` の先頭は常に `rm` (GNU は起動時の
  パス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`rm (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない
  (問い合わせの応答の判定だけロケールに従う)。
- **走査の失敗の後の項目**: ディレクトリの読み込みが途中で失敗した場合 (`traversal failed`) や輪を
  見つけた場合、GNU の `fts_skip_tree` は続く 1 項目を処理せずに読み捨ててしまうが、ここでは捨てない。
  輪の検出の時期は `fsh_common::fts` の説明を参照。
- **SIGPIPE**: `-v` の出力先のパイプが閉じられた場合、シグナルで終了せず静かに続ける (終了コードは
  削除の結果だけで決まる)。
- **標準出力を複製できない場合**: `-v` で標準出力の記述子の複製が `EMFILE` などで失敗した場合
  (fast-shell だけで起きる)、`-v` の出力を捨てて削除を続け、最後に `write error: 理由` で終了コード 1。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **macOS**: Linux と同じ処理 (`unlinkat`・`faccessat (AT_EACCESS)`・`rpmatch`)。i-node 番号の順の並べ替え
  など走査の違いは `fsh_common::fts` を参照。
- **Windows**:
  - 走査は `std::fs` の名前で行い、デバイス・i-node 番号が無いため `--one-file-system` と
    `--preserve-root=all` の別デバイスの判定は行わない (`--preserve-root=all` の `X/..` の `stat` だけは
    行う)。
  - `--preserve-root` (既定) では、コマンドラインのディレクトリがドライブや共有のルートなら `/` と同じく
    `it is dangerous to operate recursively on 'X' (same as '/')` を表示して飛ばす (`rm -rf /`・`\`・
    `C:\`・`C:\..`・`\x\..` など)。ルートの判定は次のどちらかが真なら真 (安全側に倒す)。
    - 名前の上で、ルートから始まり、Win32 と同じく `..` を畳んだ後に通常の要素が残らない
      (`.` と空白だけの要素は `..` とみなす)。ネットワークドライブや `subst` のドライブのルート
      (`Z:\`) は正規化すると親を持つ名前になるため、こちらで守る。
    - `std::fs::canonicalize` で正規化した名前に親が無い (ドライブ・UNC の共有のルート)。
  - **注意**: 走査は名前で行うため、走査中にディレクトリがジャンクションやシンボリックリンクへ
    すり替えられると、その参照先の中を削除しうる (Unix の記述子からの相対名での処理のような防御が無い)。
  - 書き込み禁止の判定は、ディレクトリ以外のファイルの読み込み専用の属性で行う (ディレクトリの
    読み込み専用の属性は中身の作成・削除を妨げないため、書き込み禁止とみなさない)。root に当たる
    判定は無い。
  - Windows は読み込み専用のファイル・ディレクトリを通常の方法では削除できないため、削除がアクセス
    拒否で失敗し、読み込み専用の属性が付いていれば、`FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE` を
    付けた `SetFileInformationByHandle (FileDispositionInfoEx)` で削除し直す (Unix と同じく、ファイルの
    権限によらず削除できるようにする)。属性は変えないので、残ったハードリンクの属性は変わらない。
    ハンドルは `FILE_FLAG_OPEN_REPARSE_POINT` で開き、シンボリックリンクの参照先には触れない
    (Windows 10 1809 より前など、この方法に対応しない環境では失敗のまま `Access is denied.` になる)。
  - ディレクトリへのシンボリックリンクとジャンクションは、リンク自体を `RemoveDirectoryW` で削除する
    (参照先には触れない)。
  - エラーコードは近い `errno` に対応させる: `ERROR_FILE_NOT_FOUND`・`ERROR_PATH_NOT_FOUND`・
    `ERROR_INVALID_NAME`・`ERROR_DIRECTORY` を「存在しない」(`-f` で無視する) とみなし、
    `ERROR_DIR_NOT_EMPTY` を `ENOTEMPTY`、`ERROR_ACCESS_DENIED` を `EACCES` とみなす。エラーの理由は
    Windows のメッセージになる。
  - 問い合わせの応答は C ロケールの判定 (`y`・`Y` で始まる) で行う。
  - 名前の区切りとして `/` と `\` を見て、ドライブの接頭辞 (`C:`) を飛ばす (gnulib の DOS 系の
    `ISSLASH`・`FILE_SYSTEM_PREFIX_LEN` と同じ)。`..\`・`.\`・`d\..`・`C:..` も `.`・`..` として拒否する。
    GNU と違い、ドライブの作業ディレクトリを指す `C:` (接頭辞だけ) と、最後の要素が `.` と空白だけで
    できている名前 (`...`・`. `・`.. `。Win32 は最後の要素の末尾の `.`・空白を取り除くため、作業
    ディレクトリや親を指しうる) も `.`・`..` と同じく拒否する。
  - 読み込み専用の属性を無視した削除がアクセス拒否以外で失敗した場合は、そのエラーを表示する。
