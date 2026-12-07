# du

ファイルとディレクトリの使用量を集計する。GNU coreutils 9.4 の `du` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-0`, `--null` | 各行を改行ではなく NUL で終える |
| `-a`, `--all` | ディレクトリだけでなくすべてのファイルを表示する |
| `--apparent-size` | 使用量ではなく見かけの大きさ (`st_size`。通常ファイルとシンボリックリンク以外は 0) |
| `-B`, `--block-size=SIZE` | 表示の単位 (`human_options` と同じ解釈。`'1K`・`KiB`・`human-readable`・`si` 等) |
| `-b`, `--bytes` | `--apparent-size --block-size=1` と同じ |
| `-c`, `--total` | 最後に合計を表示する |
| `-D`, `-H`, `--dereference-args` | コマンドラインのシンボリックリンクだけ辿る |
| `-d`, `--max-depth=N` | 深さ N 以下だけ表示する (`--max-depth=0` は `-s` と同じ) |
| `--files0-from=F` | NUL 区切りのファイル名一覧 `F` (`-` なら標準入力) を処理する |
| `-h`, `--human-readable`, `--si` | 1024 / 1000 の累乗の単位で表示する |
| `--inodes` | ブロック数の代わりに i-node の数を数える |
| `-k`, `-m` | `--block-size=1K` / `1M` と同じ |
| `-L`, `--dereference` | すべてのシンボリックリンクを辿る |
| `-l`, `--count-links` | ハードリンクを重複して数える |
| `-P`, `--no-dereference` | シンボリックリンクを辿らない (既定) |
| `-S`, `--separate-dirs` | ディレクトリの大きさにサブディレクトリを含めない |
| `-s`, `--summarize` | 引数ごとの合計だけを表示する |
| `-t`, `--threshold=SIZE` | SIZE 未満 (負なら SIZE を超える) 項目を表示しない |
| `--time[=WORD]` | 最終更新時刻 (`atime`・`access`・`use`・`ctime`・`status`) を表示する |
| `--time-style=STYLE` | `full-iso`・`long-iso`・`iso`・`+FORMAT` |
| `-X`, `--exclude-from=FILE`, `--exclude=PATTERN` | パターンに一致するファイルを除く |
| `-x`, `--one-file-system` | 別のファイルシステムのディレクトリを飛ばす |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

環境変数 `DU_BLOCK_SIZE`・`BLOCK_SIZE`・`BLOCKSIZE`・`POSIXLY_CORRECT` (既定の単位を 512 にする)・
`TIME_STYLE` (`--time-style` が無いとき。`posix-` の接頭辞と `locale`、`+FORMAT` の改行以降を無視する)・
`TZ` も GNU と同じく扱う。

## 実装

GNU の `process_file` をそのまま移している。

- 木の走査は `fsh_common::fts` (`nostat`・`postorder`、`-x` で `xdev`、`-H`・`-L`・`-P` は `Follow`)。
  GNU と同じく引数ごとに走査し直す。`d_type` でディレクトリでないとわかる項目は走査では `stat` せず、
  除外のパターンに一致しなかったものだけを `restat` する (`FTS_NSOK` と `FTS_AGAIN`)。
- 深さごとの集計 (GNU の `struct dulevel`) を深さで添字付けした配列で持ち、深さが 1 段浅くなったときに
  子の合計を親へ伝える。GNU が最初に確保した段を `calloc` の 0 のまま使うこと (1970 年より前の
  時刻だけの木で、最初に降りた経路のディレクトリの `--time` が 1970-01-01 になる) も同じ。
- ハードリンクの重複は (デバイス, i-node 番号) の集合で調べる (gnulib の `di-set`)。GNU と同じく、
  引数が複数あるか `-L`・`--files0-from` のときはすべての項目を、そうでなければリンクが 2 つ以上の
  ディレクトリ以外のファイルだけを記録し、`-l` では記録しない。
- 輪 (`FTS_DC`) は、リンクを辿らない (`-P`、`-H` の引数以外) ときだけ、輪の中のディレクトリに
  ローカルのマウントポイント (`/proc/self/mountinfo` から読む。バインドマウント) が無ければ
  `WARNING: Circular directory structure.` を表示する (`cycle_warning_required`・
  `mount_point_in_fts_cycle`)。
- ブロックサイズの解析と人が読む形式の表示 (`src/human.rs`) は df の移植 (gnulib の `human.c`) と同じ
  もの。`-h`・`--si`・`-B` の書式が無い既定の表示は、`human_readable` の整数の経路と同じ切り上げの
  割り算を直接行う。
- 時刻の書式 (`src/strftime.rs`・`src/time.rs`) は pr の移植 (gnulib の `nstrftime` を C ロケールで
  動かした場合) と同じもの。
