# chcon

ファイルの SELinux のセキュリティコンテキストを変える。GNU coreutils 9.4 の `chcon` と互換。

本体と、[runcon](../runcon/README.md) と共有する SELinux の処理 (`chcon::selinux`。libselinux の代わり) は
このクレートのライブラリにある。libselinux はリンクせず、同じ処理をシステムコールで直接行う。

## 対応オプション

| オプション | 内容 |
|---|---|
| `CONTEXT` | コンテキスト全体 (`USER:ROLE:TYPE[:RANGE]`) を指定する (最初のオペランド) |
| `-u`, `--user=USER` / `-r`, `--role=ROLE` / `-t`, `--type=TYPE` / `-l`, `--range=RANGE` | 今のコンテキストの一部だけを変える (`CONTEXT` は取らない。同じ部分を 2 度指定すると最後が有効) |
| `--reference=RFILE` | `RFILE` のコンテキストにする (`RFILE` がシンボリックリンクなら辿る) |
| `--dereference` | シンボリックリンクの参照先を変える (`-R` が無いときの既定) |
| `-h`, `--no-dereference` | シンボリックリンク自体を変える |
| `--no-preserve-root` | `/` を特別に扱わない (既定) |
| `--preserve-root` | `-R` で `/` を処理しようとしたら止める |
| `-R`, `--recursive` | ディレクトリの中も再帰的に変える |
| `-v`, `--verbose` | 処理したファイルごとに `changing security context of 'F'` を表示する |
| `-H` / `-L` / `-P` | `-R` の走査で、コマンドラインのシンボリックリンクだけ辿る / すべて辿る / 辿らない (既定)。最後の指定が有効で、`-R` が無ければ無視する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

## 動作

GNU の `chcon.c` と libselinux 3.5 (Ubuntu 24.04 の GNU 9.4 がリンクしている版) の手順をそのまま移している。

### 引数の検査の順序

1. オプションの解釈 (不正なオプションは `Try 'chcon --help' ...` を付けて終了コード 1)。
2. `-R` の組み合わせ: `-R --dereference` は `-H` か `-L` が必要
   (`-R --dereference requires either -H or -L`)、`-R -H`・`-R -L` では `-h` を使えない (`-R -h requires -P`)。
3. オペランドの数 (`missing operand`・`missing operand after 'X'`)。
4. `--reference` のファイルのコンテキストを読む (失敗したら `failed to get security context of 'RFILE': 理由`)。
   `CONTEXT` は SELinux が有効なときだけ selinuxfs の `context` に書いて確かめる (`invalid context: 'X': 理由`)。
5. `--reference` と `-u` 等の同時の指定 (`conflicting security context specifiers given`。4 より後)。

### ファイルごとの処理

- コンテキストは拡張属性 `security.selinux` に読み書きする (`getxattr`・`lgetxattr`・`setxattr`・`lsetxattr`)。
  **SELinux が無効でも同じく読み書きする** (GNU と同じ。カーネルが許せば値は検査されずに保存される。
  root か、カーネルによってはファイルの所有者なら書ける)。書く値は末尾に NUL を付ける。
- 一部の指定 (`-u` 等) では今のコンテキストを読み、libselinux の `context_new` と同じく分けて (`:` が 2〜5 個で、
  最初の 3 つを `:` で区切り、残りを範囲とする。改行・タブ・復帰を含まず、空白は範囲にだけ含む)、
  user・range・role・type の順に置き換える。
  - コンテキストが付いていない (`ENODATA`) ファイルは `can't apply partial context to unlabeled file 'F'`。
    空の値は `Operation not supported` として扱う (`failed to get security context of 'F': ...`)。
  - 分けられなければ `failed to create security context: 'X': Invalid argument`。
  - 置き換える値が使えない文字 (範囲以外で `:`・空白、すべてで改行・タブ・復帰) を含めば
    `failed to set type security context component to 'X': Invalid argument` (すべての部分の誤りを表示する)。
  - 結果が今のコンテキストと同じなら書かない。
- 書き込みに失敗すれば `failed to change context of 'F' to 'CONTEXT': 理由`。書けないファイルシステム (`ENOTSUP`)
  でも今の値が同じなら成功とする (libselinux の `setfilecon_raw`)。
- エラーメッセージのファイル名は GNU と同じく fts の `fts_accpath` (木の中のファイルは名前だけ。`-L` ではコマンドラインからの名前)。
  `-v` の表示はコマンドラインからの名前。
- ディレクトリの記述子からの相対名は、gnulib の `getfileconat` 等と同じく `/proc/self/fd/N/NAME` で処理し、
  `ENOENT`・`ENOTDIR`・`EPERM`・`EACCES`・`ENOSYS`・`EOPNOTSUPP` で失敗したら作業ディレクトリを一時的に移して
  やり直す。`-L` では GNU と同じくコマンドラインからの名前で処理する。
  - 作業ディレクトリは gnulib の `save_cwd` と同じく保存する: `.` を開き (`O_PATH` で開くので読めない
    ディレクトリでもよい)、開けなければ名前 (`getcwd`) で覚える。どちらもできなければ
    `unable to record current working directory: 理由`、戻れなければ
    `failed to return to initial working directory: 理由` を表示し、GNU と同じくそこで処理を止めて終了コード 1
    (それまでの `-v` の出力は書き出す)。
