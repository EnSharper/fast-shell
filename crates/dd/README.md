# dd

ファイルを変換しながらコピーする。GNU coreutils 9.4 の `dd` と互換。

## 対応オペランド

| オペランド | 内容 |
|---|---|
| `if=FILE` / `of=FILE` | 入力・出力のファイル (既定は標準入力・標準出力) |
| `bs=BYTES` | 読み書きの単位 (`ibs`・`obs` を上書きし、部分的な読み込みをそのまま書く) |
| `ibs=BYTES` / `obs=BYTES` | 読み込み・書き込みの単位 (既定は 512。部分的な読み込みを `obs` にまとめる) |
| `cbs=BYTES` | `conv=block` / `unblock` のレコード長 |
| `count=N` | コピーする入力のブロック数 |
| `skip=N` / `iseek=N` | 入力の先頭から読み飛ばすブロック数 (シークできなければ読み捨てる) |
| `seek=N` / `oseek=N` | 出力の先頭から飛ばすブロック数 (シークできなければ読んで進める) |
| `conv=CONVS` | `ascii` `ebcdic` `ibm` `block` `unblock` `lcase` `ucase` `sparse` `swab` `sync` `excl` `nocreat` `notrunc` `noerror` `fdatasync` `fsync` |
| `iflag=FLAGS` / `oflag=FLAGS` | `append` `direct` `directory` `dsync` `sync` `fullblock` `nonblock` `noatime` `nocache` `noctty` `nofollow` `count_bytes` `skip_bytes` `seek_bytes` |
| `status=LEVEL` | `none` (エラー以外を出さない)・`noxfer` (転送量の行を出さない)・`progress` (1 秒ごとに進捗を表示) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- 数値には GNU と同じ接尾辞 (`c`=1、`w`=2、`b`=512、`kB`=1000、`K`=1024、`MB`・`M`・… `Q`、`KiB` 等) と、
  乗算の `x` (`2x3`、`1xM`) を付けられる (`fsh_common::xstrtol`)。`count`・`skip`・`seek` の値に `B` を
  含むとバイト単位になる (GNU 9.4 と同じく、`B` の位置によらない)。`0x` で始まる乗算 (`0x5`) は
  GNU と同じ警告を出す。
- オプションは `--help` と `--version` だけで、getopt と同じく最初に見つかったオプション (または誤り) だけを扱う
  (`dd if=x --help` はヘルプを表示する。`POSIXLY_CORRECT` では最初のオペランド以降をすべてオペランドとして扱う)。
  `--` の後ろはオペランド。
- 使えるフラグは OS によって異なり、GNU と同じく OS に無いフラグ (Linux では `binary` `cio` `nolinks` `text`)
  は `invalid input flag` のエラーにする。`--help` のフラグの一覧も OS に合わせる。
- 最後の統計 (`N+M records in`・`N+M records out`・`N truncated records`・
  `B bytes (SI, IEC) copied, T s, R/s`) は GNU と同じ書式・丸め方で表示する。量と速度の表記は gnulib の
  `human_readable` (`fsh_common::human`) を、整数で計算できない場合も含めて (`long double` の計算を
  `fsh_common::f80` で再現して) 同じにしている。経過時間は `%g`、進捗の行は `%.0f` で表示する。
- Linux では SIGUSR1 (macOS では SIGINFO) で統計を表示して続け、SIGINT では統計を表示してから
  SIGINT で終了する。`POSIXLY_CORRECT` が設定されていれば SIGUSR1 は捕まえない (GNU と同じ)。
- 部分的な読み込みの警告 (`warning: partial read ...; suggest iflag=fullblock`)、`noerror` での読み込みエラーの
  扱い (統計の表示・読めなかった位置へのシーク・`sync` での 0 埋め)、入力の終わりを越える `skip` の警告、
  `seek=` での出力の切り詰め、`conv=sparse` で最後がシークだった場合の切り詰め、`oflag=direct` の
  最後の半端なブロックでの `O_DIRECT` の解除と `fsync`、`nocache` の `posix_fadvise` の範囲の計算も
  GNU と同じ順序で行う。
