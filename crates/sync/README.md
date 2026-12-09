# sync

キャッシュされた書き込みを永続的な記憶装置に反映する。GNU coreutils 9.4 の `sync` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| (なし) | システム全体を同期する (`sync ()`) |
| `-d`, `--data` | ファイルのデータだけを同期する (`fdatasync`)。ファイルの引数が必要 |
| `-f`, `--file-system` | ファイルを含むファイルシステムを同期する (`syncfs`) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- ファイルの引数が無ければ `sync ()` を呼ぶ (`-f` だけの場合も同じ)。`sync ()` の失敗は報告しない。
- ファイルの引数があれば、GNU と同じシステムコールを同じ順で呼ぶ (strace で確認)。
  1. `open (FILE, O_RDONLY | O_NONBLOCK)`。失敗したら `open (FILE, O_WRONLY | O_NONBLOCK)` で開き直す
     (読めないが書けるファイル)。両方失敗したら、読み込み用の `open` の errno で
     `sync: error opening 'FILE': ...` と報告する (例えば読めないディレクトリは、書き込み用の `open` の `EISDIR` でなく
     読み込み用の `open` の `EACCES` になる)。`O_NONBLOCK` は読み手の無い FIFO で待たないため。
  2. `fcntl (F_GETFL)`・`fcntl (F_SETFL)` で `O_NONBLOCK` を外す。失敗したら
     `couldn't reset non-blocking mode 'FILE': ...`。
  3. `fsync` (既定)・`fdatasync` (`-d`)・`syncfs` (`-f`)。失敗したら `error syncing 'FILE': ...`
     (FIFO や `/dev/null` の `fsync` は `Invalid argument`)。
  4. `close`。失敗したら `failed to close 'FILE': ...`。
- 失敗しても残りのファイルを続けて同期し、1 つでも失敗すれば終了コード 1。
- `-d` と `-f` を両方指定すると `sync: cannot specify both --data and --file-system`、`-d` でファイルが無ければ
  `sync: --data needs at least one argument` (どちらも終了コード 1。同時指定の誤りを先に報告する)。
  `--help`・`--version` はオプションを読んだ時点で処理するため、これらの誤りより優先する。
- エラーメッセージのファイル名の引用は gnulib の `quoteaf` (シェルの形式。C ロケールでは非 ASCII のバイトを
  `$'\343'` の形にする)。`POSIXLY_CORRECT` があれば最初のオペランド以降はオプションとみなさない。
- glibc の Linux では 32 ビットの環境でも 2 GiB を超えるファイルを開けるよう `open64` を使う
  (GNU は `_FILE_OFFSET_BITS=64` でビルドされ、`O_LARGEFILE` が付く)。
- `--help`・`--version` の書き込みに失敗したら `sync: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。

## 高速化の方法

処理は数回のシステムコールだけなので、起動処理を減らしている (`#![no_main]`。詳細は
[true の README](../true/README.md) を参照)。ファイルを開くのも std の `File` を経由せず `open` を直接呼ぶ
(GNU と同じフラグにするため。std は `O_CLOEXEC` を付ける)。

### 計測結果

hyperfine (`-N`、5000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM、ext4。他の作業と
並行して計測したため、ばらつきが大きい)。引数なしの `sync` はシステム全体を同期して他の作業の影響を大きく
受けるため、変更の無い小さなファイルを引数にして計測した。

| コマンド | GNU (平均 / 中央値) | fast-shell (平均 / 中央値) |
|---|---|---|
| `sync f` | 1.42 ms / 1.35 ms | 1.57 ms / 1.44 ms |
| `sync -d f` | 1.49 ms / 1.39 ms | 1.58 ms / 1.46 ms |
| `sync -f f` | 1.58 ms / 1.41 ms | 1.58 ms / 1.54 ms |
| `sync missing` (エラー) | 1.30 ms / 1.23 ms | 1.39 ms / 1.26 ms |

差は起動時間のばらつきの範囲内だが、0.05〜0.1 ms ほど遅い。Rust の実行ファイルが読み込んでいた
`libgcc_s.so` のコンストラクタの `cpuid` による (GNU は `libc.so` だけ。true の README を参照)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **macOS**: GNU と同じく `syncfs` が無いため、`-f` はファイルの引数があってもシステム全体の同期 (`sync ()`) になる。
  `-d` は libSystem の (ヘッダで宣言されていない) `fdatasync` を使う (GNU も gnulib の `fdatasync.m4` で
  宣言の無い `fdatasync` を使う)。`fsync` は `F_FULLFSYNC` を使わない (GNU と同じ)。
- **Windows**: GNU は Windows (MinGW) 向けにビルドできない (`sync ()` が無い) ため、次のように近似する。
  - 引数なし (と `-f`): 固定ドライブとリムーバブルドライブのボリューム (`\\.\C:` など) を読み書き用に開いて
    `FlushFileBuffers` する。管理者権限が無ければボリュームを開けず何もしない。`sync ()` と同じく失敗は報告しない
    (終了コード 0)。媒体の入っていないリムーバブルドライブでエラーのダイアログが出ないよう、その間は
    `SetErrorMode (SEM_FAILCRITICALERRORS)` にする。
  - ファイルの引数: `-d` の有無によらず `FlushFileBuffers` (gnulib の `fsync`・`fdatasync` と同じ)。gnulib は
    読み込み用に開いたハンドルの `FlushFileBuffers` が `ERROR_ACCESS_DENIED` で失敗すると成功とみなすため、
    GNU と同じ順 (読み込み用、書き込み用) では何も書き出せない。そこで読み書き用、読み込み用、書き込み用の順に
    開き、`ERROR_ACCESS_DENIED` は gnulib と同じく成功とみなす。ディレクトリも開ける
    (`FILE_FLAG_BACKUP_SEMANTICS`)。開けなければ読み込み用の `open` のエラーで `error opening` と報告する。
    読み書き用のハンドルを短い間持つため、その間に書き込みの共有を許さずに開こうとした他のプロセスは
    失敗する (`ERROR_SHARING_VIOLATION`) ことがある。
  - `O_NONBLOCK` の解除 (`couldn't reset non-blocking mode`) とハンドルを閉じる失敗 (`failed to close`) は無い。
    エラーメッセージの原因の文は Windows のエラーの文 (gnulib の `errno` への変換はしない)。
- **SIGPIPE**: `--help`・`--version` の出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`sync (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
