# ln

ファイルへのハードリンク・シンボリックリンクを作る。GNU coreutils 9.4 の `ln` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--backup[=CONTROL]`, `-b` | 既存の作る先のバックアップを作る (`none`/`off`・`simple`/`never`・`existing`/`nil`・`numbered`/`t`。一意な省略形も可) |
| `-S`, `--suffix=SUFFIX` | 単純なバックアップの接尾辞 (既定は `~`) |
| `-d`, `-F`, `--directory` | ディレクトリへのハードリンクを試みる (Linux では常に失敗する) |
| `-f`, `--force` | 既存の作る先を置き換える |
| `-i`, `--interactive` | 既存の作る先を置き換える前に問い合わせる |
| `-L`, `--logical` | シンボリックリンクの指す先へのハードリンクを作る |
| `-n`, `--no-dereference` | 作る先がディレクトリへのシンボリックリンクなら、普通のファイルとして扱う |
| `-P`, `--physical` | シンボリックリンクそのものへのハードリンクを作る (Linux の既定) |
| `-r`, `--relative` | (`-s` と) 作る先からの相対パスのシンボリックリンクを作る |
| `-s`, `--symbolic` | シンボリックリンクを作る |
| `-t`, `--target-directory=DIRECTORY` | リンクを作るディレクトリ |
| `-T`, `--no-target-directory` | 作る先を常に普通のファイルとして扱う |
| `-v`, `--verbose` | 作ったリンクを表示する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

処理の流れは GNU の ln.c と同じ。

- **4 つの形式**: `ln TARGET LINK_NAME` はまずリンクを作ってみて、既にある (`EEXIST`)・`ENOTDIR`・
  `EINVAL` で失敗したら最後のオペランドをディレクトリとして開いてみる (開ければ `ln TARGET... DIRECTORY`
  と同じ)。オペランドが 1 つなら現在のディレクトリに `./TARGET の最後の要素` を作る。3 つ以上なら最後の
  オペランドがディレクトリでなければ `target 'X': Not a directory`。`-t DIR` は現れた時点で調べる
  (`failed to access 'X'`・`target 'X' is not a directory`。2 つ目の `-t` は
  `multiple target directories specified`)。`-T` ではオペランドはちょうど 2 個 (`missing destination file
  operand after 'X'`・`extra operand 'X'`)。
- **-n**: 作る先のディレクトリを `O_NOFOLLOW` で開く (ディレクトリへのシンボリックリンクを開かない)。
  `-f` と合わせるとシンボリックリンクそのものを置き換える。
- **-L・-P**: `linkat` の `AT_SYMLINK_FOLLOW` の有無。既定は `link(2)` と同じ (Linux・Windows は `-P`、
  macOS は `-L`。ヘルプの `defaulting to` もこれに従う)。`-s` では無視する。
- **既存の作る先の置き換え** (`-f`・`-i`・`-b`): 作る先を `lstat` して、ディレクトリなら
  `'X': cannot overwrite directory`、作る先を消すと元のファイルも失われる (同じ i ノードで、リンク数が 1 か
  同じディレクトリの同じ名前) なら `'A' and 'B' are the same file`。`-i` は標準エラーに
  `ln: replace 'X'? ` と書いて 1 行を読み、ロケールの肯定の応答 (`rpmatch`) でなければその作る先を飛ばす
  (終了コード 1)。置き換えは同じディレクトリの一時的な名前 (`CuXXXXXX`) にリンクを作ってから
  `renameat` で行い、作る先が無い瞬間を作らない (GNU の `force_linkat`・`force_symlinkat`)。
- **-t・複数のオペランドの -f**: この実行で作ったハードリンクを覚えておき、同じ名前を続けて置き換えようと
  したら `will not overwrite just-created 'X' with 'Y'` で止める (`ln -f a/f b/f c` で `a/f` を失わない
  ため。番号付きのバックアップでは調べない)。
- **バックアップ**: `--backup` の値が無いか空なら環境変数 `VERSION_CONTROL`、それも無いか空なら
  `existing`。不正な値は `invalid argument 'X' for 'backup type'` (環境変数なら `'$VERSION_CONTROL'`)
  と候補の一覧。接尾辞は `-S`、無ければ `SIMPLE_BACKUP_SUFFIX`、空か `/` を含めば `~`。番号付きの
  バックアップはディレクトリを読んで最大の番号に 1 を足す (`f.~9~` の次は `f.~10~`)。番号付きの名前が
  既存のものより長くなる場合と、`existing` で番号付きのバックアップが無く単純な名前にした場合は、名前が
  長すぎれば (`NAME_MAX` から 1 を引いた長さを超えれば) 付けた部分を `~` にし、それでも長ければ `~` の
  前を削る (gnulib の `check_extension`)。`NAME_MAX` は読み込みに開いた親ディレクトリの `fpathconf` で
  調べ、開けなければ gnulib と同じく現在のディレクトリから引いた親ディレクトリの名前の `pathconf` で
  調べる (`-t DIR` でも起点は現在のディレクトリ)。`simple` では切り詰めない (長すぎれば
  `cannot backup 'X': File name too long`)。リンクを作れなければバックアップを元の名前に戻す
  (`cannot un-backup 'X'`)。
- **-r**: 元のファイルと作る先の親ディレクトリを正規化 (`canonicalize_filename_mode` の `CAN_MISSING`。
  realpath のライブラリ) してから相対パスにする (GNU の `relpath`)。`PATH_MAX` 以上の長さになれば
  `generating relative path: File name too long` を表示して元の名前を使う。
- **-v**: `'LINK' -> 'TARGET'` (ハードリンクは `=>`)。バックアップしたら先頭に `'BACKUP' ~ `。
- **エラー**: `failed to create hard link 'X' => 'Y'` (`EEXIST`・`ENOSPC`・`EDQUOT`・`EROFS` では
  `failed to create hard link 'X'`、`EMLINK` では `failed to create hard link to 'Y'`)、
  `failed to create symbolic link 'X'` (値が空か `ENAMETOOLONG` なら `... 'X' -> 'Y'`)、
  `failed to access 'X'` (ハードリンクの元が無いなど)、`'X': hard link not allowed for directory`、
  `cannot backup 'X'`。どれも続くオペランドの処理は続け、終了コード 1。ファイル名はシェルに貼り付け
  られる形で引用する (`'a b'`、`"it's"`、`'a'$'\n''b'`。GNU の `quoteaf`。`quotef` の箇所は必要な場合
  だけ引用する)。エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。
- **終了時**: `-i` で読んだが使わなかった標準入力はシーク可能なら位置を戻す。標準入力の読み込みエラー
  (閉じた標準入力など) は `error closing file`、`-v` の書き込みエラーは `write error` で終了コード 1。
- **POSIXLY_CORRECT**: 最初のオペランド以降をすべてオペランドとして扱う。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- システムコールは GNU と同じ (作る先のディレクトリを 1 度だけ開き、ファイルごとに `linkat`・
  `symlinkat` を 1 回)。
- ファイルごとのメモリの確保を避ける (引数のバイト列は写さずに使い、作る先の名前のバッファを使い回し、
  システムコールに渡す NUL 終端の名前は短ければスタックに作る)。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。ext4。他の作業と並行しているため
ばらつきが大きい)。`src/` は空のファイル 5000 個。`-t dst` の計測は毎回 `--prepare` で `dst` を作り直す。

| コマンド | GNU | fast-shell |
|---|---|---|
| `ln -t dst src/*` (ハードリンク 5000 個、40 回) | 31.4 ms ± 4.7 (user 2.7 ms) | 33.7 ms ± 3.4 (user 3.4 ms) |
| `ln -s -t dst src/*` (シンボリックリンク 5000 個、40 回) | 233.6 ms ± 69.3 (user 2.5 ms) | 241.8 ms ± 101.0 (user 3.3 ms) |
| `ln -sr -t dst src/*` (相対パス、40 回) | 306.4 ms ± 132.9 (user 4.8 ms) | 269.8 ms ± 86.6 (user 5.8 ms) |
| `ln -f -t dst src/*` (既存の 5000 個の置き換え、30 回) | 57.9 ms ± 2.4 (user 5.6 ms) | 60.1 ms ± 3.1 (user 6.6 ms) |
| `ln -sf a b` (起動時間、`-N`、2000 回) | 0.98 ms ± 0.14 | 1.2 ms ± 0.3 |
| `ln -f a c` (起動時間、`-N`、2000 回) | 0.99 ms ± 0.45 | 1.1 ms ± 0.4 |

実行時間のほとんどはカーネルの `linkat`・`symlinkat` (システム時間) で、システムコールは GNU と同じ
(`strace -c` で確認)。全体の差はばらつきの範囲内。ユーザー時間は GNU より 0.7〜1 ms 多い (引数の
`OsString` への変換など。ファイルごとの確保を減らして約半分にした。引数の複製は、その後に取り除いた)。
起動時間は 0.1〜0.2 ms 遅い (`libgcc_s.so` のコンストラクタの `cpuid` など、他の fast-shell のコマンドと同じ)。
上の値は v0.1.0-alpha.2 での計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **プログラム名**: エラーメッセージ・問い合わせの先頭は常に `ln:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`ln (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない
  (問い合わせの応答の判定だけロケールに従う)。
- **一時的な名前**: 置き換えに使う `CuXXXXXX` の `X` の乱数は GNU と異なる (名前の形と試行の回数は同じ)。
- **SIGPIPE**: `-v` の出力先のパイプが閉じられた場合、シグナルで終了せず静かに続ける (終了コードは
  リンクの結果だけで決まる)。
- **標準出力を複製できない場合**: `-v` で標準出力の記述子の複製が `EMFILE` などで失敗した場合
  (fast-shell だけで起きる)、`-v` の出力を捨てて処理を続け、最後に `write error: 理由` で終了コード 1。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **同じ名前の判定の失敗**: `'A' and 'B' are the same file` の判定で親ディレクトリを `stat` できない場合
  (GNU では起こらないはずとして終了する)、同じ名前ではないものとして続ける。
- **macOS**: `link(2)` がシンボリックリンクを辿るため、既定は `-L` (GNU を macOS でビルドした場合と同じ)。
  root ではディレクトリを unlink できるかもしれないとみなし、ハードリンクを作る前に元がディレクトリで
  ないことを確かめる (gnulib の `cannot_unlink_dir`。Linux では root でも調べない)。作る先の
  ディレクトリは `O_SEARCH | O_DIRECTORY` で開く (Linux は `O_PATH`)。`O_SEARCH` を知らない古い macOS
  (`EINVAL`) では `O_RDONLY` で開き直すため、読めないディレクトリは作る先にできない。
- **Windows**:
  - ハードリンクは `CreateHardLinkW` (NTFS などの対応するファイルシステムだけ。ディレクトリへの
    ハードリンクは作れない)。`-L` では `std::fs::canonicalize` で辿った先へのリンクを作る。
  - シンボリックリンクは、値をリンクの親ディレクトリから解決した先がディレクトリならディレクトリの
    シンボリックリンク、そうでなければ (存在しない場合も) ファイルのシンボリックリンクにする
    (`CreateSymbolicLinkW`)。作るには管理者の権限か開発者モードが要り、無ければ
    `failed to create symbolic link 'X': A required privilege is not held by the client.` のような
    Windows のメッセージになる。後から指す先の種類が変わっても作り直さない。
  - ジャンクションは作らない。作る先のディレクトリとしては、ジャンクションもディレクトリへの
    シンボリックリンクと同じく辿る (`-n` では辿らない)。
  - デバイスと i ノード番号はボリュームのシリアル番号とファイルのインデックス
    (`GetFileInformationByHandle`) で代用する。作る先のディレクトリは名前で持つ (記述子からの相対名の
    操作は無い)。置き換えの `rename` は std の `rename` (POSIX の意味の `FileRenameInfoEx`。ディレクトリへの
    シンボリックリンク・ジャンクションも置き換えられる)。
  - リンクの作成が失敗し、作る先の名前が既にあれば `EEXIST` に当たるエラーとして扱う
    (`CreateSymbolicLinkW` は作る先がディレクトリへのシンボリックリンクの場合などにアクセス拒否を返すが、
    GNU は `EEXIST` を見て置き換えやディレクトリへの作成に進むため)。
  - `-r` の相対パスの区切りは `\`。ドライブが異なれば相対パスにできないため元の名前を使う。
    パスの長さの上限 (`PATH_MAX`) の検査はしない。
  - エラーの理由は Windows のメッセージになる。
