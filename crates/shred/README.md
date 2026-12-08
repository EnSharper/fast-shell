# shred

ファイルを繰り返し上書きして、中身の復元を難しくする (必要なら上書きの後に消す)。GNU coreutils 9.4 の `shred` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-f`, `--force` | 書き込めなければ (`EACCES`) 権限を変えて (`chmod (name, S_IWUSR)`) 開き直す |
| `-n`, `--iterations=N` | N 回上書きする (既定 3) |
| `--random-source=FILE` | 乱数を FILE から読む |
| `-s`, `--size=N` | N バイトだけ上書きする |
| `-u` | 上書きの後に大きさを 0 にして消す (`--remove=wipesync` と同じ) |
| `--remove[=HOW]` | `-u` と同じだが消し方を選ぶ (`unlink`・`wipe`・`wipesync`) |
| `-v`, `--verbose` | 進み具合を表示する |
| `-x`, `--exact` | 通常ファイルの大きさをブロックの大きさに切り上げない |
| `-z`, `--zero` | 最後に 0 で上書きする |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- `-n` は gnulib の `xdectoumax` (接尾辞なし、上限 `MIN (ULONG_MAX, SIZE_MAX / sizeof (int))`)、`-s` は `xnumtoumax`
  (基数は `0x`・`0` の接頭辞で決まる。接尾辞は `c b B k K M G T P E Z Y R Q` と `KB`・`KiB` 等。上限は `off_t`) と
  同じ解釈。不正な値 (`invalid number of passes: 'X'`・`invalid file size: 'X'`、あふれは
  `: Value too large for defined data type` 付き) と `--random-source` の食い違い (`multiple random sources specified`) は、
  オプションを読んだ時点で `Try ...` を出さずに終了する。`--remove` の値の誤りは `XARGMATCH` と同じ文面 (候補の一覧と `Try ...`)。
  パスの配列を確保できない `-n` (64 ビットで 2^62 - 1 等) は GNU と同じく `memory exhausted`。
- **模様の選び方**: GNU の `patterns` 表と `genpattern` (表の先頭から入るだけの組を取り、端数の組は乱数で選び、乱数のパスを
  先頭・末尾・等間隔に置いて残りを乱数で混ぜる) を同じ手順で実装した。gnulib の `randint_choose` (棄却法と使い残した
  乱数の持ち越し) と `randread` も同じ手順なので、`--random-source` に同じ FILE を与えれば、GNU と同じ模様の順序
  (`-v` の `pass 2/30 (b6db6d)...` 等) と、バイト単位で同じ書き込み内容になる。複数のファイルを指定したときに乱数の状態を
  次のファイルへ持ち越すのも同じ。FILE が尽きれば `'FILE': end of file`、読めなければ `'FILE': read error: ...` で直ちに終了する。
- `--random-source` が無ければ、GNU と同じく OS の乱数 (Linux は `getrandom`、macOS は `getentropy`、Windows は
  `ProcessPrng`) 2048 バイトを種にした ISAAC64 (gnulib の `rand-isaac.c` と同じ算法。単体テストで gnulib の出力と比べている) を使う。
- **大きさ**: 通常ファイルは `st_size` を IO ブロック (`st_blksize`) の大きさに切り上げる (`-x` では切り上げない)。
  ブロックより小さいファイルは、先に元の大きさで全パスを行い (`-v` の表示なし)、それから切り上げた大きさで全パスを行う。
  `-s` を指定し、ファイルが `MIN (st_blksize, N)` より小さいときも同じ。通常ファイル以外は `lseek (SEEK_END)` の位置を大きさとし、
  分からなければ最初のパスで書けなくなった位置 (`ENOSPC`) を大きさとする。端末・FIFO・ソケットは `invalid file type`。
- **書き込み**: GNU と同じく、大きさが 1 回の書き込みの単位 (64 KiB) 以上なら直接 I/O (`O_DIRECT`、Linux のみ) を
  有効にし、`EINVAL` で失敗したら無効にして書き直す。各パスの最後と、進捗を表示するたびに `fdatasync`
  (同期できない種類のファイルでは `fsync`、それも無理なら `sync`) する。`EIO` で書けなかったセクタは飛ばして続ける
  (そのファイルは失敗扱い)。
- **進捗** (`-v`): 各パスの開始時に `FILE: pass K/N (random)...`・`(000000)` 等。5 秒以上かかるパスでは、5 秒ごとと
  終わったときに `...2.6GiB/6.0GiB 44%` の形 (gnulib の `human_readable`) で表示する。
- **消し方** (`-u`): 上書きの後に `ftruncate (fd, 0)` し、`wipe`・`wipesync` では名前を同じ長さの `0`・`00…` に変え、
  1 文字ずつ短くしながら変えていき (既にある名前は `0-9a-zA-Z_.` の順に次を試す)、最後に `unlink` する。
  名前の変更は `fsh_common::rename` (gnulib の `renameatu (..., RENAME_NOREPLACE)` と同じ。Linux は `renameat2`、
  macOS は `renameatx_np (RENAME_EXCL)`、Windows は `MoveFileExW` で、既にある名前を置き換えない) で行う。
  名前の分解 (`last_component`・`base_len`・`dir_name`) は `fsh_common::filename` (Windows のドライブの接頭辞も扱う)。
  `wipesync` は名前を変えるたびにディレクトリを `fdatasync` する。表示 (`removing`・`renamed to`・`removed`) も GNU と同じ
  (2 回目以降の `renamed to` の元の名前は引用しない)。
- `-` は標準出力を上書きする (追記モードなら `cannot shred append-only file descriptor`)。`-u` でも消さずに大きさを 0 にするだけ。
- エラーメッセージのファイル名は GNU の `quotef` と同じ形 (`fsh_common::quote`)、`--random-source` が尽きたときの名前と
  オプションの値は `quote` と同じ形 (UTF-8 のロケールでは ‘…’) で引用する。

## 高速化の方法

上書きの速さはほぼ記憶装置への書き込みで決まるので、システムコールの回数と待ち時間を減らしている。

- 大きさが分かっているときは、1 回の書き込みを GNU (60 KiB・64 KiB) の 16 倍 (960 KiB・1 MiB) にする。
  直接 I/O では 1 回の書き込みごとに装置の完了を待つので、回数を減らす効果が大きい。単位は GNU の単位の倍数なので、
  模様 (3 バイト周期と 512 バイトごとの反転) も書く内容も変わらない。
  ただし大きさが分からないとき (末尾で読んだ乱数の一部が捨てられる) と `--random-source` の乱数のパス
  (FILE が尽きたときにそれまでに書いた量が変わる) は、GNU と同じ内容になるよう GNU と同じ単位で書く。
- 乱数のパスでは、大きなファイル (単位の 2 倍を超える) なら別のスレッドで ISAAC64 の乱数を作り、2 つのバッファを
  交互に使って、乱数を作る間も書き込めるようにする (`--random-source` のときは使わない。バッファはパスごとに
  使い回す)。スレッドを作れなければ、このスレッドで乱数を作って書く。
- 起動処理を減らす (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。ext4 の仮想ディスク。
他の処理と同時に動いているため、ばらつきが大きい)。`big` は 500 MiB、`small` は 4 KiB のファイル。

| コマンド | GNU | fast-shell |
|---|---|---|
| `shred -n 1 big` | 1.166 s ± 0.063 | 0.781 s ± 0.319 |
| `shred -n 0 -z big` | 0.828 s ± 0.124 | 0.464 s ± 0.080 |
| `shred -n 3 big` | 3.052 s ± 0.431 | 1.595 s ± 0.125 |
| `shred -n 1 small` | 1.4 ms ± 0.5 | 1.2 ms ± 0.1 |
| `shred small` (`-n 3`) | 1.5 ms ± 0.2 | 1.6 ms ± 0.3 |

6 GiB のファイルの `-v -n 0 -z` (0 で 1 回) は GNU 11.4 秒、fast-shell 5.0 秒だった。

## GNU との差異

- **書き込みの単位**: 上記のとおり大きさが分かっていれば 1 回の書き込みが大きい。書き込む内容は同じだが、
  - 5 秒ごとの進捗の表示は書き込みの区切りで判断するので、表示される途中の位置が GNU と違うことがある
    (GNU でも時刻によって変わる)。
  - 書き込みのエラー (`error writing at offset N`) の後の動作は同じ (`EIO` ならセクタを飛ばして続け、それ以外は
    そのファイルを打ち切る)。
- **テープ装置**: Linux の文字デバイスでは GNU と同じく先に `MTIOCTOP` (`MTREW`) で巻き戻しを試す
  (要求の番号の値が分かっている x86・x86-64・ARM・AArch64 だけ。それ以外は `lseek` だけ)。
- **macOS**: `O_DIRECT` は無く (GNU も使わない)、`fdatasync` の代わりに `fcntl (F_FULLFSYNC)` で装置のキャッシュまで
  送り、失敗したら `fsync` する (GNU は `fsync` だけ)。
- **Windows** (Unix の動作を近似する):
  - 同期は `FlushFileBuffers` (`File::sync_all`)。ディスク上のファイル以外では何もしない。直接 I/O は使わない。
  - IO ブロックの大きさは `st_blksize` が無いので gnulib の `DEV_BSIZE` の既定値 (4096)。
  - `-f` は、通常のファイルが読み込み専用の属性のためにアクセス拒否で開けなかった場合だけ属性を外して開き直す
    (ディレクトリや ACL による拒否はそのままのエラー)。`wipesync` のディレクトリの同期はしない。
  - 標準出力 (`-`) の種類は `GetFileType` で判断し、コンソール・`NUL` (`FILE_TYPE_CHAR`) とパイプは `invalid file type`。
    追記モードの検査は無い。
  - 空き容量が無いことは `ERROR_DISK_FULL`・`ERROR_HANDLE_DISK_FULL` で判断する。ハンドルを閉じるときのエラーは報告しない。
- **閉じた標準出力**: `shred - >&-` は GNU と同じく `-: fcntl failed: Bad file descriptor`。
- **`O_CLOEXEC`**: Unix では std が開くファイルに `O_CLOEXEC` を付ける (動作には影響しない)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`shred (fast-shell) <バージョン>`)。`Usage:` の行のプログラム名は
  常に `shred` (GNU は起動時の名前)。メッセージの翻訳には対応しない。
