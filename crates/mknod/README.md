# mknod

ブロック・キャラクタ特殊ファイルや FIFO を作る。GNU coreutils 9.4 の `mknod` と互換。

## 使い方

```
mknod [OPTION]... NAME TYPE [MAJOR MINOR]
```

| TYPE | 作るもの |
|---|---|
| `b` | ブロック特殊ファイル (`MAJOR MINOR` が必要) |
| `c`, `u` | キャラクタ特殊ファイル (`MAJOR MINOR` が必要) |
| `p` | FIFO (`MAJOR MINOR` は指定しない) |

GNU と同じく `TYPE` は先頭の 1 文字だけを見る (`block`・`character`・`pipe` も使える)。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-m`, `--mode=MODE` | 権限を `MODE` にする (既定は `a=rw` から umask を除いたもの) |
| `-Z` | SELinux のコンテキストを既定の型にする (SELinux に対応しないため何もしない) |
| `--context[=CTX]` | `-Z` と同じ。`CTX` を指定すると警告を表示して無視する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- `MODE` は chmod と同じ形式で、mkfifo と同じ処理 (`fsh_common::modechange`。`a=rw` (0666) に適用し、
  `ugoa` を省いた変更には umask が掛かる)。解釈できなければ `mknod: invalid mode`、権限以外のビットが
  含まれれば `mknod: mode must specify only file permission bits` で終了コード 1。GNU と同じく、
  この検査はオペランドの数の検査より先に行う (`mknod -m foo` は `invalid mode`)。
- `-m` を指定した場合は、作成後に `MODE` へ設定し直す (作成時の umask を打ち消す。gnulib の `lchmod`
  と同じ処理の `fsh_common::perm::lchmod`)。失敗すれば `cannot set permissions of 'NAME': 理由`。
- オペランドの数の検査は GNU と同じ: 2 つ目のオペランドが `p` で始まれば 2 つ、そうでなければ 4 つを求める。
  - 足りなければ `missing operand` (オペランドが無い場合) か `missing operand after 'LAST'`。
    オペランドが 2 つで 4 つを求める場合は `Special files require major and minor device numbers.` を続ける。
  - 多ければ `extra operand 'X'`。FIFO に 4 つ指定した場合は `Fifos do not have major and minor device numbers.` を続ける。
  - `b`・`c`・`u`・`p` 以外の `TYPE` は `invalid device type 'TYPE'`。
  - これらは `Try 'mknod --help' for more information.` を続けて終了コード 1。引用はロケールに従う
    (gnulib の `quote`。UTF-8 では ‘…’)。
- `MAJOR`・`MINOR` は GNU と同じく `xstrtoumax (s, NULL, 0, &n, "")` で解析する (`0x`・`0X` で始まれば
  16 進数、`0` で始まれば 8 進数、それ以外は 10 進数。前の空白は許し、`-`・後ろの文字・接尾辞は許さない)。
  `unsigned int` (GNU の `major_t`・`minor_t`) に収まらなければ `invalid major device number 'X'`・
  `invalid minor device number 'X'`。`makedev` の結果が `NODEV` (`(dev_t) -1`) なら
  `invalid device MAJOR MINOR` (引用しない)。どれも終了コード 1。
- Linux (glibc) では major・minor を 32 ビットずつ 64 ビットの `dev_t` に詰めるため、`NODEV` になるのは
  両方が `0xffffffff` の場合だけ。カーネルが受け付けない範囲 (major 4096 以上・minor 1048576 以上) は
  `mknod(2)` が失敗して `mknod: NAME: Invalid argument` になる (GNU と同じ)。
- 作成に失敗すれば `mknod: NAME: 理由` (GNU の `quotef`。必要な場合だけ引用し、`:` を含む名前も引用する)。
  デバイスファイルは通常 root でなければ作れない (`Operation not permitted`)。
- `--context=CTX` は GNU で SELinux・SMACK が無効な場合と同じく
  `mknod: warning: ignoring --context; it requires an SELinux/SMACK-enabled kernel` を
  オプションの解析中に表示し、処理を続ける。
- オプションの解析は GNU の `getopt_long` と同じ (`-m644`、`--mo 644`、オペランドの後ろの
  オプション、`--`、`POSIXLY_CORRECT`)。負の番号は `--` の後ろに置かないとオプションとみなされる。
- 書き込みに失敗したら `mknod: write error: ...` で終了コード 1 (`--help >/dev/full`、`--help >&-`)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- GNU は SELinux のために `libselinux` (と `libpcre2-8`) を動的リンクするが、fast-shell は読み込まない。

### 計測結果

hyperfine (`-N`、2000 回。毎回 `--prepare 'sh prep.sh'` で `f` を消す) による GNU coreutils 9.4 との比較
(Linux x86-64、4 コアの VM、root で実行)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `mknod f p` | 1.3 ms ± 0.3 | 1.3 ms ± 0.3 |
| `mknod -m 600 f p` | 1.3 ms ± 1.0 | 1.5 ms ± 0.5 |
| `mknod f c 1 3` | 1.4 ms ± 0.5 | 1.3 ms ± 0.3 |

差はばらつきの範囲内 (実行時間のほとんどがプロセスの起動と `--prepare` の影響)。

## GNU との差異

- **SELinux・SMACK**: 対応しない。有効なシステムでも、GNU で無効な場合と同じく `-Z` は何もせず、
  `--context=CTX` は上記の警告を表示して無視する (GNU は `CTX` を作成時のコンテキストに設定する)。
- **macOS**: GNU と同じく `makedev` は `(major << 24) | minor` を 32 ビットで計算する (major の上位
  24 ビットは捨てられ、0x1000000 以上の minor は major のビットに重なる)。結果が `-1` (`NODEV`。例: `255 0xffffff`)
  なら `invalid device`。カーネルが受け付けない番号は `mknod(2)` のエラーになる。
- **Windows**: 特殊ファイルも FIFO も無い。GNU は MinGW 向けに `mknod` を用意していない (gnulib にも
  代替が無い) ため、FIFO の場合の GNU の動作 (gnulib の `mkfifo` が `ENOSYS` で失敗する) に合わせ、
  どの `TYPE` でも `mknod: NAME: Function not implemented` を表示して終了コード 1。モード・オペランドの数・
  `MAJOR`・`MINOR` の検査は他のプラットフォームと同じく行う (umask は 0 とみなす)。
- **`lchmod`**: mkfifo の README の「`lchmod` の 2 段目の判定」と同じ (通常は違いが出ない)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `mknod:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`mknod (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
