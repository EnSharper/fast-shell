# mkfifo

名前付きパイプ (FIFO) を作る。GNU coreutils 9.4 の `mkfifo` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-m`, `--mode=MODE` | 権限を `MODE` にする (既定は `a=rw` から umask を除いたもの) |
| `-Z` | SELinux のコンテキストを既定の型にする (SELinux に対応しないため何もしない) |
| `--context[=CTX]` | `-Z` と同じ。`CTX` を指定すると警告を表示して無視する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- `MODE` は chmod と同じ形式 (8 進数 `644`、記号 `u=rw,go-w`・`a+X`・`o=u`・`=644` など)。
  gnulib の `mode_compile`・`mode_adjust` と同じ処理 (`fsh_common::modechange`) で、`a=rw` (0666) に適用する。`ugoa` を省いた
  変更 (`+x`・`=rw` 等) には umask が掛かる。解釈できなければ `mkfifo: invalid mode`、
  結果に権限以外のビット (set-user-ID・set-group-ID・sticky) が含まれれば
  `mkfifo: mode must specify only file permission bits` で、FIFO を作らずに終了コード 1。
- `-m` を指定した場合は、作成後に `MODE` へ設定し直す (作成時に掛かる umask を打ち消す。
  GNU の `lchmod`。`fsh_common::perm::lchmod`)。gnulib の `lchmod` と同じ順に、`fchmodat(..., AT_SYMLINK_NOFOLLOW)`、
  (Linux では) `O_PATH` の記述子の stat (std の `metadata`。statx・fstat64) で確かめてからの
  `/proc/self/fd/N` の `chmod`、`readlink` で確かめてからの `chmod` を試す。シンボリックリンクにすり替えられていれば
  `Operation not supported` で失敗する。設定できなければ `cannot set permissions of 'NAME': 理由`。
- 複数の `NAME` は順に作る。作れないものがあれば `mkfifo: cannot create fifo 'NAME': 理由` を
  表示して残りを続け、終了コード 1。オペランドが無ければ `missing operand` (モードの検査より先)。
- `--context=CTX` は GNU で SELinux・SMACK が無効な場合と同じく
  `mkfifo: warning: ignoring --context; it requires an SELinux/SMACK-enabled kernel` を
  オプションの解析中に表示し、処理を続ける。
- オプションの解析は GNU の `getopt_long` と同じ (`-m644`、`--mo 644`、オペランドの後ろの
  オプション、`--`、`POSIXLY_CORRECT`)。
- ファイル名はシェルに貼り付けられる形で引用する (GNU の `quoteaf`)。
- 書き込みに失敗したら `mkfifo: write error: ...` で終了コード 1 (`--help >/dev/full`、`--help >&-`)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- GNU は SELinux のために `libselinux` (と `libpcre2-8`) を動的リンクするが、fast-shell は読み込まない。

### 計測結果

hyperfine (`-N`、2000 回。毎回 `--prepare 'rm -f f'`) による GNU coreutils 9.4 との比較
(Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `mkfifo f` | 1.4 ms ± 0.4 | 1.5 ms ± 0.7 |
| `mkfifo -m 600 f` | 1.4 ms ± 0.5 | 1.4 ms ± 0.4 |

差はばらつきの範囲内 (実行時間のほとんどがプロセスの起動)。

## GNU との差異

- **SELinux・SMACK**: 対応しない。有効なシステムでも、GNU で無効な場合と同じく `-Z` は何もせず、
  `--context=CTX` は上記の警告を表示して無視する (GNU は `CTX` を作成時のコンテキストに設定する)。
- **Windows**: FIFO が無いため、GNU を MinGW でビルドした場合 (gnulib の `mkfifo` が `ENOSYS` で
  失敗する) と同じく、各 `NAME` について `mkfifo: cannot create fifo 'NAME': Function not implemented`
  を表示して終了コード 1。`-m` の解析と検査は他のプラットフォームと同じく行う (umask は 0 とみなす)。
- **`lchmod` の 2 段目の判定**: gnulib は `readlinkat (fd, "")` でシンボリックリンクかを調べるが、
  新しいカーネル (6.18 で確認) はシンボリックリンクでない記述子にも EINVAL ではなく ENOENT を返すため、
  常に 3 段目 (`readlink` と `chmod`) へ進む。fast-shell は glibc の `fchmodat` と同じく記述子の stat で
  調べるので、2 段目で完結する。どちらも glibc 2.32 以降では 1 段目で完結するため、通常は違いが出ない。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `mkfifo:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`mkfifo (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
