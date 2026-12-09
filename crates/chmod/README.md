# chmod

ファイルのモード (権限) を変える。GNU coreutils 9.4 の `chmod` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-c`, `--changes` | 変更したファイルだけ表示する |
| `-f`, `--silent`, `--quiet` | ほとんどのエラーメッセージを表示しない (終了コードは変わらない) |
| `-v`, `--verbose` | 処理したすべてのファイルについて表示する |
| `--no-preserve-root` | `/` を特別に扱わない (既定) |
| `--preserve-root` | `-R` で `/` を処理しようとしたら止める |
| `--reference=RFILE` | `RFILE` のモードにする (`RFILE` がシンボリックリンクなら辿る) |
| `-R`, `--recursive` | ディレクトリの中も再帰的に変える |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- `MODE` は 8 進数 (`644`・`00755`) か記号 (`u=rw,go-w`・`a+X`・`o=u`・`+t`・`=644` 等)。
  gnulib の `mode_compile`・`mode_adjust` と同じ処理 (`fsh_common::modechange`) で、`ugoa` を省いた
  変更 (`+x`・`=rw` 等) には umask が掛かる。ディレクトリでは、8 進数が 4 桁以下なら set-user-ID・
  set-group-ID を保つ (`chmod 755 dir` は set-group-ID を消さず、`chmod 00755 dir` は消す)。
- GNU と同じく `chmod -w file` のような `-` で始まるモードを受け付ける。モードの文字
  (`rwxXstugoa,+=` と `0`〜`7`) を含むオプションは、**その引数全体**がモードになる (複数あれば `,` で
  つなぐ)。そのため `-Rw` は `-R` と `-w` ではなく、不正なモード `-Rw` になる。この形で指定したとき
  だけ、umask のために期待どおりにならなかったファイルを `chmod: f: new permissions are r--rw-rw-, not r--r--r--`
  と警告して終了コード 1 にする。
- エラーの順序と文面は GNU と同じ: オプションのエラー、`cannot combine mode and --reference options`、
  `missing operand` (モードがオペランドなら `missing operand after 'MODE'`)、
  `failed to get attributes of 'RFILE': 理由`、`invalid mode: 'MODE'`。
- 処理できなかったファイルは `cannot access 'F': 理由`・`changing permissions of 'F': 理由`・
  `cannot read directory 'D': 理由`・`cannot operate on dangling symlink 'L'` を表示して残りを続け、
  終了コード 1。
- `-c`・`-v` の表示は GNU と同じ (`mode of 'F' changed from 0644 (rw-r--r--) to 0755 (rwxr-xr-x)`、
  `mode of 'F' retained as ...`、`failed to change mode of 'F' from ...`、
  `neither symbolic link 'L' nor referent has been changed`、`-v` で処理できなかったファイルの
  `'F' could not be accessed`)。特殊なビットを含む変更では、カーネルが黙って落としたかを確かめるため
  変更後のモードを読み直す。
- ファイル名はシェルに貼り付けられる形で引用する (GNU の `quoteaf`・`quotef`)。

### シンボリックリンクと走査 (`-R`)

GNU が使う gnulib の fts (`FTS_PHYSICAL | FTS_COMFOLLOW`) と同じ扱いにする。走査は共通の
[`fsh_common::fts`](../fsh-common/src/fts/mod.rs) (chown・rm・du などと共用) で行い、木の中の
ファイルのモードの変更は `fsh_common::perm::fchmodat_nofollow` で行う。

- コマンドラインのシンボリックリンクは辿る (参照先のモードを変え、`-R` なら参照先のディレクトリの中も
  処理する)。走査中に見つけたシンボリックリンクは辿らず、リンク自体の権限も変えない。
- ディレクトリは**モードを変えてから**開いて読む (fts の pre-order の訪問と同じ)。読み込みの権限を
  落とすと `cannot read directory`、実行の権限を落とすと中のファイルで `cannot access` になるのも同じ。
- 中のファイルはディレクトリの記述子からの相対名で `fstatat (AT_SYMLINK_NOFOLLOW)` し、
  `chmod` もシンボリックリンクを辿らない形で行う (Linux では `fchmodat2 (AT_SYMLINK_NOFOLLOW)`。
  古いカーネル (`ENOSYS`) や seccomp で拒まれる環境 (`EPERM`) では、`O_PATH | O_NOFOLLOW` の記述子の
  `fstat` でリンクでないことを確かめてから `/proc/self/fd/N` を `chmod` し、以降は fchmodat2 を使わない。
  `/proc` も使えなければ GNU 9.4 と同じ `fchmodat (..., 0)`。macOS では `fchmodat (AT_SYMLINK_NOFOLLOW)`)。
  サブディレクトリは `O_NOFOLLOW` で開く。走査中のすり替えでディレクトリの外のファイルを変えない。
  表示の名前は `ディレクトリ/名前` で、コマンドラインの名前の末尾の `/` は 1 つに
  まとめる (`d///` → `d/`、`d/x`)。
