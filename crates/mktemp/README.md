# mktemp

一時ファイル・ディレクトリを安全に作り、その名前を出力する。GNU coreutils 9.4 の `mktemp` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-d`, `--directory` | ファイルではなくディレクトリを作る |
| `-u`, `--dry-run` | 何も作らず、名前だけを出力する (安全ではない) |
| `-q`, `--quiet` | 作成の失敗のメッセージを出さない |
| `--suffix=SUFF` | TEMPLATE の後ろに SUFF を付ける (SUFF は区切りを含められない) |
| `-p DIR`, `--tmpdir[=DIR]` | TEMPLATE を DIR からの相対で解釈する (DIR が無ければ `$TMPDIR`、それも無ければ `/tmp`) |
| `-t` | TEMPLATE を 1 つの要素として、`$TMPDIR`・`-p` の DIR・`/tmp` の順で最初にあるディレクトリに作る (非推奨) |
| `-V` | `--version` の別名 (ヘルプには載らない。GNU と同じ) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- TEMPLATE を省略すると `tmp.XXXXXXXXXX` で、`--tmpdir` を指定したものとみなす。TEMPLATE は 2 個以上指定できない
  (`too many templates`。`Try ...` 付き)。`-p` は引数が必須、`--tmpdir` は `--tmpdir=DIR` の形のときだけ引数を取る
  (`--tmpdir DIR` の DIR は TEMPLATE)。後のものが優先で、引数の無い `--tmpdir` は前の `-p DIR` を取り消す。
  空の DIR・空の `TMPDIR` は無いものとみなす。
- 接尾辞は `--suffix` の値、無ければ TEMPLATE の最後の `X` より後ろ。検査の順序とメッセージは GNU と同じ:
  1. `--suffix` があるのに TEMPLATE が `X` で終わらない: `with --suffix, template 'T' must end in X`
  2. 接尾辞が区切りを含む (gnulib の `last_component` で判定。末尾の `/` は最後の要素の一部なので `b/` は許される):
     `invalid suffix 'S', contains directory separator`
  3. 接尾辞の直前に連続する `X` が 3 個未満: `too few X's in template 'T'` (T は接尾辞を付けた後のもの)
  4. `-t` で TEMPLATE が区切りを含む: `invalid template, 'T', contains directory separator`
  5. `-p`・`--tmpdir` (TEMPLATE の省略を含む) で TEMPLATE が絶対パス: `invalid template, 'T'; with --tmpdir, it may not be absolute`
- ディレクトリと TEMPLATE は gnulib の `file_name_concat` と同じくつなぐ (`a//` と `x` は `a/x`、`/` と `/x` は `/./x`)。
- 接尾辞の直前の連続する `X` をすべて乱数の文字 (`a-z A-Z 0-9` の 62 文字、gnulib と同じ並び) に置き換えて作る。
  ファイルは `O_RDWR | O_CREAT | O_EXCL`・モード 0600、ディレクトリはモード 0700 で作る (umask が適用される)。
  `-u` は `lstat` して無ければ (`ENOENT`) その名前を出力する。名前が既にあれば (`EEXIST`) 別の名前で、
  gnulib と同じく 62³ (238328) 回まで試し、使い切ったら `File exists` で失敗する。
- 乱数は gnulib の `try_tempname_len` と同じ手順で、OS の乱数 (Linux は `getrandom (GRND_NONBLOCK)`、
  macOS は `getentropy`) から 64 ビットずつ取り、偏りの出ない範囲 (62¹⁰ の倍数未満) の値だけを使って 10 文字ずつ取り出す。
  OS の乱数を取れないとき (seccomp で `getrandom` が拒まれた等) は、gnulib と同じく前の値に時刻
  (`CLOCK_REALTIME` の秒・ナノ秒) と `clock ()` を `mix_random_values` で混ぜた値で続ける (偏りの検査はしない)。
  この処理は sort と共通 (`fsh_common::tempname`)。
- 作成の失敗は `failed to create file via template 'T': <エラー>` (`-d` では `directory`)。`-q` では表示しない。
- 名前の出力 (`>/dev/full`・`>&-` など) に失敗すると、作ったものを消して `write error: <エラー>` で失敗する
  (`-q` では表示しない)。`-u` のときは GNU の `close_stdout` と同じく `-q` でも表示する。
- SIGPIPE は GNU と同じく既定の扱いのまま (出力先のパイプの読み手が終了していればシグナルで終了し、
  作ったものは残る。SIGPIPE を無視した状態で起動すると `write error: Broken pipe` で、作ったものを消す)。