- `-R` ではディレクトリのコンテキストを**中を処理した後に**変える (GNU と同じ post-order)。
  `--preserve-root` では `/` と同じディレクトリを `it is dangerous to operate recursively on '/'` と
  `use --no-preserve-root to override this failsafe` を表示して飛ばす。
- 走査は共通の [`fsh_common::fts`](../fsh-common/src/fts/mod.rs) (chown・chmod などと共用) で行い、
  `stat` は必要なときだけ行う (GNU の `FTS_NOSTAT`)。存在しないファイルは `cannot access 'F': ...`、
  読めないディレクトリは `cannot read directory 'D': ...`、`-P` の輪は `WARNING: Circular directory structure.`。

### SELinux の判定と mcstrans

- 有効かどうか (`CONTEXT` の検査をするか) は libselinux の初期化と同じく判定する: `/sys/fs/selinux`、`/selinux` の順に
  selinuxfs (`statfs` の `f_type` が `0xf97cff8c`) を探し、どちらでもなければ `/proc/filesystems` に selinuxfs がある
  ときだけ `/proc/mounts` から探す。最初に見つかった selinuxfs が読み取り専用でなく、`/etc/selinux/config` があれば有効。
  (id・ls の判定と同じ。`/proc/mounts` の探索だけはこちらで追加している)
- mcstrans (`/var/run/setrans/.setrans-unix` のソケットがあるとき) による表示用の形 (`s0-s0:c0.c1023` を
  `SystemLow-SystemHigh` にする等) と内部の形の変換も、libselinux と同じ手順 (同じ要求の形式。失敗したら変換しない) で行う。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- libselinux (と、それが読み込む libpcre2) をリンクしない。libselinux が起動時に行う初期化 (selinuxfs の探索、
  `/etc/selinux/config` の確認) は必要になったときだけ行う。
- 処理のシステムコールは GNU と同じ (ファイルごとに `getxattr`・`setxattr` を 1〜2 回) で、実行時間のほとんどは
  カーネルの処理なので GNU と同程度になる。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM、ext4、root で実行、SELinux は無効)。
`t` は 50 ディレクトリ × 200 ファイル (あらかじめ `u:r:t:s0` を付けたもの)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `chcon u:r:t:s0 f` (`-N`、2000 回) | 1.1 ms ± 0.1 | 1.2 ms ± 0.1 |
| `chcon -t t f` (`-N`、2000 回) | 1.1 ms ± 0.2 | 1.2 ms ± 0.2 |
| `chcon -R u:r:t:s0 t` | 15.1 ms ± 1.7 | 15.8 ms ± 1.9 |
| `chcon -R -t t t` | 18.6 ms ± 2.0 | 18.6 ms ± 1.8 |
| `chcon -RLv -u u t` | 16.0 ms ± 1.7 | 16.9 ms ± 1.6 |

起動時間・木の処理ともにばらつきの範囲内で同程度 (起動時間の最小値はどちらも 0.9〜1.0 ms)。

## GNU との差異

- **SELinux が有効な環境での動作は未確認**: 開発環境は SELinux が無効なため、有効な環境 (`CONTEXT` の検査、mcstrans の
  変換) は libselinux 3.5 のソースに従って実装しただけで、実際には確かめていない。
- **`-L` の深い木**: `PATH_MAX` を超える名前のファイルは記述子からの相対名で処理する (GNU は `ENAMETOOLONG` で失敗する)。
- **輪の検出**: GNU の fts は輪を遅れて検出する (`cycle_check`) ため、警告するディレクトリが異なることがある
  ([chown の README](../chown/README.md) と同じ)。
- **macOS・Windows**: GNU を libselinux 無しでビルドした場合と同じく SELinux は無効で、コンテキストの読み書きは
  `Operation not supported` で失敗する (`failed to get security context of 'F': Operation not supported`、
  `failed to change context of 'F' to 'X': Operation not supported`)。Windows の走査の扱いは
  [chmod の README](../chmod/README.md) の Windows の項と同じ。
- **出力の順序**: GNU と同じく、エラーメッセージを表示する前に溜めた `-v` の出力を書き出す。
- **ロケール**: インストールされていない UTF-8 のロケール名 (`LC_ALL=en_US.UTF-8` 等) でも UTF-8 として引用符 (`‘…’`)
  を選ぶ (GNU は `setlocale` に失敗して C になる)。
- **SIGPIPE**: `-v` の出力先のパイプが閉じられた場合、シグナルで終了せず静かに処理を続ける。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `chcon:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面の末尾とバージョンの表示は独自 (`chcon (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
