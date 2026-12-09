# stdbuf

標準入出力のバッファリングを変えてコマンドを実行する。GNU coreutils 9.4 の `stdbuf` と互換。
COMMAND の中でバッファリングを変えるのは、同梱の共有ライブラリ [libstdbuf](../libstdbuf/README.md) が行う。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-i MODE`, `--input=MODE` | 標準入力のバッファリング (`0` かバイト数。`L` はエラー) |
| `-o MODE`, `--output=MODE` | 標準出力のバッファリング (`L`・`0`・バイト数) |
| `-e MODE`, `--error=MODE` | 標準エラーのバッファリング (`L`・`0`・バイト数) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- MODE が `L` なら行ごと、`0` ならバッファリングしない、それ以外は数値 (`KB` 1000、`K`・`KiB` 1024、
  `MB`・`M`・`MiB`、… `Q` までの接尾辞。gnulib の `xstrtoumax` の `"EGkKMPQRTYZ0"`) のバイト数の
  バッファで全体をバッファリングする。先頭の空白は読み飛ばす (`-o ' 5'` は 5)。
- GNU と同じく MODE は指定されたときにすぐ検査するので、引数の順に最初の誤りが表示される
  (`stdbuf -oX --help` は `invalid mode`、`stdbuf --help -oX` はヘルプ)。同じストリームを複数回指定したら後のものが有効。
  - 不正な値: `stdbuf: invalid mode 'X'` (終了コード 125)。値があふれた場合 (`16E` 等。32 ビットの
    ターゲットでは `size_t` を超える値も) は `: Value too large for defined data type`、数字列そのものが
    あふれて後ろに不正な接尾辞がある場合 (`99999999999999999999X`) は `: Numerical result out of range` が付く (GNU と同じ)。
  - `-i` の値が `L` で始まる: `line buffering stdin is meaningless` と `Try ...` (125)。
- 短いオプションは `"+i:o:e:"` なので、`POSIXLY_CORRECT` に関わらず最初のオペランド以降はすべて COMMAND と ARG。
- COMMAND が無ければ `missing operand`、MODE の指定が 1 つも無ければ `you must specify a buffering mode option`
  (どちらも `Try ...` を続けて 125)。

## 動作

1. 指定された MODE を環境変数 `_STDBUF_I`・`_STDBUF_O`・`_STDBUF_E` に置く (値は `L` か 10 進数のバイト数)。
2. `libstdbuf.so` を次の順に探す (GNU の `set_program_path` と `PKGLIBEXECDIR` に当たる)。
   1. `argv[0]` に `/` があればそのディレクトリ。
   2. 実行ファイルの実体 (`/proc/self/exe`。macOS はシンボリックリンクを辿った実体) のディレクトリ (分からず、`argv[0]` に `/` も無ければ、GNU と同じく `PATH` から `argv[0]` を探す)。
   3. 実行ファイルの実体のディレクトリの `../libexec/fast-shell`。

   見つからなければ `stdbuf: failed to find 'libstdbuf.so'` で 125。
   見つけたパスが相対パス (`./stdbuf` で起動した場合等) なら、作業ディレクトリを前に付けて絶対パスにする。
   パスに `LD_PRELOAD` の区切り文字 (空白と `:`。macOS の `DYLD_INSERT_LIBRARIES` は `:`) があれば、
   `stdbuf: cannot preload 'PATH': the path contains a space or ':'` (macOS は `the path contains ':'`) で 125。
3. `LD_PRELOAD` (macOS は `DYLD_INSERT_LIBRARIES`。あわせて `DYLD_FORCE_FLAT_NAMESPACE=y`) に、見つけたパスを
   (既に値があれば `:` で区切って後ろに。空の値でも `:` を付ける) 加える。変えるのは stdbuf 自身と COMMAND の環境だけ。
4. COMMAND を `execvp` で実行する。実行できなければ `failed to run command 'CMD': <理由>` で、見つからなければ 127、
   それ以外は 126。起動時に閉じていた標準入出力は GNU と同じく閉じたまま COMMAND に渡す。

- `--help`・`--version` の書き込みに失敗したら `stdbuf: write error: ...` で 125。標準エラーへの書き込みに
  失敗していたら終了コードを 125 にする (GNU の `close_stdout`)。
- GNU と同じく、COMMAND が自分でバッファリングを変える場合 (`tee` 等) や stdio を使わない場合 (`cat`・`dd` 等) は効果が無い。

## 高速化の方法

実行時間はほぼ起動時間なので、起動処理を減らしている。

- `#![no_main]` で Rust の標準の起動処理を省く (詳細は [true の README](../true/README.md) を参照)。
  標準の起動処理は SIGPIPE を無視に変え、それが `exec` した COMMAND に引き継がれてしまう点でも、省く必要がある
  (`--help` 等を出力するときだけ SIGPIPE を無視する)。