- 順序は `readdir` の順。fts と同じく 100000 項目ずつ読んで処理し (巨大なディレクトリでもメモリを
  使い切らない)、10000 項目を超える区切りは (tmpfs・NFS・CIFS 以外では) i-node 番号の順に並べ替える。
- 深い階層でも再帰しない。開いておくディレクトリは `RLIMIT_NOFILE` の 4 分の 1 (2〜64 個) までにし、
  それでも記述子が足りなければ (`EMFILE`・`ENFILE`) 浅いディレクトリを閉じて開き直す
  (`ulimit -n 10` でも深い木を処理できる)。閉じた祖先へは `..` で戻り、デバイスと i-node 番号を
  確かめる (違えば GNU と同じく `fts_read failed` で止める)。
- `--preserve-root` では、`/` と同じデバイス・i-node 番号のディレクトリを
  `it is dangerous to operate recursively on '/'` (別名なら `... on 'X' (same as '/')`) と
  `use --no-preserve-root to override this failsafe` を表示して飛ばす。
- 祖先と同じディレクトリ (バインドマウントの輪) は `WARNING: Circular directory structure.` を表示して
  中へ進まない。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- 走査は fts の汎用の処理 (項目ごとの構造体の確保、`FTSENT` の連結リスト) を使わず、
  ディレクトリごとに名前を 1 つのバッファに読み込んで、記述子からの相対名で処理する。
  システムコールは GNU と同じ (ファイルごとに `fstatat` と `fchmodat2` が 1 回ずつ) か少ない
  (GNU の fts はディレクトリごとに `fcntl` で記述子を複製する)。ただし fchmodat2 が使えない環境
  (Linux 6.6 未満や、seccomp で拒まれる場合) では、走査中のすり替えを防ぐ代わりに `chmod` 1 回につき
  4 回程度 (`openat (O_PATH)`・`fstat`・`chmod`・`close`) になる。
- 実行時間のほとんどはファイルごとの `fstatat`・`fchmodat` (カーネルの処理) で、GNU と同程度になる。
  GNU と同じくモードが変わらないファイルにも `fchmodat` を呼ぶ (ctime の更新や、所有者でない場合の
  エラーを GNU と同じにするため)。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM、ext4)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `chmod -R u+w t` (100 ディレクトリ × 1000 ファイル) | 232.7 ms ± 18.4 | 214.3 ms ± 16.6 |
| `chmod -R go-w,a+rX t` (同上) | 228.5 ms ± 10.4 | 220.4 ms ± 12.2 |
| `chmod -Rv u+w t > /dev/null` (同上) | 243.4 ms ± 21.0 | 254.4 ms ± 29.5 |
| `xargs -a list chmod 644` (10000 ファイル) | 26.6 ms ± 5.9 | 24.0 ms ± 5.5 |
| `xargs -a list chmod -v 644 > /dev/null` (10000 ファイル) | 30.6 ms ± 6.8 | 23.3 ms ± 4.0 |
| `chmod 644 one` (`-N`、2000 回) | 1.4 ms ± 0.5 | 1.5 ms ± 0.6 |
| `chmod -v u+x,go=rx one` (`-N`、2000 回) | 1.5 ms ± 0.4 | 1.4 ms ± 0.4 |