- `--exclude` の照合 (`src/exclude.rs`) は gnulib の `exclude.c` を `EXCLUDE_WILDCARDS` だけで使った
  場合と同じ。ワイルドカードを含まないパターンは `\` を除いて完全一致で、含むものはフラグ無しの
  `fnmatch` で、名前全体と `/` の後ろから始まる部分のそれぞれと照合する。UTF-8 のロケールでは
  glibc 2.39 の `fnmatch` と同じく、バイト単位か文字単位のどちらかで一致すれば一致とする。
- GNU は 1 行ごとに `fflush` するが、こちらは 64 KiB のバッファに溜め、エラーメッセージを表示する前と
  終了時に書き出す (標準出力と標準エラーを同じ所へ向けたときの順序は GNU と同じ)。

## 高速化の方法

- 出力を行ごとに書き出さない (GNU は `-a` などで 1 行ごとに `write` を呼ぶ)。
- 大きさの表示を整数の割り算と直接の 10 進変換で行う (`human_readable` を通さない)。
- (デバイス, i-node 番号) の集合は軽いハッシュ関数 (FxHash と同じ混ぜ方) で引く。

### 計測結果

hyperfine (`-N`、ウォームアップ 2 回・10 回) による GNU coreutils 9.4 との比較 (Linux x86-64・ext4、4 コアの VM。
キャッシュに載った状態。他の作業と並行して計測したため、ばらつきが大きい)。`big` は 100 × 20 個のディレクトリに
合わせて 200,000 個のファイル (1 割に 100 バイトの中身)、`hl` は 50,000 個のファイルとそのハードリンク
(合わせて 100,000 項目)。単位は ms。

| コマンド | GNU | fast-shell |
|---|---|---|
| `du -s big` | 219.3 ± 16.7 | 207.4 ± 6.5 |
| `du big` | 230.8 ± 12.6 | 222.8 ± 19.8 |
| `du -a big` | 263.1 ± 22.5 | 216.1 ± 10.5 |
| `du -sh big` | 221.3 ± 14.4 | 237.5 ± 20.3 |
| `du --inodes -s big` | 232.8 ± 17.9 | 207.2 ± 17.3 |
| `du -s hl` | 94.9 ± 10.4 | 90.8 ± 8.2 |
| `du -a hl` | 121.6 ± 17.7 | 114.5 ± 15.5 |
| `du -sl hl` | 112.8 ± 15.4 | 95.6 ± 3.3 |

時間の大半は GNU と同じシステムコール (`getdents64` と項目ごとの `fstatat`) で、同程度か少し速い。
行の多い `-a` では、1 行ごとの `write` を省くぶん 2 割ほど速い (`-sh` の差はばらつきの範囲内)。

## プラットフォームごとの扱い

- **Linux**: 上記のとおり。マウントポイントは `/proc/self/mountinfo` (読めなければ `/etc/mtab`) から読む。
- **macOS**: マウントポイントは `getmntinfo` から読む。それ以外は Linux と同じ。
- **Windows**: `fsh_common::fts` の Windows の実装で走査する。
  - ブロック数は大きさを 512 バイト単位に切り上げた近似 (圧縮・スパース・クラスタの大きさを反映しない)。
    見かけの大きさ (`--apparent-size`・`-b`) は正確。
  - デバイス・i-node 番号が無いため、ハードリンクを見分けない (常に別々に数える。`-l` を指定した
    ときと同じ)。同じファイルを複数の引数で指定した場合も重複して数える。`-x` は効かない。
  - `--time=ctime`・`status` は作成時刻 (MSVC の `stat` の `st_ctime` と同じ)。
  - 輪の検出は `-L` のときだけ行う (`fsh_common::fts` の Windows の実装を参照)。
  - タイムゾーンは `TZ` ではなく OS の設定に従う (pr と同じ)。

## GNU との差異

- **ロケール**: 時刻の書式の曜日・月の名前などは C ロケールのもの (`--time-style=+%a` 等)。
  `-B "'1"` の桁区切りは入れない (C・C.UTF-8 ロケールの GNU と同じ)。メッセージは翻訳しない。
  `[[:alpha:]]` などの文字の種類は、非 ASCII の文字では Rust の `char` の分類で近似する。
- **SIGPIPE**: 出力先のパイプが閉じられたら、シグナルで終了せず終了コード 0 で静かに終了する。
- **開いている記述子の数**: 走査中に開いておくディレクトリの記述子の数が GNU と異なるため、
  `/proc/self/fd` のように自分の記述子を数える場合は結果が異なる (GNU は fts が開いている記述子が
  一覧に現れて `cannot access` になる)。
- **`fts_read failed`**: 祖先のディレクトリへ戻れない (走査中に木が動かされた) 場合の扱いは
  `fsh_common::fts` に従う。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示する
  (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`du (fast-shell) <バージョン>`)。
- **Windows・macOS**: 上記「プラットフォームごとの扱い」のとおり。
