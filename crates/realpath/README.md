# realpath

ファイル名を、シンボリックリンク・`.`・`..`・連続する `/` を含まない絶対パスにして出力する。
GNU coreutils 9.4 の `realpath` と互換。

パスの正規化 (gnulib の `canonicalize_filename_mode`) はこのクレートのライブラリ
(`src/canon.rs`) にあり、[readlink](../readlink/README.md) の `-f`・`-e`・`-m` と共有する。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-e`, `--canonicalize-existing` | すべての要素が存在しなければならない |
| `-m`, `--canonicalize-missing` | 要素が存在しなくてもよい (ディレクトリでなくてもよい) |
| `-L`, `--logical` | `..` をシンボリックリンクより先に (字面で) 解決する |
| `-P`, `--physical` | シンボリックリンクを現れた順に解決する (既定) |
| `-q`, `--quiet` | ほとんどのエラーメッセージを表示しない |
| `--relative-to=DIR` | DIR からの相対パスを出力する |
| `--relative-base=DIR` | DIR の下にあるファイルだけを相対パスにし、それ以外は絶対パスを出力する |
| `-s`, `--strip`, `--no-symlinks` | シンボリックリンクを解決しない |
| `-z`, `--zero` | 各行を改行ではなく NUL で終える |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- 既定は最後の要素以外が存在しなければならない (`CAN_ALL_BUT_LAST`)。`-e`・`-m` は最後に指定したものが有効。
  `-L`・`-P`・`-s` も最後に指定したものが有効 (`-L` は字面で正規化した結果から、もう一度シンボリックリンクを
  解決する。GNU の `realpath_canon`)。
- 正規化は gnulib の `canonicalize.c` をそのまま移植している。要素を 1 つずつ足して `readlink` し、
  末尾の `/`・`/.` や `/..` が続く位置では `faccessat` で検索できるディレクトリかを確かめる。
  21 個目以降のシンボリックリンクでは (親ディレクトリ, 残りの名前) の組を記録し、2 度目なら
  `Too many levels of symbolic links` (`-m` ならそのリンクを解決せずに続ける)。`//` は `/` と同じ根として扱う。
  `-s` では途中の要素を調べず、最後の要素だけ存在を確かめる (GNU と同じく、`-s x/y` は `x` が無くても成功する)。
- `--relative-base` だけなら `--relative-to` も同じ値になる。両方を指定して `--relative-to` が
  `--relative-base` の下に無ければ、どちらも使わず絶対パスを出力する (GNU と同じ)。`-e` なら
  両者がディレクトリでなければ `realpath: DIR: Not a directory`。これらのエラーは `-q` でも表示し、終了コード 1。
- エラーメッセージ (`realpath: FILE: No such file or directory` 等。ファイル名の引用は
  `fsh_common::quote`)、空の引数 (`''` で ENOENT)、終了コード (1 つでも失敗すれば 1) は GNU と同じ。
  `POSIXLY_CORRECT` ならオペランドの後ろのオプションもオペランドとして扱う。
- 書き込みに失敗したら `realpath: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。

## 高速化の方法

GNU は引数ごとに `getcwd` を呼び、すべての要素を `readlink` する (`/usr/share/doc/x` なら 4 回)。
本実装は結果とエラーを GNU と同じにしたまま、次のようにシステムコールを減らしている。

- 現在のディレクトリは最初の 1 回だけ求める。
- 後ろに要素が続く位置 (ディレクトリとして使われる位置) の `readlink` の結果と、`faccessat` で
  検索できるディレクトリだと確かめた結果を覚えておき、同じパスでは呼び直さない。最後の要素は毎回調べる。
  `find /usr -print0 | xargs -0 realpath` のような同じ親ディレクトリを持つ多数の引数では、
  `readlink` の回数が GNU の約 1/5 になる (`/usr` の先頭 1500 件で GNU 8856 回、本実装 1601 回)。
- `readlink` が `EINVAL` (シンボリックリンクでない) 以外で失敗した位置では、GNU が続けて行う
  `faccessat` を省く (同じパスなので同じ `errno` で失敗する)。ただし `faccessat` は末尾に `/` を足して
  調べるので、足すと `PATH_MAX` に届く長さのパスでは (`File name too long` に変わりうるため) 省かない。
- glibc の `faccessat (AT_EACCESS)` (`faccessat2`) の代わりに、実 ID と実効 ID が等しければ `access` を使う
  (glibc の `euidaccess` と同じ考え方。ID の比較は最初の 1 回だけ)。結果は同じ。
- 出力は 64 KiB のバッファにまとめて書く。起動処理を減らしている (`#![no_main]`。詳細は
  [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の処理と同時に動いているため
ばらつきが大きい)。`list0` は `find /usr -print0` の出力 (107,475 件。xargs は 47 回に分けて起動する)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `xargs -0 -a list0 realpath -q` | 387.8 ms ± 38.0 | 242.0 ms ± 37.8 |
| `xargs -0 -a list0 realpath -q --relative-to=/usr/share` | 421.0 ms ± 52.9 | 248.1 ms ± 27.8 |
| `xargs -0 -a list0 realpath -s` | 195.4 ms ± 14.5 | 231.2 ms ± 30.0 |
| `realpath .` (`-N`、1000 回) | 1.2 ms ± 0.2 | 1.3 ms ± 0.2 |

- 既定 (`-P`) と `--relative-to` は約 1.6〜1.7 倍速い。
- `-s` は最後の要素の `access` だけなので減らせるシステムコールが無く、起動 (`libgcc_s.so` のコンストラクタの `cpuid` と
  バイナリの大きさ) と、引数を `OsString` に複製する分 (1 引数ごとに 1 回の確保) だけ GNU より遅い。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **ファイルシステムの変更との競合**: 同じ実行の中では、ディレクトリとして使われる位置の `readlink` の結果を
  覚えておくため、実行中に別のプロセスがその位置をシンボリックリンクに置き換えたりした場合の結果は
  GNU と異なることがある (GNU も要素ごとに別のシステムコールで調べるので、競合のない結果は保証しない)。
- **Windows**: gnulib の Windows 向けの処理に倣い、`/` と `\` を区切りとし、`C:\`・`\\server\` を根とする
  (`\\server\share` の `share` は通常の要素として扱う)。`C:foo` (ドライブからの相対パス) はそのドライブの
  現在のディレクトリから絶対パスにする。シンボリックリンクとジャンクションを解決し (`\\?\` は取り除く)、
  出力の区切りは `\` にする。`std::fs::canonicalize` (`\\?\` の付いたパスを返し、すべての要素が存在
  しなければならない) は使わない。ループの検出に使う i ノード番号の代わりに、親ディレクトリの
  `canonicalize` の結果のハッシュを使う。エラーメッセージは OS の文言になる。`--relative-base` に
  ドライブや UNC の根 (`C:\`・`\\server\`) を指定した場合は、その下のパスをすべて配下として扱う
  (GNU の `path_prefix` は `/` で始まる根しか想定していない)。
- **メモリを使い切る入力**: `ln -s la/.. la; realpath la` のように解決するたびに名前が伸びるリンクは、
  GNU と同じく止まらない。メモリを使い切ったとき、GNU は `realpath: memory exhausted` で終了コード 1、
  本実装は Rust のメモリ確保の失敗 (`memory allocation of N bytes failed`) で abort する (シグナルで終了し、
  シェルでは終了コード 134)。readlink の `-f`・`-e`・`-m` も同じ。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`realpath (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