`-R` はほとんどがシステム時間 (`-R u+w t` で GNU 216 ms、fast-shell 203 ms) で、差はばらつきの範囲内。
ユーザー時間は fast-shell のほうが少ない (`-R u+w t` で GNU 15.6 ms、fast-shell 8.8 ms)。

## GNU との差異

- **Windows**: モードのビットが無いため、読み込み専用の属性で近似する。
  - 現在のモードは、読み込み専用なら `r--r--r--` (ディレクトリは `r-xr-xr-x`)、そうでなければ
    `rw-rw-rw-` (ディレクトリは `rwxrwxrwx`) とみなす。シンボリックリンクは `rwxrwxrwx`。
  - 新しいモードに所有者の書き込み (`u+w`) が無ければ読み込み専用にし、あれば外す。それ以外の
    ビット (実行・グループ・その他・特殊なビット) は無視する (`-v` の表示は計算したモードのまま)。
  - 属性はファイルを開いたハンドルで読み書きする (コマンドラインのシンボリックリンクは参照先を変える)。
    そのため、ほかのプロセスが共有を許さずに開いているファイルでは共有違反で失敗しうる。走査中の項目も
    リンクを辿って開く (シンボリックリンクは `stat` の時点で飛ばすので、違いが出るのはすり替えの競合の
    ときだけ)。
  - umask は 0 とみなす。走査の順序は `std::fs::read_dir` の順で、シンボリックリンク (ジャンクション
    を含む) は辿らない。`--preserve-root` の `/` の判定と、輪の検出は行わない。
- **輪の検出**: GNU の fts は輪を遅れて検出する (`cycle_check`) ため、警告するディレクトリが
  fast-shell (祖先と同じディレクトリに入る時点で検出する) と異なることがある。
- **出力の順序**: GNU と同じく、エラーメッセージを表示する前に溜めた `-c`・`-v` の出力を書き出す。
  バッファの大きさが異なるため、標準出力と標準エラーを同じ所へ向けたときの途中の混ざり方は異なりうる
  (最終的な内容は同じ)。
- **ロケール**: インストールされていない UTF-8 のロケール名 (`LC_ALL=en_US.UTF-8` 等) でも UTF-8 として
  引用符 (`‘…’`) と非 ASCII のファイル名の表示を選ぶ (GNU は `setlocale` に失敗して C になる)。
- **SIGPIPE**: `-c`・`-v` の出力先のパイプが閉じられた場合、シグナルで終了せず静かに処理を続ける
  (終了コードはモードの変更の結果だけで決まる)。そのため結果が異なる: `chmod -Rv 600 big | head -1` は、
  GNU は SIGPIPE で途中で止まる (12000 項目の木で 117 ファイルだけ変えた) が、fast-shell はすべての
  ファイルのモードを変える。
- **走査中のすり替え**: `-R` で `stat` した後、`chmod` する前に項目がシンボリックリンクへすり替えられた
  場合、GNU 9.4 はリンクを辿って参照先 (`/etc/shadow` 等) のモードを変えてしまうが、fast-shell は
  変えない (Linux では `changing permissions of 'X': Operation not supported` で失敗、macOS ではリンク自体の
  権限を変える。上流の GNU 9.5 と同じ考え方)。すり替えの競合が起きたときだけの違いで、
  通常の結果は同じ。
- **標準出力を複製できない場合**: `-c`・`-v` で標準出力の記述子の複製 (`dup`) が `EMFILE` などで
  失敗した場合 (fast-shell だけで起きる)、表示を捨てて処理を続け、最後に `write error: 理由` で
  終了コード 1。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `chmod:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`chmod (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
