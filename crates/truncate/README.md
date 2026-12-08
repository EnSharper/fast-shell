# truncate

各ファイルの大きさを指定の大きさに縮める・伸ばす。GNU coreutils 9.4 の `truncate` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-c`, `--no-create` | 無いファイルを作らない |
| `-o`, `--io-blocks` | SIZE を IO ブロック (`st_blksize`) の数とみなす |
| `-r`, `--reference=RFILE` | RFILE の大きさを基準にする |
| `-s`, `--size=SIZE` | 大きさを SIZE にする (修飾子があれば相対的に変える) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- SIZE は gnulib の `xdectoimax` と同じ解釈 (`fsh_common::xstrtol::xdectoimax`)。接尾辞は
  `K M G T P E Z Y R Q` (1024 の累乗。BSD との互換のため `k g t m` も可)、`KB MB ...` (1000 の累乗)、
  `KiB MiB ...` (1024 の累乗)。範囲は `off_t` (i64) で、32 ビットのターゲットでも 2 GiB を超える大きさを扱える。
- SIZE の前には修飾子を 1 つ付けられる: `+` 伸ばす、`-` 縮める、`<` 多くても、`>` 少なくとも、
  `/` 倍数に切り下げる、`%` 倍数に切り上げる。修飾子の前後の空白 (C の `isspace`) は読み飛ばす。
- GNU と同じく、SIZE は `-s` を読んだ時点で解析する。不正な値 (`Invalid number: 'X'`、あふれは
  `: Value too large for defined data type` 付き) と `/0`・`%0` (`division by zero`) は `Try ...` を出さずに
  直ちに終了する (後ろのオプションのエラーより先に報告する)。修飾子の状態は `-s` を繰り返しても
  残る (`-s +1 -s 5` は 5 伸ばす。`-s +1 -s +2` は `multiple relative modifiers specified`)。
- オプションの組み合わせの検査も GNU と同じ順: `you must specify either '--size' or '--reference'`、
  `you must specify a relative '--size' with '--reference'`、`'--io-blocks' was specified but '--size' was not`、
  `missing file operand`。
- `-r` のファイルは `stat` し、通常ファイル (`usable_st_size`) ならその大きさ、それ以外は読み込み用に開いて
  `lseek (SEEK_END)` の位置を使う (`/dev/null` は 0、パイプは `cannot get the size of ...: Illegal seek`)。
- 各ファイルは `O_WRONLY | O_CREAT | O_NONBLOCK` (`-c` では `O_CREAT` なし)、モード 0666 で開く。
  FIFO は読み手がいなければ `No such device or address`、ディレクトリは `Is a directory` で失敗する。
  `-c` で `ENOENT` (親ディレクトリが無い場合を含む) は黙って飛ばす。
  `-o` のとき、および `-r` の無い相対的な指定のときだけ `fstat` し、通常ファイル以外 (ブロックデバイス等) は `lseek` で大きさを得る。
  新しい大きさが負なら 0 にして `ftruncate` する (`ftruncate` の結果は OS による。Linux では `/dev/null` 等は
  `failed to truncate ... Invalid argument`、macOS では `/dev/null` も成功する。GNU も同じく `ftruncate` の結果に従う)。
- あふれは GNU と同じメッセージで、そのファイルだけ失敗にして続ける
  (`overflow in N * B byte blocks for file 'F'`、`overflow extending size of file 'F'`)。
  一部のファイルが失敗したら、残りを処理してから終了コード 1 で終了する。`close` の失敗も報告する。
- エラーメッセージのファイル名は GNU の `quoteaf` と同じ形 (`fsh_common::quote`)、
  オプション名と数値は `quote` と同じ形 (UTF-8 のロケールでは ‘…’) で引用する。

## 高速化の方法

実行時間はほぼ起動時間とファイルごとのシステムコールだけなので、次のようにしている。

- 起動処理を減らす (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- ファイルごとのシステムコールを GNU と同じ最小限にする (`openat`・`ftruncate`・`close`。
  `-o` のときと `-r` の無い相対的な指定のときだけ `fstat` を加える)。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の処理と同時に動いているため
ばらつきが大きい)。1000 ファイルは、空のファイル 1000 個を引数に並べたもの。

| コマンド | GNU | fast-shell |
|---|---|---|
| `truncate -s 0 f` (1 ファイル。起動時間) | 0.8 ms ± 0.3 | 0.9 ms ± 0.3 |
| `truncate -s 1K f0001 ... f1000` | 3.2 ms ± 0.6 | 3.4 ms ± 0.3 |
| `truncate -s +1 f0001 ... f1000` | 3.1 ms ± 0.2 | 3.2 ms ± 0.4 |
| `truncate -o -s %1 -r f0001 f0001 ... f1000` | 2.7 ms ± 0.4 | 3.5 ms ± 3.1 |

差はばらつきの範囲内。システムコールの列はファイルごとに GNU と同じ (`O_CLOEXEC` が付くことだけが違う)。

## GNU との差異

- **Windows** (Unix の動作を近似する):
  - ファイルは std の `OpenOptions` (書き込み・`-c` でなければ作成) で開き、`File::set_len` で大きさを変える。
    FIFO・`O_NONBLOCK` に相当するものは無い。ディレクトリを開くと `Is a directory` ではなく
    OS のエラー (アクセス拒否) になる。エラーの文言は OS のもの。
  - `-o` の IO ブロックの大きさは、`st_blksize` が無いので gnulib と同じく `DEV_BSIZE` (512) とする。
  - `-r` のファイルが通常ファイルでなければ、開いて末尾へ移動した位置を大きさとする。
  - ハンドルを閉じるときのエラーは報告しない。
- **閉じた標準エラー**: 標準エラーを閉じて起動すると (`truncate -o -s 1E a 2>&-`)、GNU は `a` を fd 2 で開くため
  エラーメッセージが `a` に書き込まれる。fast-shell は起動時に fd 0〜2 を埋める (`fsh_common::stdfds`) ので `a` は変わらない。
- **`O_CLOEXEC`**: Unix では std が開くファイルに `O_CLOEXEC` を付ける (動作には影響しない)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`truncate (fast-shell) <バージョン>`)。`Usage:` の行のプログラム名は
  常に `truncate` (GNU は起動時の名前)。メッセージの翻訳には対応しない。
