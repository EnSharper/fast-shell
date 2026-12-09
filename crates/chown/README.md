# chown

ファイルの所有者とグループを変える。GNU coreutils 9.4 の `chown` と互換。

本体はこのクレートのライブラリ (`chown::run`。GNU の `chown-core.c` に当たる) にあり、
[chgrp](../chgrp/README.md) と共有する。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-c`, `--changes` | 変更したファイルだけ表示する |
| `-f`, `--silent`, `--quiet` | ほとんどのエラーメッセージを表示しない (終了コードは変わらない) |
| `-v`, `--verbose` | 処理したすべてのファイルについて表示する |
| `--dereference` | シンボリックリンクの参照先を変える (`-R` が無いときの既定) |
| `-h`, `--no-dereference` | シンボリックリンク自体を変える |
| `--from=CURRENT_OWNER:CURRENT_GROUP` | 現在の所有者・グループが一致するファイルだけ変える (どちらかを省けば条件にしない) |
| `--no-preserve-root` | `/` を特別に扱わない (既定) |
| `--preserve-root` | `-R` で `/` を処理しようとしたら止める |
| `--reference=RFILE` | `RFILE` の所有者とグループにする (`RFILE` がシンボリックリンクなら辿る) |
| `-R`, `--recursive` | ディレクトリの中も再帰的に変える |
| `-H` / `-L` / `-P` | `-R` の走査で、コマンドラインのシンボリックリンクだけ辿る / すべて辿る / 辿らない (既定)。最後の指定が有効で、`-R` が無ければ無視する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

### 所有者の指定 (gnulib の `parse_user_spec`)

- `OWNER`・`OWNER:GROUP`・`OWNER:` (ログイングループ)・`:GROUP`・`:` (何も変えない)・空 (何も変えない)。
- `:` が無く、全体が所有者の名前でなければ、`.` を区切りとして解釈し直す (`root.staff`)。成功すれば
  `chown: warning: '.' should be ':': 'root.staff'` を表示して続ける。
- 名前は先に `getpwnam`・`getgrnam` で引き、見つからなければ 10 進数として解釈する (先頭の空白と
  `+` を許す。`+` で始まる値は名前を引かない)。`4294967295` (`(uid_t) -1`) は受け付けない。
- `OWNER:` で `OWNER` が数字 (名前が無い) なら `invalid spec`。そのほかは `invalid user`・`invalid group`。
  いずれも `chown: invalid user: 'X'` を表示して終了コード 1 (`Try ...` は付けない)。
- `--from` の値はオプションを読んだ時点で解釈する (GNU と同じく、後ろの不正なオプションより先に
  エラーになる)。

### 処理と表示

GNU の `change_file_owner` と同じ手順で処理する。

- `-R` が無ければ既定でシンボリックリンクの参照先を変える (`fchownat (..., 0)`)。`-h` ならリンク自体
  (`fchownat (..., AT_SYMLINK_NOFOLLOW)`)。`-R` では `-H`・`-L` を付けない限り `--dereference` を指定できず
  (`-R --dereference requires either -H or -L`)、リンク自体を変える。
- `-R` ではディレクトリの所有者を**中を処理した後に**変える (fts の post-order の訪問。GNU と同じ)。
  読めなかったディレクトリ (`cannot read directory`) と途中で読み込みに失敗したディレクトリは変えない。
- `stat` は必要なときだけ行う: `--from`・`-c`・`-v`・参照先を変える場合のどれでもなければ、木の中の
  ディレクトリ以外のファイルは `stat` せずに `fchownat` する (GNU の `FTS_NOSTAT`)。
- 参照先を変える場合、シンボリックリンクは参照先を `stat` し直す。辿れなければ
  `cannot dereference 'L': 理由`。
- `--from` で参照先を変える場合、通常のファイルとディレクトリは開いて (`O_RDONLY`、通常のファイルで
  `EACCES` なら `O_WRONLY`) `fstat` し、`stat` したものと同じファイルなら `fchown` する
  (GNU の `restricted_chown`。`stat` と `chown` の間のすり替えで別のファイルを変えない)。開けなければ
  (`EACCES`) 通常の `fchownat` にする。
- コマンドラインのファイルを `stat` できなければ 1 度だけ `stat` し直してから `cannot access` にする
  (GNU の `FTS_AGAIN`)。
- `-c`・`-v` の表示は GNU と同じ: `changed ownership of 'F' from OLD to NEW`、
  `ownership of 'F' retained as OLD`、`failed to change ownership of 'F' from OLD to NEW`
  (元の所有者が不明なら `failed to change ownership of 'F' to NEW`)、何も変えない指定では
  `ownership of 'F' retained`・`failed to change ownership of 'F'`。グループだけを数字で指定すると
  `changed group of 'F' from OLD to NEW` の形になる。新しい側は指定した名前 (数字で指定したら 10 進数)、
  元の側は `getpwuid`・`getgrgid` の名前 (無ければ 10 進数)。GNU と同じく、数字の所有者と名前のグループを
  指定すると (`0:staff`) 新しい側は `:staff` になる。
- 失敗は `changing ownership of 'F': 理由` (所有者を変えない指定では `changing group of`)。
- `--preserve-root` では、`/` と同じデバイス・i-node 番号のディレクトリを
  `it is dangerous to operate recursively on '/'` (別名なら `... on 'X' (same as '/')`) と
  `use --no-preserve-root to override this failsafe` を表示して飛ばす (`-L` で見つけた `/` への
  シンボリックリンクも)。
- `-P`・(`-H` のコマンドライン以外の) 走査で祖先と同じディレクトリ (バインドマウントの輪) を見つけたら
  `WARNING: Circular directory structure.` を表示して中へ進まない。`-L` の輪 (祖先へのシンボリック
  リンク) は警告せずに、そのディレクトリの所有者だけ変える。
- ファイル名はシェルに貼り付けられる形で引用する (GNU の `quoteaf`・`quotef`)。

走査は共通の [`fsh_common::fts`](../fsh-common/src/fts/mod.rs) (chmod・rm・du などと共用) で行う。
中のファイルはディレクトリの記述子からの相対名で処理し、サブディレクトリは `O_NOFOLLOW` で開く。
深い木・巨大なディレクトリの扱いは [chmod の README](../chmod/README.md) の「シンボリックリンクと走査」を参照。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- 走査は fts の汎用の処理を使わず、ディレクトリの記述子からの相対名で処理する。システムコールは GNU と
  同じ (`chown -R` はファイルごとに `fchownat` 1 回) か少ない。実行時間のほとんどはカーネルの処理で、
  GNU と同程度になる。
- `-v`・`-c` の元の所有者・グループの名前は、ID ごとに 1 度だけ引いて覚えておく (GNU はファイルごとに
  `getpwuid`・`getgrgid` で `/etc/passwd`・`/etc/group` を読み直す)。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM、ext4、root で実行。
同じ所有者への変更なので、毎回同じ処理になる)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `chown -R 0:0 t` (100 ディレクトリ × 1000 ファイル) | 194.0 ms ± 26.7 | 200.0 ms ± 16.9 |
| `chown -Rv 0:0 t > /dev/null` (同上) | 629.3 ms ± 63.5 | 247.4 ms ± 11.4 |
| `chown -R --from=0:0 0:0 t` (同上) | 206.9 ms ± 16.2 | 211.6 ms ± 4.5 |
| `chgrp -RH 0 t` (同上) | 218.3 ms ± 3.2 | 224.2 ms ± 20.3 |
| `xargs -a list chown 0:0` (10000 ファイル) | 19.3 ms ± 4.2 | 15.7 ms ± 2.5 |
| `xargs -a list chown -v root:root > /dev/null` (10000 ファイル) | 56.8 ms ± 4.2 | 19.6 ms ± 4.2 |
| `xargs -a list chown --from=root root:root` (10000 ファイル) | 27.2 ms ± 8.0 | 22.8 ms ± 4.9 |
| `chown 0:0 one` (`-N`、3000 回) | 1.4 ms ± 1.1 | 1.3 ms ± 0.4 |
| `chgrp -v root one` (`-N`、3000 回) | 2.2 ms ± 1.6 | 1.6 ms ± 0.8 |

`-R` はほとんどがシステム時間 (`fchownat`) で、差はばらつきの範囲内 (ほかの作業と同時に計測したため
ばらつきが大きい)。`-v` は名前を覚えておくぶん大きく速い。起動時間もばらつきの範囲内
(最小値は `chown 0:0 one` で GNU 0.9 ms、fast-shell 1.0 ms)。

## GNU との差異

- **辿れないシンボリックリンクの `-v` の表示**: 参照先を変える場合にシンボリックリンクを辿れなかった
  (`cannot dereference`) とき、元の所有者が不明なときの形 `failed to change ownership of 'L' to NEW`
  (chgrp は `failed to change group of 'L' to NEW`) で表示する。GNU 9.4 は初期化していない `struct stat`
  (直前に辿れたリンクの参照先の値か、不定の値) を `from OLD` に表示する。
- **Windows**: POSIX の所有者 (UID・GID) とユーザー・グループのデータベースが無いため、GNU を MinGW で
  ビルドした場合 (gnulib の `chown` の代わりの関数が常に `ENOSYS` で失敗する) と同じく所有者を変えられない。
  - 名前は引けない (数字だけ受け付ける。名前は `invalid user`・`invalid group`)。`stat` の所有者・
    グループは常に 0 で、表示も数字。そのため `--from=0` (`--from=:0` 等) はすべてのファイルに一致し、
    0 以外の `--from` はどのファイルにも一致しない。
  - 所有者かグループを変える指定では、ファイルごとに
    `changing ownership of 'F': This function is not supported on this system.`
    (`ERROR_CALL_NOT_IMPLEMENTED`) で失敗する。何も変えない指定 (`chown : F`・`chgrp '' F`) は成功する
    (MinGW の GNU はこれも失敗する)。
  - 走査の扱いは [chmod の README](../chmod/README.md) の Windows の項と同じ (シンボリックリンクと
    ジャンクションは `-L` でしか辿らず、`--preserve-root` の判定は行わない)。
- **macOS**: `fchownat` で同じ処理を行う (`AT_SYMLINK_NOFOLLOW` でシンボリックリンク自体も変えられる)。
  名前はシステムの `getpwnam`・`getgrnam` 等で引く。
- **輪の検出**: GNU の fts は輪を遅れて検出する (`cycle_check`) ため、警告するディレクトリが fast-shell
  (祖先と同じディレクトリに入る時点で検出する) と異なることがある。
- **出力の順序**: GNU と同じく、エラーメッセージを表示する前に溜めた `-c`・`-v` の出力を書き出す。
  バッファの大きさが異なるため、標準出力と標準エラーを同じ所へ向けたときの途中の混ざり方は異なりうる
  (最終的な内容は同じ)。
- **ロケール**: インストールされていない UTF-8 のロケール名 (`LC_ALL=en_US.UTF-8` 等) でも UTF-8 として
  引用符 (`‘…’`) と非 ASCII のファイル名の表示を選ぶ (GNU は `setlocale` に失敗して C になる)。
- **SIGPIPE**: `-c`・`-v` の出力先のパイプが閉じられた場合、シグナルで終了せず静かに処理を続ける
  (終了コードは所有者の変更の結果だけで決まる。GNU は SIGPIPE で途中で止まる)。
- **標準出力を複製できない場合**: `-c`・`-v` で標準出力の記述子の複製 (`dup`) が `EMFILE` などで
  失敗した場合 (fast-shell だけで起きる)、表示を捨てて処理を続け、最後に `write error: 理由` で
  終了コード 1。
- **`-L` の深い木 (Unix)**: `PATH_MAX` を超える名前のファイルも記述子からの相対名で処理する。GNU の fts は
  `-L` (`FTS_LOGICAL`) では `FTS_NOCHDIR` になり名前全体で `stat` するため、`cannot access '...': File name too long`
  (終了コード 1) になってその項目とその下を変えない (chgrp も同じ)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `chown:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面の末尾とバージョンの表示は独自 (`chown (fast-shell) <バージョン>`)。
  メッセージの翻訳には対応しない。