- エラーメッセージ・終了コード・閉じた標準入出力 (`dd >&-` 等) での `closing output file` のエラー、
  処理後に標準入力に残るファイル位置 (`(dd bs=3 count=1; cat) < file`) も GNU と同じ。

## 高速化の方法

- **カーネル内コピー** (Linux): 入力が大きさのある通常ファイル (`st_size` が 0 でない) で、データを変換しない場合
  (`conv=` の変換・`sync`・`sparse`・`noerror`、`direct`・`nocache`・`nonblock`、出力の `sync`・`dsync` を
  使わない場合)、出力が通常ファイル・パイプ・`/dev/null` なら `copy_file_range` / `splice` / `sendfile`
  (`fsh_common::fastcopy`) で 16 MiB 程度ずつ (単位がそれより大きければ単位ずつ) コピーし、ユーザー空間を経由しない。コピーするのは
  `st_size` までの、ブロック (`bs=` が無い場合は `ibs` と `obs` の最小公倍数) の倍数の分だけで、残りは通常の
  読み書きで処理する。通常ファイルの読み込みはブロック単位で満たされるため、レコード数はコピーした
  バイト数から GNU と同じ値を計算する。procfs のように `st_size` が 0 で読み込みが短くなるファイルや、
  `st_size` が実際より大きい・伸びるファイルでも、レコード数と内容は GNU と同じになる。
  `if=` が無く標準入力を読む場合と、`of=` が無く標準出力が通常ファイルの場合は、位置を共有する他のプロセスと
  データが重なったり欠けたりしないよう使わない
  ([ルートの README](../../README.md#カーネル内コピーと位置の共有-linux) を参照)。
  シグナルで割り込まれると転送をそこで止めて (`fsh_common::fastcopy::copy_limited_interruptible`)、
  統計の表示などを行ってから続けるので、出力のパイプの読み手が止まっていても SIGUSR1・SIGINT はすぐに
  処理される。転送の途中で統計を表示する場合は、GNU が書き込み中のブロックを読み終えているのに合わせ、
  書き込み中のブロック (転送がブロックの境界で止まっていれば次のブロック) を読んだレコードとして
  数える (`bs=` が無い場合は、書き込み中の出力のブロックを埋めるまでの入力を読んだものとして数える)。`status=progress` は 1 回の転送 (最大 16 MiB)
  ごとに確かめる。テープ等の他のデバイスへの
  出力は書き込みの単位に意味があるため使わない。使えない場合は通常の読み書きに戻る (途中のレコードは
  残りを読んで 1 レコードとして書く)。
- **読み書き**: GNU と同じ単位で read/write する。`bs=` を指定した場合は読んだバッファをそのまま書き、
  `ibs`/`obs` が異なる場合も、出力のバッファが空なら `obs` バイトのブロックを入力のバッファから直接書いて
  コピーを省く (システムコールの単位は GNU と同じ)。
- **出力のパイプの容量** (Linux): 書き込みの単位 (`obs`) が 64 KiB 以上で、出力が既定の容量 (64 KiB) の
  パイプなら、128 KiB を書いた後の書き込みの前に容量を 128 KiB へ広げる (`F_SETPIPE_SZ`)。既定の容量では
  1 回の書き込みでパイプがいっぱいになり、書くたびに読み手との切り替えが起きるため。読み書きの単位と回数は
  変わらない。容量が既定と違うパイプと、`O_NONBLOCK`・`O_DIRECT` のパイプは変えず、失敗は無視する。
  読み手が最初から止まっている場合は広げる前に止まるので、SIGUSR1 等で表示する途中の統計も GNU と同じになる。
  - `obs` が 64 KiB 未満では、小さい書き込みは同じページに追記されて 64 KiB まで溜まるため、広げても
    今回の計測では安定した差が無く、広げない。
  - 256 KiB 以上にすると切り替えの遅い環境では更に速くなるが、切り替えの速い環境では `bs=1M` で遅くなる
    (`dd if=/dev/zero bs=1M` を `cat` か `dd` で読むと 256 KiB で最大 1.1 倍、1 MiB で 1.4 倍の時間) ため、
    128 KiB にしている。
  - 上のカーネル内コピーでは、パイプに `splice` で渡すときに 256 KiB へ広げる (`fsh_common::pipegrow`)。
    こちらは 128 KiB では遅く、`dd if=file bs=1M` を `cat` で読むと 256 KiB の 1.3 倍、`dd bs=1M` で読むと
    1.15 倍の時間がかかった。1 MiB にすると、`cat` で読む場合は 256 KiB と差が無く、`dd bs=1M` で読む場合は更に
    1.1〜1.2 倍速いが、利用者ごとの上限に早く達するため 256 KiB にしている。
- **変換**: `ucase`・`lcase` だけの場合は自動ベクトル化される演算で変換し、それ以外は変換表を引く。
  `swab` は 8 バイト単位で隣り合うバイトを入れ替える。
- **`conv=sparse`**: ブロックがすべて 0 かを、先頭の 16 バイトで分からなければ 256 バイトずつ (自動ベクトル化される
  演算で) 調べる。
- **バッファ**: ページ境界に揃え (`iflag=direct` のため)、`calloc` 相当で確保して、`bs=1G` でも
  実際に読んだ分しかメモリを使わない。
- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM、ページキャッシュに載った状態。
他の処理と並行して計測したため、ばらつきがある)。`big.bin` は 1 GiB のランダムなデータ、`big.txt` は
1 GiB の base64 のテキスト、`m.txt` はその先頭 256 MiB。

| コマンド | GNU dd | fast-shell dd | 比 |
|---|---|---|---|
| `dd if=big.bin of=/dev/null bs=1M` | 166.8 ms | 18.5 ms | 9.0 倍 |
| `dd if=big.bin of=/dev/null bs=4k` | 230.5 ms | 17.6 ms | 13 倍 |
| `dd if=big.bin of=/dev/null bs=512` | 758.8 ms | 15.5 ms | 49 倍 |
| `dd if=big.bin of=/dev/null` (既定の 512 バイト) | 720.5 ms | 14.8 ms | 49 倍 |
| `dd if=big.bin of=out.bin bs=1M` | 1.453 s | 0.973 s | 1.5 倍 |
| `dd if=big.bin bs=1M \| cat > /dev/null` | 593.9 ms | 190.3 ms | 3.1 倍 |
| `dd if=big.txt of=/dev/null bs=1M conv=ucase` | 630.4 ms | 206.7 ms | 3.0 倍 |
| `dd if=m.txt of=/dev/null bs=1M conv=ebcdic` | 174.5 ms | 131.3 ms | 1.3 倍 |
| `dd if=m.txt of=/dev/null bs=1M conv=swab` | 99.8 ms | 55.1 ms | 1.8 倍 |
| `dd if=m.txt of=/dev/null bs=1M conv=block cbs=80` | 664.4 ms | 415.9 ms | 1.6 倍 |
| `dd if=m.txt of=/dev/null bs=1M conv=unblock cbs=76` | 654.6 ms | 472.3 ms | 1.4 倍 |
| `cat big.bin \| dd of=/dev/null bs=1M` | 309.2 ms | 306.7 ms | 1.0 倍 (`cat` が律速) |
| `cat big.bin \| dd of=/dev/null` | 1.073 s | 1.022 s | 1.0 倍 (システムコールが律速) |
| `dd if=small.txt of=/dev/null` (6 バイト) | 1.3 ms | 1.6 ms | 0.8 倍 (起動コストの差) |

出力のパイプの容量を広げる前後の比較 (192 MiB、前後を 1 回ずつ交互に起動して 150 回測った中央値):

| コマンド | 変更前 | 変更後 | 比 (時間) |
|---|---|---|---|
| `dd if=/dev/zero bs=1M count=192 \| cat > /dev/null` | 144.3 ms | 109.2 ms | 0.76 |
| `dd if=/dev/zero bs=1M count=192 \| dd bs=1M of=/dev/null` | 147.6 ms | 110.4 ms | 0.75 |
| `dd if=text bs=1M count=192 conv=ucase \| cat > /dev/null` | 185.5 ms | 151.0 ms | 0.81 |

後段が律速の場合 (`sha1sum`・`gzip -1`) と、CPU が 1 個の場合は差が無い。

パイプからの入力では、部分的な読み込みの数え方が変わらないよう GNU と同じ単位で読むため、差は出ない。

## GNU との差異

- **出力中の入力ファイルの書き換え**: Linux で通常ファイルから出力先のパイプへ `splice` で
  コピーすると、パイプにはページキャッシュへの参照が入る。読み手が読む前に入力ファイルがその場で
  書き換えられると、書き換え後のデータが出力される (GNU は読んだ時点の内容を出力する)。
  `cat`・`head`・`tail` 等のカーネル内コピーを使うコマンドと共通の性質。
- **データの共有** (Linux): reflink に対応したファイルシステム (Btrfs・XFS 等) では、カーネル内コピー (`copy_file_range`)
  により、出力ファイルが入力とデータを共有する場合がある (内容は同じ)。GNU は必ずデータを書くので、書き込みの速さの計測や、
  ディスクの領域を実際に確保する目的では結果が異なる。`oflag=direct`・`oflag=dsync`・`oflag=sync` を付けると
  カーネル内コピーを使わず、データを書く。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、GNU はシグナルで終了する (統計は出さない) が、
  統計を出さずに終了コード 0 で静かに終了する (fast-shell の他のコマンドと同じ)。
- **`lcase`・`ucase`**: GNU はロケールの `toupper`・`tolower` を使うが、ASCII の英字だけを変換する
  (C・UTF-8 ロケールの GNU と同じ結果。Latin-1 等の 1 バイトのロケールでは異なる)。
- **小数点**: 統計の数値の小数点は常に `.` (C・UTF-8 ロケールの GNU と同じ)。メッセージは翻訳しない。
- **カーネル内コピーの途中での書き込みエラー** (ディスクの空きが無くなった・ファイルの大きさの上限等):
  書けたバイト数は正しいが、入力・出力のレコード数が GNU と異なることがある (GNU はエラーになった
  ブロックまでを読んでいるが、カーネル内コピーでは読んだ量と書いた量が同じになるため)。
- **出力がパイプの場合の途中の統計**: カーネル内コピーではパイプの容量を 256 KiB に広げるため、読み手が
  止まっている間に SIGUSR1 等で表示する途中の統計の数が、パイプの容量が既定 (64 KiB) の GNU と異なることが
  ある (`bs=64k` で GNU は `2+0 records in`・`1+0 records out`、fast-shell は `5+0`・`4+0`)。
  ブロックがパイプの容量より大きい場合 (`bs=1M` 等) は同じになる。カーネル内コピーを使わない場合も、
  `obs` が 64 KiB 以上なら途中からパイプの容量を 128 KiB に広げるため、読み手が途中で止まると、SIGUSR1・
  SIGINT で表示する統計と、SIGINT で終わるまでにパイプへ書けた量が 1 ブロック程度異なることがある。
- **macOS**: `nocache` は受け付けるが `posix_fadvise` が無いため効果が無く、`count=0` と組み合わせると
  GNU と同じく `failed to discard cache` のエラーになる。`fdatasync` は `fsync` で代わりに行う。
- **Windows**: シグナル (SIGUSR1・SIGINT での統計) は扱わない (Ctrl+C ではそのまま終了する)。
  使えるフラグは `append` `binary` `text` `nocache` (効果なし) `fullblock` `count_bytes` `skip_bytes`
  `seek_bytes`。パイプ・コンソールはシークできないもの (`Illegal seek`) として扱い、`fsync`・`fdatasync` は
  ディスク上のファイルでだけ行う (それ以外は Linux のパイプと同じくエラーになる。文言は OS のもの)。
  カーネル内コピーは使わない。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