- `argv[0]` に `/` があってそこに `libstdbuf.so` があれば、実行ファイルの実体 (`/proc/self/exe`) は調べない。
- COMMAND に読み込ませる `libstdbuf.so` は、release ビルドでは `no_std` で約 5.5 KB (GNU は約 14 KB)。
  依存は `libc.so` だけで、COMMAND の起動時間はほとんど増えない。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `stdbuf -oL /usr/bin/true` | 1.7 ms ± 0.2 | 1.9 ms ± 0.3 |
| `stdbuf -o0 -e0 -i0 /usr/bin/seq 1000` | 1.8 ms ± 0.2 | 1.9 ms ± 0.3 |
| `stdbuf -oL /usr/bin/seq 10000` | 2.1 ms ± 0.2 | 2.2 ms ± 0.3 |
| `env _STDBUF_O=L LD_PRELOAD=<libstdbuf.so> /usr/bin/true` (ライブラリの読み込みだけ) | 1.8 ms ± 0.2 | 1.7 ms ± 0.1 |

stdbuf 本体は `true`・`nohup` と同じく、`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均で 0.1〜0.2 ms ほど遅い
(差はばらつきと同程度)。COMMAND に読み込ませるライブラリの分は GNU と同等。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows**: 実行中のプログラムに共有ライブラリを読み込ませる仕組みが無いため対応しない (GNU も対応していない)。
  引数は同じく検査し、その後で `stdbuf: changing the buffering of standard streams is not supported on this platform`
  と表示して 125 で終了する。
- **macOS**: ライブラリのファイル名は `libstdbuf.dylib` (GNU は macOS でも `libstdbuf.so` の名前で探す)。
  見つからないときのメッセージもこの名前になる。SIP が有効だと、システムのプログラム (`/bin`・`/usr/bin` 等) では
  `DYLD_INSERT_LIBRARIES` が取り除かれて効果が無い (GNU も同じ)。macOS では、libstdbuf の初期化関数が動くことを
  CI のテスト (stdbuf 自身に読み込ませる。debug では std にリンクした版) で、配布する no_std 版が stdbuf 経由で
  読み込まれることを release ワークフローの smoke テスト (同梱の `true`・`printenv` に読み込ませる) で確かめている。
- **ライブラリの探し方**: GNU はインストール先 (`PKGLIBEXECDIR`、例 `/usr/libexec/coreutils`) を固定で持つ。
  本実装は代わりに、実行ファイルの実体のディレクトリと、その `../libexec/fast-shell` を探す (上の「動作」を参照)。
- **プログラム名**: GNU のメッセージは `argv[0]` をそのまま表示する (`/usr/bin/stdbuf: ...`)。本実装は常に `stdbuf` と表示する。
- **SIGPIPE**: `--help` 等の出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **ライブラリのパスの区切り文字**: ld.so は `LD_PRELOAD` を空白と `:` で区切る (dyld は `:`) ため、
  これらを含むパスのライブラリは読み込めず、区切られた断片が別のライブラリ (システムのライブラリパスや相対パス) として
  開かれてしまう。GNU は検査せずにそのまま COMMAND を実行するが、本実装は 125 でエラーにする (上の「動作」を参照)。
  空白を含むディレクトリに展開した配布物の stdbuf は使えないので、空白の無い場所に置く。
- **相対パス**: GNU は見つけたパスをそのまま渡すので、相対パスのとき、COMMAND やその子孫が cd した先で別のファイルを
  読み込み得る。本実装は絶対パスにして渡す。
- **32 ビットの COMMAND**: GNU と同じく、stdbuf と異なるアーキテクチャ (64 ビットの OS で i686 の stdbuf を使う等) の
  COMMAND には読み込めない (ld.so が `wrong ELF class` を表示して無視する)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。

## 既知の事項

- ライブラリ名を GNU に合わせて `libstdbuf` にするため、クレート `libstdbuf` のライブラリ名は `stdbuf` で、
  stdbuf の実行ファイルと同じ名前になる。このため cargo が次の警告を出す (ビルドとテストには影響しない。cargo#6313)。
  - Windows: `output filename collision at .../stdbuf.pdb` (実行ファイルと空の DLL が同じ名前の pdb を作り、
    `target/<profile>/stdbuf.pdb` にはどちらかが残る)。
  - `cargo doc --workspace`: ライブラリと実行ファイルのドキュメントの出力先 (`target/doc/stdbuf/`) が衝突する警告。