- `POSIXLY_CORRECT` のときは最初のオペランド以降をすべてオペランドとして扱う (`aXXX --suffix=b` は `too many templates`)。
- エラーメッセージの TEMPLATE・接尾辞は gnulib の `quote` と同じ形 (UTF-8 のロケールでは ‘…’、C ロケールでは
  非 ASCII のバイトを `\303` の形) で引用する。名前の出力はバイト列のまま。

## 高速化の方法

実行時間はほぼ起動時間とシステムコールだけなので、次のようにしている。

- 起動処理を減らす (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- システムコールを GNU と同じ最小限にする (`getrandom`・`openat`・`close`・`write`)。依存クレートは追加していない。

### 計測結果

hyperfine (`-N`、ウォームアップ 20 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の処理と同時に
動いているためばらつきが大きい)。「混雑」は、3 個の `X` で作れる名前の 95% (226796 個) が既にあるディレクトリに
`XXX` で作るもの (平均 20 回ほど名前を試す)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `mktemp -u -p DIR XXXXXXXXXX` (起動時間) | 1.2 ms ± 0.2 | 1.4 ms ± 0.3 |
| `mktemp -p DIR` (ファイルを作る) | 1.7 ms ± 0.4 | 1.9 ms ± 0.4 |
| `mktemp -d -p DIR` (ディレクトリを作る) | 1.5 ms ± 0.4 | 1.7 ms ± 0.4 |
| `mktemp -p DIR XXX` (混雑) | 1.8 ms ± 0.5 | 1.8 ms ± 0.5 |

作成から名前の出力までのシステムコールは GNU とほぼ同じ (`O_CLOEXEC` が付くことと、`-u` 以外で標準出力を
閉じた後に、終了時のフックがもう一度 `close` を呼ぶこと (`EBADF` で何も起きない) が違う)。
0.1〜0.2 ms の差は、Rust のバイナリが読み込んでいた `libgcc_s.so` のコンストラクタの `cpuid` の分
(true の README を参照)。
上の値は v0.1.0-alpha.2 での計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows** (Unix の動作を近似する):
  - `TMPDIR` も `-p` も無いときのディレクトリは `/tmp` ではなく `std::env::temp_dir()` (`GetTempPath2W`。`TMP`・`TEMP` など)。
    `TMPDIR` は Unix と同じく優先する。
  - ファイル名は GNU を Windows 向けにビルドした場合 (gnulib の `ISSLASH`・`FILE_SYSTEM_PREFIX_LEN`・
    `IS_ABSOLUTE_FILE_NAME`) と同じく扱う。区切りは `/` と `\` で、ドライブ名 (`C:`) は区切りの前の部分として扱う
    (`-t` の `C:aXXX` は区切りを含む扱い)。`-p` で絶対パスとみなすのは、ドライブ名の後が区切りで始まる TEMPLATE
    (`C:\aXXX`・`\aXXX`) だけで、`C:aXXX` はドライブごとのカレントディレクトリからの相対名なので絶対パスとしない。
    `-p` の `C:aXXX` は `DIR/C:aXXX` になり、NTFS では `DIR\C` の代替データストリームとして作られる (gnulib と同じ)。
    ディレクトリとの間に入れる区切りは `/`。
  - 権限 (0600・0700) は設定しない (作成者の既定の ACL になる)。ファイルは `CREATE_NEW` で作る。
  - OS の乱数は直接は取らず、標準ライブラリの `RandomState` (OS の乱数で初期化される SipHash の鍵) で、
    前の値・時刻・プロセス ID をハッシュした値を使う。
  - 同名のディレクトリがあってファイルの作成がアクセス拒否になった場合は、既にある名前として別の名前を試す。
  - ハンドルを閉じるときのエラーは報告しない。エラーの文言は OS のもの。
  - 非 UTF-8 (不正な UTF-16) の引数は U+FFFD に置き換わる。
- **閉じた標準出力**: GNU は `mktemp >&-` で作ったファイルを fd 1 で開く (その後閉じる)。fast-shell は起動時に
  fd 0〜2 を埋める (`fsh_common::stdfds`) ので fd 3 で開く。どちらも `write error: Bad file descriptor` で失敗し、作ったものを消す。
- **`O_CLOEXEC`**: Unix では std が開くファイルに `O_CLOEXEC` を付ける (動作には影響しない)。
- **ロケール**: インストールされていない UTF-8 のロケール名 (`LC_ALL=en_US.UTF-8` 等) でも UTF-8 として引用符を選ぶ
  (`fsh_common::locale`。GNU は C ロケールに戻る)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`mktemp (fast-shell) <バージョン>`)。`Usage:` の行のプログラム名は
  常に `mktemp` (GNU は起動時の名前)。メッセージの翻訳には対応しない。ヘルプ・バージョンの出力先の
  パイプの読み手が終了していたら、他のコマンドと同じく静かに終了コード 0 で終了する。
