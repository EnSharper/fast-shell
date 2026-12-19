# mv

ファイルを移動する・名前を変える。GNU coreutils 9.4 の `mv` と互換。

GNU の `mv.c` の移植。名前の変更と、別のファイルシステムへの移動 (コピー) は cp のライブラリ
(`cp::copy::Copier` の `move_mode`。GNU の `copy.c`) で行い、コピーした元の削除は rm のライブラリ
(`rm::remove_for_move`。GNU の `remove.c`) で行う。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--backup[=CONTROL]`, `-b` | 既存の移動先のバックアップを作る (`none`/`off`・`simple`/`never`・`existing`/`nil`・`numbered`/`t`) |
| `-S`, `--suffix=SUFFIX` | 単純なバックアップの接尾辞 (既定は `~`) |
| `--debug` | コピーの方法を表示する (`-v` を含む) |
| `-f`, `--force` | 置き換える前に問い合わせない |
| `-i`, `--interactive` | 置き換える前に問い合わせる |
| `-n`, `--no-clobber` | 既存のファイルを置き換えない (`not replacing 'X'` を表示して終了コード 1) |
| `--no-copy` | 名前の変更に失敗したらコピーしない |
| `--strip-trailing-slashes` | 移動元の末尾の `/` を除く |
| `-t`, `--target-directory=DIRECTORY` | 移動先のディレクトリ |
| `-T`, `--no-target-directory` | 移動先を常に普通のファイルとして扱う |
| `--update[=UPDATE]`, `-u` | 置き換える既存のファイル (`all`・`none`・`older`。値を省けば `older`) |
| `-v`, `--verbose` | 移動したファイルを表示する |
| `-Z`, `--context` | SELinux のコンテキスト (SELinux には対応しないので、GNU の無効な環境と同じく無視する) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- `-f`・`-i`・`-n` は最後のものが有効 (`--update=none` は `-n` の後では値も照合されない)。
  `-n` と `--backup` は同時に指定できない。
- オペランドが 2 個なら、まず `renameat2 (RENAME_NOREPLACE)` で名前の変更を試し、失敗したら
  (作る先が既にある等) 最後のオペランドがディレクトリかを調べる (GNU と同じ順序。
  `--strip-trailing-slashes` の末尾の `/` は、この最初の試行の後で除く)。

## 処理

GNU と同じく次の順に処理する (システムコールの順序とエラーメッセージを含む)。

- **名前の変更**: `renameat2 (..., RENAME_NOREPLACE)` で試し、作る先が既にあれば (`EEXIST`) 置き換えて
  よいかを判定してから (`-i`・`-n`・`--update`・書き込めないファイルの問い合わせ
  `replace 'X', overriding mode 0444 (r--r--r--)? `・`'A' and 'B' are the same file`・バックアップ)
  `renameat` で置き換える。`-v` は `renamed 'A' -> 'B'`。
- **別のファイルシステムへの移動** (`EXDEV`): 作る先を消してから (空でないディレクトリなら
  `inter-device move failed: ... unable to remove target`) 属性 (モード・所有者・ナノ秒の時刻・拡張属性・
  ACL)・ハードリンク・シンボリックリンク・特殊なファイルを保ってコピーし (`-v` は `copied 'A' -> 'B'`・
  `created directory 'B'`)、元を再帰的に削除する (`removed 'A'`・`removed directory 'A'`)。
  コピーと削除の表示は同じバッファに書き、GNU と同じ順に出る。
- **自分自身の中への移動**: `cannot move 'A' to a subdirectory of itself, 'B'` (終了コード 1)。
- **その他**: 2 回指定した移動元 (`will not overwrite just-created`)、ディレクトリと非ディレクトリの
  置き換え (`cannot overwrite directory`・`cannot overwrite non-directory`)、名前の変更の失敗
  (`cannot move 'A' to 'B': 理由`・`cannot overwrite 'B': 理由`)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
  libselinux・libacl・libattr を読み込まない。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- コピーは cp と同じ (`copy_file_range`・`FICLONE`。cp の README を参照)。ファイルシステムの性質で
  決まるクローンの失敗を覚えて繰り返さない、小さなファイルでは `posix_fadvise` を省く、など cp で
  減らしたシステムコールの分だけ、別のファイルシステムへの小さなファイルの移動が速い。
- 名前の変更だけで済む場合のシステムコールは GNU より少ない (ロケールのファイルを読まない等。
  10 個のファイルの `mv -t` で GNU の 104 回に対して 69 回)。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。`/tmp` 側は ext4、`/dev/shm` は
tmpfs。他の作業と並行しているためばらつきが大きい)。各回の前に `--prepare` で移動元を作り直す。

| コマンド | GNU | fast-shell |
|---|---|---|
| `mv a b` (起動時間、300 回) | 1.4 ms ± 0.2 | 1.3 ms ± 0.1 |
| `mv -t dst files/*` (同じファイルシステムの 2000 個の空のファイル、30 回) | 19.3 ms ± 2.5 | 20.2 ms ± 3.2 |
| `mv -t /dev/shm/dst files/*` (別のファイルシステムへ 2000 個の空のファイル、30 回) | 31.9 ms ± 3.9 | 23.3 ms ± 1.0 |
| `mv big /dev/shm/big` (256 MiB の乱数、別のファイルシステム、10 回) | 215.1 ms ± 10.9 | 213.2 ms ± 12.5 |
| `mv tree /dev/shm/tree` (100 個のディレクトリに 10000 個の小さなファイル、10 回) | 1.023 s ± 0.029 | 1.003 s ± 0.037 |

## GNU との差異

- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージ・問い合わせの先頭は常に `mv:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`mv (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
- **SELinux**: 対応しない (SELinux が無効な環境の GNU と同じ動作。`-Z`・`--context` は何もしない)。
- **-n**: 上流の GNU 9.4 と同じく `not replacing 'X'` を表示して終了コード 1 にする (Debian・Ubuntu の
  `/usr/bin/mv` 9.4 もこの動作。cp と違い、`cp-n.diff` は mv の動作を変えていない)。
- **コピーの部分**: cp のライブラリを使うので、cp の README の「GNU との差異」(`--update` の時刻の
  精度、拡張属性の設定のパターン、macOS・Windows の近似など) がそのまま当てはまる。
- **Windows**: 名前の変更は `MoveFileExW` (`std::fs::rename`。置き換えない試行は `fsh_common::rename`)
  で行い、エラーコードを近い `errno` に対応させる (`ERROR_NOT_SAME_DEVICE` を `EXDEV` とみなして
  コピーと削除にする)。削除は rm の Windows の実装 (名前での走査) を使う。
  - 置き換えない名前の変更の試行は、元と作る先がともにあれば `EEXIST` (自分の下への移動なら `EINVAL`)
    にする。ただし大文字小文字だけが違う同じファイルの名前への変更 (`mv readme README`) は
    `MoveFileExW` に任せて名前を変える (大文字小文字を区別しないファイルシステムの GNU (macOS 等) は
    `'readme' and 'README' are the same file` のエラーになる)。
