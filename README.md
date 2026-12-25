# fast-shell

Linux の標準シェルコマンド (coreutils 等) を、より高速に動作するよう Rust で再実装することを目指すプロジェクトです。

## 方針

- **高速性優先**: 大きなバッファでの I/O、不要なアロケーションの削減、SIMD (`memchr` 等) の活用、必要に応じた並列化。
- **互換性**: 主要なオプションと出力形式は GNU 版と互換にする。非互換な点は各コマンドのドキュメントに明記する。
- **計測で判断**: 高速化の効果は必ず [hyperfine](https://github.com/sharkdp/hyperfine) で既存実装と比較する ([benches/README.md](benches/README.md))。
- **計測結果**: 全コマンドの GNU coreutils 9.4 との比較は [docs/benchmarks.md](docs/benchmarks.md) を参照。

## 導入

[GitHub Releases](https://github.com/EnSharper/fast-shell/releases) で各プラットフォーム向けのポータブル版を配布しています
(現在は α 版)。展開して同梱の起動スクリプトで有効にしたシェルの中でだけ使え、システムのコマンドは置き換えません。
手順は [docs/install.md](docs/install.md) を参照してください。

## 対応プラットフォーム

| OS | アーキテクチャ | Rust ターゲット | サポート |
|---|---|---|---|
| Linux | x86-64 | `x86_64-unknown-linux-gnu` | Tier 1 (動作保証) |
| Linux | x86 (32bit) | `i686-unknown-linux-gnu` | Tier 1 (動作保証) |
| Linux | ARM64 | `aarch64-unknown-linux-gnu` | Tier 2 (対応予定・動作保証なし) |
| Windows | x86-64 | `x86_64-pc-windows-msvc` | Tier 1 (動作保証) |
| Windows | x86 (32bit) | `i686-pc-windows-msvc` | Tier 1 (動作保証) |
| Windows | ARM64 | `aarch64-pc-windows-msvc` | Tier 2 (対応予定・動作保証なし) |
| macOS | Apple Silicon (ARM64) | `aarch64-apple-darwin` | Tier 1 (動作保証) |

- **Tier 1**: CI でビルド・テストが通ることを必須とする。
- **Tier 2**: CI でビルド・テストを実行する。ビルドの失敗はマージを妨げるが、テストの失敗は許容する。

## 構成

```
crates/
  fsh-common/   # 各コマンドで共有するユーティリティ
  fsh-testutil/ # 統合テストで共有する補助関数 (dev-dependency 専用)
  <command>/    # コマンドごとのクレート
benches/        # ベンチマーク手順
dist/           # ポータブル版の起動スクリプトとアーカイブの作成手順 (package.sh)
docs/           # 導入手順など
```

### 共通の数値引数の解析 (`fsh_common::xstrtol`)

`head -n 5k` や `tail -c +1MiB` のような GNU の接尾辞付き数値引数は、gnulib の
`xstrtoumax` / `xdectoumax` と同じ意味で解析する `fsh_common::xstrtol` を使う。

```rust
use fsh_common::xstrtol::{self, SIZE_SUFFIXES};

// arg: &[u8] (オプション引数。OsStr なら fsh_common::osstr::to_bytes で変換する)
// utf8: bool (fsh_common::locale::ctype_is_utf8() の結果。エラー時の引用符 '…' / ‘…’ を決める)
// GNU の xdectoumax (n, 0, UINTMAX_MAX, "bkKmMGTPEZYRQ0", "invalid number of lines", 0) 相当
match xstrtol::xdectoumax(arg, 0, u64::MAX, SIZE_SUFFIXES) {
    Ok(n) => { /* n: u64 */ }
    Err(e) => {
        // "head: invalid number of lines: '1x'" 等
        // (大きすぎる場合は ": Value too large for defined data type" が付く)
        let msg = xstrtol::error_message("invalid number of lines", arg, e, utf8);
        fsh_common::report_error("head", msg);
    }
}
```

接尾辞は `b`=512、`k`/`K`=1024、`kB`/`kD`=1000、`KiB`=1024、`M`/`m` `G` `T` `P` `E` `Z` `Y` `R` `Q`
(1024 の累乗。後ろに `B` または `D` を付けると 1000 の累乗、`iB` を付けると 1024 の累乗)。

符号: `-` で始まる値は無効になるため、`head -n -5` の `-` は各コマンド側で取り除く。
`+` は `xstrtoumax` / `xdectoumax` がそのまま受け付けるので、`tail -n +5` は `"+5"` を
そのまま渡せばよく、コマンド側は `from_start` (先頭から数える) を立てるだけでよい。

tail の旧形式 (`tail -5`、`tail -5c` 等) は `xstrtoumax(digits, Some("b"))` で解析し、
`status.without_invalid_suffix() != Status::Ok` のとき `xstrtol::obsolete_error_message(argv1, &parsed, utf8)`
で GNU と同じ `invalid number: '-99999999999999999999999': Numerical result out of range` を組み立てられる。

詳細と GNU との差異はモジュールの doc コメントを参照。

### 閉じた標準入出力 (`fsh_common::stdfds`)

Rust の標準の起動処理は閉じている fd 0〜2 に `/dev/null` を開くため、そのままでは `cmd >&-` が黙って成功する
(コマンドはすべて `#![no_main]` で標準の起動処理を経ないが、閉じたままでは後で開いたファイルが fd 0〜2 を
取ってしまうため、同じ扱いにしている)。
fsh-common は std の初期化より前に走る初期化関数 (ELF の `.init_array`、macOS の `__mod_init_func`) で
閉じている fd を記録し、逆向きの `/dev/null` (fd 0 は書き込み専用、fd 1・2 は読み込み専用) で埋める。
これで GNU と同じく、実際に読み書きしたときに `Bad file descriptor` のエラーになる。

- 標準入出力の読み書きには `std::io::stdout()`・`stdin()`・`print!`・`println!` を使わない (`EBADF` を
  握りつぶして成功扱いにする)。`fsh_common::stdout_file`・`stdin_file`・`write_stdout` を使う。`clippy.toml` の
  `disallowed-methods`・`disallowed-macros` で禁止している。
- 起動時に閉じていたかは `fsh_common::stdfds::was_closed(fd)`・`closed_error(fd)` で参照できる
  (GNU の `fstat` や `close` の失敗を再現する場合に使う)。
- 子プロセスを起動する場合は、親からそのまま受け継ぐ fd を `fsh_common::process::Command::close_in_child` に
  渡し、GNU と同じく閉じた状態で子に渡す (exec で置き換わる env は `reclose`)。
- Unix で子プロセスを起動するときは `std::process::Command` ではなく `fsh_common::process` を使う (std は
  GLIBC_2.39 の `pidfd_spawnp` を要求し、glibc 2.39 未満で起動できなくなるため)。
- Windows では何もしない。標準ハンドルが無ければ、書き込み時に `ERROR_INVALID_HANDLE`
  (`The handle is invalid.`) で失敗する。

### 書き込んだファイルを閉じるときのエラー (`fsh_common::closeout`・`close_file`)

NFS やクォータのあるファイルシステムでは、`write` が成功しても `close` で初めて書き込みの失敗
(`EIO`・`ENOSPC`・`EDQUOT`) が返ることがある。Rust の `File` は drop で閉じるときのエラーを捨てるので、次のようにする。

- 標準出力: 各コマンドの `main` の最初で `fsh_common::closeout::close_stdout_at_exit(PROG)` を呼ぶ (GNU の
  `atexit (close_stdout)`)。終了時に fd 1 を閉じ、失敗したら `PROG: write error: <エラー>` を表示して
  `exit_failure` (1。sort・ls は 2 など) で終了する。呼び忘れは fsh-common のテストで検出する。
  `fsh_common::stdout_file` は Unix では fd 1 を複製せずに使い、drop では閉じない (`OutFile`)。
  エラーは最初の `close` で 1 度だけ返ることがあり、複製を黙って閉じると失われるため。
- 書き込んだファイル: drop せずに `fsh_common::close_file` (`OutFile`・`Out` は `close`) で閉じてエラーを報告する。
- 標準入力: `cmd <>file >&0` のように書き込みもできるファイルを指すことがあるので、`fsh_common::stdin_file`・
  `open_input` は Unix では fd 0 を複製せずに使い、drop では閉じない (`InFile`)。GNU が終了前に標準入力を閉じる
  コマンドでは、使った標準入力を終了時に閉じ、失敗したら GNU と同じメッセージを表示して `exit_failure` で終了する
  (cp・install・ln・mv・rm は、GNU と同じく使わなくても閉じる)。GNU が閉じない経路 (`sort -c`、`du -X -` など) では、
  `closeout::ignore_stdin` を呼んで確かめないようにする。
- 標準エラー: 書いた場合だけ終了時に閉じ、失敗したら `exit_failure` で終了する。
- **GNU との違い**:
  - 標準入力を閉じる順序や時点が違う場合があり、標準入力のエラーと `write error` のどちらを表示するかが違うことが
    ある。終了コードは、下の `sort -o` の場合を除いて同じ。`wc --files0-from=-` では `cannot read file names from '-'` の代わりに `-: <エラー>` を表示する。
  - 他のエラーで失敗したとき、GNU は標準入力を閉じずに終了することがあるが、本実装は閉じるので、標準入力のエラーが
    1 行多く出ることがある (tsort、comm・join・paste の一部、`base64 -d`、`od -j`、`du --files0-from=-` など)。終了コードは同じ。
  - 標準エラーに何も書かなければ閉じて確かめないので、標準エラーを閉じるときに初めて分かるエラーを見落とし、GNU が
    失敗する場面で 0 を返すことがある (factor・numfmt・ptx で標準入力と標準エラーが同じファイルの場合など)。
  - 入力を `/dev/stdin` のように名前で指定した場合は、閉じるときのエラーを見落とし、GNU が失敗する場面で 0 を返すことが
    ある (`cut -c1 /dev/stdin <>file >&0` など。comm・join・pr・base64・`tail -f` も同じ)。
  - `csplit -` で標準入力を閉じるときだけ失敗した場合、GNU は作ったファイルを消すが、本実装は残す (終了コードは同じ)。
  - `sort -o out <>file >&0` では、GNU は標準出力を付け替えるときのエラーを見落として 0 を返すが、本実装は報告する。
- テストでは `fsh_testutil::run_with_close_failure` で `close` の失敗を注入できる (x86 の glibc の Linux だけ)。
- Windows では、ハンドルを閉じるときのエラーを報告しない。

### シグナルと環境 (`fsh_common::signal`・`fsh_common::environ`)

- SIGPIPE: 各コマンドは SIGPIPE を無視に設定し、出力先の読み手が終了したら (EPIPE) シグナルで終了せずに
  静かに終了する (Rust の標準の起動処理と同じ動作)。コマンドはすべて `#![no_main]` で標準の起動処理を
  経ないため (理由は [true の README](crates/true/README.md) を参照)、書き込む前に
  `fsh_common::signal::ignore_sigpipe` を自分で呼ぶ (コマンドを実行する env・nice・nohup・timeout・
  stdbuf・chroot・runcon が実行するコマンドと、待っている間の sleep は、GNU と同じく SIGPIPE を既定の動作のままにする)。
- シグナル名と番号の対応は `fsh_common::signal` の `sig2str`・`str2sig`・`operand2sig` (gnulib・coreutils と
  同じ規則) を使う。`sigaction`・`sigprocmask` は `is_ignored`・`set_disposition`・`SigMask` で扱い、
  シグナルを受けたら後始末をして終了する処理 (GNU の csplit の `interrupt_handler`) は `catch`・
  `SigMask::block_while`・`reraise_default` で組み立てる。
  名前を残した一時ファイルがある sort も使う (`crates/sort/src/cleanup.rs`)。
- 環境 (`environ`) を `=` の無い要素も含めてそのまま読むには `fsh_common::environ::for_each_entry`・
  `lookup` を使う (env・printenv)。

### 一時ファイル (`fsh_common::tempname`)

- 名前のある一時ファイルは `tempname::with_random_name` と `tempname::create_new` で作る (mktemp・sort)。
  gnulib の `try_tempname_len` と同じく OS の乱数から名前を作り、既にあれば別の名前で 62³ 回まで試す。
  モードは 0600 (他の利用者は開けない)。Windows ではモードを設定せず、作成先のディレクトリの ACL を継承する。
- OS の乱数を取れないときは、時刻などを混ぜた値で続ける (詳細は [mktemp の README](crates/mktemp/README.md))。

## パイプの容量の変更 (Linux)

パイプの既定の容量 (64 KiB) を超える単位で読み書きすると、転送のたびに読み手と書き手の切り替えが起きる。
そこで、大きな転送が続く場合は `F_SETPIPE_SZ` でパイプの容量を広げる (GNU は変更しない)。

- **対象**: 64 KiB を超える書き込みが 2 回になったら出力のパイプを、64 KiB 以上の読み込みが 2 回になったら
  入力のパイプを、256 KiB に広げる (`fsh_common::pipegrow`)。出力は `fsh_common::OutFile` で書くすべての
  コマンド、入力は `basenc` (`base32`・`base64`)・`cksum` (`md5sum` などの `*sum`)・`cut`・`expand`・
  `fold`・`nl`・`paste`・`shuf`・`sum`・`tac`・`tr`・`uniq`・`wc` と、`expand` と同じ処理で
  読む `unexpand` (効果は誤差の範囲)。
  `cat`・`tee`・`head` などの `splice` によるコピーは最初から 256 KiB に、`dd` は `splice` では 256 KiB に、
  通常の書き込みでは 128 KiB に ([理由](crates/dd/README.md#高速化の方法))、`tail` は入力を
  最初から 256 KiB に広げる。
- **変えないもの**: 既定と違う容量のパイプは変えず、`O_NONBLOCK`・`O_DIRECT` で開いた側でも変えない
  (相手側だけがそうなら変える)。広げられない場合は無視する。入力が小さければシステムコールは増えない。
- **利用者ごとの上限**: 1 人の利用者 (`root` を除く) のパイプの容量の合計が
  `/proc/sys/fs/pipe-user-pages-soft` (既定は 64 MiB) を超えると、その利用者が新しく作るパイプは 8 KiB になり、
  他のプログラムのパイプも遅くなる (この状態の `cat | wc -c` は 180 ms から 800 ms になった)。
  既定の 64 KiB なら 1024 本、128 KiB なら 512 本、256 KiB なら 256 本で上限に達する。大きなデータを流す
  パイプラインを同時に百本以上動かす場合は、この値を増やすとよい。計測では、`cat | tr | (遅い読み手)`
  (1 つにつき 2 本のパイプが広がる) を 100 組動かしても影響が無く、150 組では新しいパイプの多くが 8 KiB になり、
  220 組以上では関係の無い `cat | wc -c` も約 4 倍遅くなった (128 KiB に広げる場合も 300 組では同じ結果になる)。
  `cat | cat | (遅い読み手)` では、100 組は影響が無く、150 組で `cat | wc -c` も約 4 倍遅くなった。
- **1 MiB にしない理由**: 以前は `splice` によるコピーで 1 MiB に広げていたが、64 本で上限に達し、
  `cat | cat | (遅い読み手)` を 60 組動かすだけで `cat | wc -c` が約 4 倍遅くなった。`cat`・`wc -l`・`md5sum`
  (GNU) で読む場合やファイルに書く場合は、256 KiB でも差は誤差の範囲だった。読み手がデータを読まないか、
  読み捨てるだけの場合は 256 KiB の方が遅く、その差は[次の節](#パイプの相手を眠らずに待つ-linux)の方法で縮めている。
- **先読みの量**: 読み手が途中で止まると、広げたパイプ 1 本につき最大で 256 KiB ほど多く入力を読み進める
  (`cat | tr | head` で `tr` の入力と出力が広がれば 512 KiB ほど。出力の内容は変わらない)。標準入力の途中までを読む量は変わらない。

広げる前後の比較 (Linux x86-64、4 コアの VM、GNU coreutils 9.4。前後を入れ替えながら 7 回ずつ測った中央値。
前後の `cat`・`wc`・`md5sum` は GNU のもの。`text.txt` は 256 MiB):

| コマンド | GNU | 64 KiB のまま | 128 KiB | 256 KiB (採用) |
|---|---|---|---|---|
| `tr a-z A-Z < text.txt \| wc -l` | 426 ms | 246 ms | 213 ms | 140 ms |
| `cat text.txt \| tr a-z A-Z \| wc -c` | 715 ms | 190 ms | 156 ms | 147 ms |
| `tac text.txt \| md5sum` | 558 ms | 698 ms | 594 ms | 574 ms |
| `base64 -d b64.txt \| wc -c` | 1476 ms | 423 ms | 352 ms | 321 ms |
| `cat text.txt \| fold \| wc -c` | 2009 ms | 396 ms | 341 ms | 303 ms |
| `cat text.txt \| tr a-z A-Z \| cut -c1-20 \| tac \| wc -l` | 1429 ms | 477 ms | 437 ms | 367 ms |

CPU が 1 個だけの場合は差が無い (±6% の範囲)。

## パイプの相手を眠らずに待つ (Linux)

`splice` などは、出力のパイプがいっぱいか入力のパイプが空になると眠る。相手が速ければ数 µs で続けられるが、
眠ると起きるまでに数十 µs かかることがあり、その間に相手もパイプを使い切って眠る。そこで、`cat`・`dd`・`head`・
`split`・`tail`・`tee`・`yes` のパイプへの (パイプからの) カーネル内の転送では、最大 20 µs だけ、4 µs おきに試し直してから眠る
(`fsh_common::pipespin`)。パイプの容量は変えないので、上の利用者ごとの上限には影響しない。

- **始めるとき**: 1 MiB を転送した後だけ。小さい入力のシステムコールは増えない。`dd` は 16 MiB 程度ずつに分けて転送し、
  そのたびに数え直すので、それぞれの最初の 1 MiB では待たない。
- **待たない場合**: 20 µs で進まないか、進んでも 64 KiB (残りがそれより短ければその長さ) 未満なら、次に待つまでの回数を倍々に (最大 255 回) 増やし、
  その間はすぐに眠る。遅い相手や止まった相手を待って CPU 時間を使い続けることは無い。
- **CPU が 1 つの場合**や、CPU を使い切る他のプロセスがある場合の時間は、変更前と揺れの範囲で同じだった (`cat f | wc -l` など)。
- 効果があるのは、相手が速く、別の CPU で動いている場合だけ。その間の CPU 時間は増えることがある。

変更の前後の比較 (Linux x86-64、4 コアの VM、GNU coreutils 9.4。`f` は 256 MiB のテキスト。無作為な順に交互に
5〜21 回ずつ測った中央値。「読み捨て」は 256 KiB ずつ読んで捨てる読み手):

| コマンド | 読み手 | GNU | 前 | 後 |
|---|---|---|---|---|
| `cat f` | 読み捨て | 189 ms | 61 ms | 47 ms |
| `tee < f` | 読み捨て | 153 ms | 61 ms | 46 ms |
| `head -n -10 f` | 読み捨て | 224 ms | 58 ms | 46 ms |
| `tail -n 1000000 f` | 読み捨て | 69 ms | 24 ms | 21 ms |
| `dd if=f bs=1M` | 読み捨て | 256 ms | 59 ms | 46 ms |
| `yes \| head -c 2G` | 読み捨て | 3.7 s | 246 ms | 180 ms |
| `cat f` | fast-shell の `cat > /dev/null` | 90 ms | 19 ms | 9 ms |
| `cat f \| tee /dev/null` | fast-shell の `cat > /dev/null` | 401 ms | 42 ms | 19 ms |
| `cat f` | `wc -l` (GNU) | 204 ms | 72・75 ms | 73・76 ms |
| `cat f \| tee /dev/null` | `wc -l` (GNU) | 490 ms | 60・60 ms | 63・63 ms |
| `cat f` | `md5sum` (GNU) | 505 ms | 509・509 ms | 510・506 ms |

最後の 3 行のように、読み手がデータを処理する場合の差は揺れの範囲で、相手と同じ CPU に割り当てられると
読み捨てる場合も差は無い (OS の割り当てによる)。実機では測っていない。

## カーネル内コピーと位置の共有 (Linux)

`{ a | cat & b; } > log 2>&1` のように、標準入出力の通常ファイルの位置 (オフセット) は、他のプロセスと
共有していることがある。`read`・`write` は位置をロックするが、`splice`・`sendfile`・`copy_file_range` は
ロックしない。始めに読んだ位置から転送して、終わってから位置を書き戻すので、その間に他のプロセスが
書いたデータを消したり、他のプロセスが読んだデータを重ねて読んだりする。そこで `fsh_common::fastcopy` は、
標準入出力 (記述子 0〜2) が通常ファイルかブロックデバイスなら次のようにする (自分で開いたファイルは対象外)。

- **出力**: カーネル内コピーを使わず、`write` で書く。例外は `cat` の通常ファイル同士のコピーで、GNU の
  `cat` と同じく `copy_file_range` を使う (同じ位置へ同時に書くとデータが失われるのも GNU と同じ)。
- **入力**: 出力がパイプの場合だけ、`cat`・`head`・`tail`・`tee`・`split -n K/N` で `splice` を使い、それ以外は `read` で
  読む (`cat` の通常ファイル同士は上と同じ例外)。`splice` では、256 KiB 以下の範囲を先に `lseek` で確保し、位置を
  明示して転送する。確保した範囲は使い切り、入力の終わりより後ろの分だけを戻す。出力の読み手がいなくなるか、
  途中で終了すると、範囲の残りは読まれない (読んだデータを書き終える前に終了した場合と同じ)。

パイプに位置は無いが、`tee(2)` は、空きを待った後に他の書き手が先に埋めた場合も 0 を返し、入力の終わりと
区別できない (`tee` の対処は [crates/tee](crates/tee/README.md) を参照)。

**GNU との差異**: 書き手が `O_DIRECT` を付けた (パケットの区切りを保つ) パイプから、`cat`・`head`・`tail`・`tee` で
別のパイプへカーネル内でコピーすると、区切りも一緒に移る。後ろの読み手がパケットより小さい単位で読むと、
パケットの残りが捨てられる (GNU は区切りの無いデータとして書く)。読む側からは区切りがあるか調べられない。

コピーの速さの変化 (Linux x86-64、4 コアの VM、GNU coreutils 9.4。`big` は 1 GiB で、ext4 の新しいファイルに書く。
順序を入れ替えながら 5〜8 回ずつ測った中央値。「前」は、共有を考えずにカーネル内コピーを使っていた版。
`cat big |` の `cat` と最後の `cat` は GNU のもの。最後の行は `tee` の変更による):

| コマンド | GNU | 前 | 後 |
|---|---|---|---|
| `cat big \| cat > t` | 600 ms | 593 ms | 439 ms |
| `cat big \| tee > t` | 1199 ms | 599 ms | 456 ms |
| `cat big \| head -c 2G > t` | 1499 ms | 604 ms | 459 ms |
| `cat big \| tail -c +1 > t` | 1452 ms | 612 ms | 452 ms |
| `head -c 2G big > t` | 643 ms | 305 ms | 356 ms |
| `tail -c +1 big > t` | 622 ms | 323 ms | 346 ms |
| `tee < big > t` | 573 ms | 356 ms | 421 ms |
| `dd if=big bs=1M > t` | 417 ms | 358 ms | 405 ms |
| `split -n 1/1 big > t` | 417 ms | 340 ms | 409 ms |
| `cat < big \| cat > /dev/null` | 707 ms | 169 ms | 156 ms |
| `dd bs=1M < big \| cat > /dev/null` | 910 ms | 169 ms | 725 ms |
| `dd bs=1M of=t < big` | 434 ms | 361 ms | 437 ms |
| `cat < big > /dev/null` | 145 ms | 15 ms | 145 ms |
| `tee < big > /dev/null` | 183 ms | 16 ms | 143 ms |
| `cat big \| tee t \| cat > /dev/null` | 2596 ms | 683 ms | 445 ms |

パイプから通常ファイルへは、read/write の方が `splice` より速い。通常ファイル同士は 1〜2 割遅くなる。標準入力の
通常ファイルを `dd` で読む場合と、`/dev/null` に捨てる場合は、GNU と同じかやや速い程度になる (`dd if=big` や
`cat big` のように自分で開く場合は変わらない)。

## メッセージ単位のソケットへの出力

標準出力が UDP や Unix のデータグラムなど、書き込みの区切りがそのまま相手に届くソケットの場合の動作。

- 1 回の書き込みが大きすぎて `Message too long` になる場合だけ、GNU のそのコマンドの書き込みの単位に分けて送り直す
  (`fsh_common::OutFile`)。単位は `cat`・`split` が 128 KiB、`tee`・`yes` が 8 KiB、他は 4 KiB。`cat` から UDP へは、
  GNU と同じく `Message too long` で失敗することがある。
- **GNU と異なる点**:
  - 1 回で送れる大きさの書き込みは分けないので、届く内容は同じでもメッセージの区切りが異なる (GNU は 4〜8 KiB
    ごとのところを、最大で数百 KiB のメッセージになる)。区切りに意味がある場合は、`dd bs=SIZE` で大きさを決めるとよい。
  - GNU が単位より大きく書いて失敗する場合も、本実装は分けて送る。`echo`・`printf` の長い引数や `sort`・`uniq` の
    長い行が 1 つのメッセージに入らない場合と、1 つのメッセージの上限が 4 KiB と 8 KiB の間の場合 (GNU の `head`・
    `seq`・`tac`・`tail`・`tr` は 8 KiB の書き込みが混ざることがある)。

## 実装済みのコマンド

| コマンド | 内容 | 詳細 |
|---|---|---|
| `cat` | ファイルを連結して標準出力に書き出す | [crates/cat](crates/cat/README.md) |
| `head` | ファイルの先頭部分を出力する | [crates/head](crates/head/README.md) |
| `wc` | 行数・単語数・文字数・バイト数を数える | [crates/wc](crates/wc/README.md) |
| `tail` | ファイルの末尾を出力する (追従にも対応) | [crates/tail](crates/tail/README.md) |
| `uniq` | 隣り合う重複行を取り除く | [crates/uniq](crates/uniq/README.md) |
| `tr` | 標準入力の文字を変換・削除・圧縮する | [crates/tr](crates/tr/README.md) |
| `cut` | 各行から選択した部分 (バイト・フィールド) を出力する | [crates/cut](crates/cut/README.md) |
| `paste` | ファイルの対応する行をつないで出力する | [crates/paste](crates/paste/README.md) |
| `fold` | 長い行を指定の幅で折り返す | [crates/fold](crates/fold/README.md) |
| `tee` | 標準入力を標準出力とファイルに書き出す | [crates/tee](crates/tee/README.md) |
| `true` | 何もせず成功の終了コードで終了する | [crates/true](crates/true/README.md) |
| `false` | 何もせず失敗の終了コードで終了する | [crates/false](crates/false/README.md) |
| `yes` | 文字列を繰り返し出力する | [crates/yes](crates/yes/README.md) |
| `basename` | ファイル名からディレクトリ部分と接尾辞を取り除く | [crates/basename](crates/basename/README.md) |
| `dirname` | ファイル名からディレクトリ部分を取り出す | [crates/dirname](crates/dirname/README.md) |
| `sleep` | 指定した時間だけ待つ | [crates/sleep](crates/sleep/README.md) |
| `seq` | 数値の列を出力する | [crates/seq](crates/seq/README.md) |
| `expand` | タブを空白に変換する | [crates/expand](crates/expand/README.md) |
| `unexpand` | 空白をタブに変換する | [crates/unexpand](crates/unexpand/README.md) |
| `tac` | ファイルを行 (レコード) の逆順に出力する | [crates/tac](crates/tac/README.md) |
| `join` | 2 つのファイルの行を共通のフィールドで結合する | [crates/join](crates/join/README.md) |
| `echo` | 文字列を標準出力に書き出す | [crates/echo](crates/echo/README.md) |
| `printenv` | 環境変数の値を出力する | [crates/printenv](crates/printenv/README.md) |
| `pwd` | 現在のディレクトリの絶対パスを出力する | [crates/pwd](crates/pwd/README.md) |
| `comm` | ソート済みの 2 つのファイルを行ごとに比較する | [crates/comm](crates/comm/README.md) |
| `fmt` | 段落を整形する (指定の幅に収まるよう語を詰めて改行し直す) | [crates/fmt](crates/fmt/README.md) |
| `cksum` | チェックサム・ダイジェスト (CRC・MD5・SHA 系・BLAKE2b・SM3 等) を計算・検証する | [crates/cksum](crates/cksum/README.md) |
| `md5sum` | MD5 のダイジェストを計算・検証する | [crates/md5sum](crates/md5sum/README.md) |
| `sha1sum` | SHA-1 のダイジェストを計算・検証する | [crates/sha1sum](crates/sha1sum/README.md) |
| `sha224sum` | SHA-224 のダイジェストを計算・検証する | [crates/sha224sum](crates/sha224sum/README.md) |
| `sha256sum` | SHA-256 のダイジェストを計算・検証する | [crates/sha256sum](crates/sha256sum/README.md) |
| `sha384sum` | SHA-384 のダイジェストを計算・検証する | [crates/sha384sum](crates/sha384sum/README.md) |
| `sha512sum` | SHA-512 のダイジェストを計算・検証する | [crates/sha512sum](crates/sha512sum/README.md) |
| `b2sum` | BLAKE2b のダイジェストを計算・検証する | [crates/b2sum](crates/b2sum/README.md) |
| `sum` | 16 ビットチェックサム (BSD・System V) とブロック数を出力する | [crates/sum](crates/sum/README.md) |
| `od` | ファイルを 8 進数・16 進数・文字などの形式でダンプする | [crates/od](crates/od/README.md) |
| `nl` | 行番号を付けて出力する | [crates/nl](crates/nl/README.md) |
| `split` | ファイルを行数・バイト数・分割数で分割する | [crates/split](crates/split/README.md) |
| `pr` | ファイルを印刷用にページ付け・段組みする | [crates/pr](crates/pr/README.md) |
| `base64` | データを base64 で符号化・復号する | [crates/base64](crates/base64/README.md) |
| `base32` | データを base32 で符号化・復号する | [crates/base32](crates/base32/README.md) |
| `basenc` | データを base64url・base32hex・base16・base2・Z85 などで符号化・復号する | [crates/basenc](crates/basenc/README.md) |
| `shuf` | 入力の行をランダムに並べ替えて出力する | [crates/shuf](crates/shuf/README.md) |
| `printf` | 書式に従って引数を書式化して出力する | [crates/printf](crates/printf/README.md) |
| `tsort` | 半順序からトポロジカルソートした全順序を出力する | [crates/tsort](crates/tsort/README.md) |
| `numfmt` | 数値を人間が読みやすい単位付きの形式 (1.0K・2.0Mi 等) に変換する、またはその逆を行う | [crates/numfmt](crates/numfmt/README.md) |
| `env` | 環境を変更してコマンドを実行する (環境の出力・`-S` の分割・シグナルの指定) | [crates/env](crates/env/README.md) |
| `csplit` | ファイルを文脈 (行番号・正規表現) で複数のファイルに分割する | [crates/csplit](crates/csplit/README.md) |
| `sort` | テキストファイルの行を並べ替える (キー・数値・外部マージ・並列化に対応) | [crates/sort](crates/sort/README.md) |
| `test`, `[` | 条件式 (文字列・整数・ファイルの検査) を評価して終了コードで返す | [crates/test](crates/test/README.md) |
| `realpath` | 解決したファイル名の絶対パス (シンボリックリンク・`.`・`..` を含まない) を出力する | [crates/realpath](crates/realpath/README.md) |
| `readlink` | シンボリックリンクの値か、正規化したファイル名を出力する | [crates/readlink](crates/readlink/README.md) |
| `dd` | ファイルを変換しながらコピーする (ブロック単位の読み書き・文字コード変換・読み飛ばし) | [crates/dd](crates/dd/README.md) |
| `truncate` | ファイルの大きさを縮める・伸ばす | [crates/truncate](crates/truncate/README.md) |
| `factor` | 整数を素因数分解する (2^128 以上の任意の大きさの数にも対応) | [crates/factor](crates/factor/README.md) |
| `mktemp` | 一時ファイル・ディレクトリを安全に作り、その名前を出力する | [crates/mktemp](crates/mktemp/README.md) |
| `uname`, `arch` | システムの情報 (カーネル名・ホスト名・リリース・マシン名など) を出力する | [crates/uname](crates/uname/README.md) |
| `nproc` | 使える処理装置 (CPU) の数を出力する | [crates/nproc](crates/nproc/README.md) |
| `tty` | 標準入力につながった端末のファイル名を出力する | [crates/tty](crates/tty/README.md) |
| `whoami` | 実効ユーザー ID に対応するユーザー名を出力する | [crates/whoami](crates/whoami/README.md) |
| `logname` | 利用者のログイン名を出力する | [crates/logname](crates/logname/README.md) |
| `hostid` | ホストの数値の識別子を 16 進数で出力する | [crates/hostid](crates/hostid/README.md) |
| `hostname` | ホスト名を表示・設定する | [crates/hostname](crates/hostname/README.md) |
| `pathchk` | ファイル名が有効か・移植可能かを検査する | [crates/pathchk](crates/pathchk/README.md) |
| `sync` | キャッシュされた書き込みを永続的な記憶装置に反映する (ファイル・ファイルシステム単位も可) | [crates/sync](crates/sync/README.md) |
| `link` | 既存のファイルへのハードリンクを作る (`link(2)` を呼ぶだけ) | [crates/link](crates/link/README.md) |
| `unlink` | 1 つのファイルを削除する (`unlink(2)` を呼ぶだけ) | [crates/unlink](crates/unlink/README.md) |
| `mkfifo` | 名前付きパイプ (FIFO) を作る | [crates/mkfifo](crates/mkfifo/README.md) |
| `rmdir` | 空のディレクトリを削除する (`-p` で親も順に削除) | [crates/rmdir](crates/rmdir/README.md) |
| `expr` | 式 (整数の任意精度の演算・比較・正規表現の照合・文字列の関数) を評価して結果を出力する | [crates/expr](crates/expr/README.md) |
| `ptx` | 入力の語の順列索引 (文脈付きの KWIC 索引) を出力する | [crates/ptx](crates/ptx/README.md) |
| `chmod` | ファイルのモード (権限) を変える (`-R` で再帰的に) | [crates/chmod](crates/chmod/README.md) |
| `mkdir` | ディレクトリを作る (`-p` で途中のディレクトリも作る、`-m` でモードを指定) | [crates/mkdir](crates/mkdir/README.md) |
| `mknod` | ブロック・キャラクタ特殊ファイルや FIFO を作る | [crates/mknod](crates/mknod/README.md) |
| `nice` | 優先度 (nice 値) を変えてコマンドを実行する (引数が無ければ現在の nice 値を出力) | [crates/nice](crates/nice/README.md) |
| `nohup` | ハングアップを無視してコマンドを実行する (端末の標準入出力を `nohup.out` 等に付け替える) | [crates/nohup](crates/nohup/README.md) |
| `stat` | ファイルやファイルシステムの状態を表示する (書式の指定にも対応) | [crates/stat](crates/stat/README.md) |
| `df` | ファイルシステムの容量・使用量・空き (ブロック・i ノード) を表示する | [crates/df](crates/df/README.md) |
| `timeout` | 時間を制限してコマンドを実行する (時間切れでシグナルを送る。`-k` で SIGKILL まで) | [crates/timeout](crates/timeout/README.md) |
| `chown` | ファイルの所有者とグループを変える (`-R` で再帰的に、`--from` で現在の所有者を条件に) | [crates/chown](crates/chown/README.md) |
| `chgrp` | ファイルのグループを変える (本体は chown と共有) | [crates/chgrp](crates/chgrp/README.md) |
| `chcon` | ファイルの SELinux のセキュリティコンテキストを変える (`-u`・`-r`・`-t`・`-l` で一部だけ、`-R` で再帰的に) | [crates/chcon](crates/chcon/README.md) |
| `runcon` | 別の SELinux のセキュリティコンテキストでコマンドを実行する (引数が無ければ現在のコンテキストを表示) | [crates/runcon](crates/runcon/README.md) |
| `du` | ファイルとディレクトリの使用量を集計する (ハードリンクの重複の除外・人が読む形式・時刻の表示にも対応) | [crates/du](crates/du/README.md) |
| `rm` | ファイルやディレクトリを削除する (`-r` で再帰的に、`-i`・`-I` で問い合わせ。削除の処理は mv と共有するライブラリ) | [crates/rm](crates/rm/README.md) |
| `date` | 日時を表示・設定する (書式、`-d` の日時の文字列の解釈、`-f` の一括変換に対応) | [crates/date](crates/date/README.md) |
| `id` | ユーザーとグループの情報 (実 ID・実効 ID・補助グループ) を表示する | [crates/id](crates/id/README.md) |
| `groups` | ユーザーの所属するグループを表示する (本体は id と共有) | [crates/groups](crates/groups/README.md) |
| `ln` | ハードリンク・シンボリックリンクを作る (`-s`・`-r` で相対パス、`-f`・`-i`・`-b` で既存のファイルの置き換え) | [crates/ln](crates/ln/README.md) |
| `who` | ログインしているユーザーなど utmp の記録 (起動時刻・ランレベル・終了したプロセス等) を表示する | [crates/who](crates/who/README.md) |
| `users` | ログインしているユーザーの名前を並べて表示する (本体は who と共有) | [crates/users](crates/users/README.md) |
| `pinky` | 軽量な finger。ユーザーの情報を表示する (本体は who と共有) | [crates/pinky](crates/pinky/README.md) |
| `uptime` | 現在時刻・起動してからの時間・ユーザー数・ロードアベレージを表示する (本体は who と共有) | [crates/uptime](crates/uptime/README.md) |
| `touch` | ファイルのアクセス時刻・更新時刻を変える (無ければ作る。`-d` の日時の文字列・`-t`・`-r` に対応) | [crates/touch](crates/touch/README.md) |
| `ls` | ディレクトリの内容を一覧表示する (詳細表示・列・色・引用・並べ替え・再帰に対応) | [crates/ls](crates/ls/README.md) |
| `dir`, `vdir` | `ls -C -b`・`ls -l -b` を既定にした ls (本体は ls と共有) | [crates/dir](crates/dir/README.md)・[crates/vdir](crates/vdir/README.md) |
| `dircolors` | `LS_COLORS` 環境変数を設定するシェルのコードを出力する (組み込みの既定のデータベース、`TERM`・`COLORTERM` の照合) | [crates/dircolors](crates/dircolors/README.md) |
| `stty` | 端末の設定を表示・変更する (制御文字・速度・各フラグ・組み合わせの設定・`-g` の形式の読み戻しに対応) | [crates/stty](crates/stty/README.md) |
| `shred` | ファイルを繰り返し上書きして中身の復元を難しくする (上書き後の削除にも対応) | [crates/shred](crates/shred/README.md) |
| `cp` | ファイルとディレクトリをコピーする (`-r`・`-a`・属性・拡張属性・ACL の保存、疎なファイル、`copy_file_range`・クローン。本体は mv・install と共有するライブラリ) | [crates/cp](crates/cp/README.md) |
| `mv` | ファイルを移動する・名前を変える (別のファイルシステムへの移動はコピーしてから元を削除。cp・rm のライブラリを使う) | [crates/mv](crates/mv/README.md) |
| `kill` | プロセスにシグナルを送る・シグナルの一覧を表示する (名前と番号の相互変換、`-t` で説明付きの表) | [crates/kill](crates/kill/README.md) |
| `install` | ファイルをコピーしてモード・所有者を設定する (`-d`・`-D` でディレクトリの作成、`-C` の比較、`-s` の strip、バックアップ。コピーは cp のライブラリ) | [crates/install](crates/install/README.md) |
| `stdbuf` | 標準入出力のバッファリングを変えてコマンドを実行する (`LD_PRELOAD` で読み込ませる共有ライブラリ libstdbuf を含む。Windows は非対応) | [crates/stdbuf](crates/stdbuf/README.md)・[crates/libstdbuf](crates/libstdbuf/README.md) |
| `chroot` | ルートディレクトリを変えてコマンドを実行する (`--userspec`・`--groups` でユーザーとグループも変える。Windows は対応外) | [crates/chroot](crates/chroot/README.md) |

## ビルド・テスト

```bash
cargo build --release
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

## 開発フロー

1. `main` から `feature/<機能名>` ブランチを作成 (例: `feature/wc`, `feature/cat`)
2. 実装・テスト・ベンチマーク
3. `main` 向けに PR を作成し、レビュー後にマージ

## リリース

1. `Cargo.toml` の `[workspace.package] version` を上げ (`cargo update --workspace` で `Cargo.lock` も更新)、`main` にマージする。
   `.github/workflows/release.yml` のリリースノートの「前の版からの速度の変化」と「既知の差異」も、その版の内容に直す。
   `docs/benchmarks.md` を取り直す場合は、タグを付ける前に `main` に入れる (リリースノートのリンクはタグの版を指すため)。
2. GitHub Actions の Release ワークフローを手動実行 (workflow_dispatch) して、全ターゲットのアーカイブの作成と
   起動スクリプトの確認が通ることを試す (成果物は artifacts に置かれ、Release は作られない)。
3. `v<version>` のタグを push すると、Release ワークフローが全ターゲットのアーカイブと `SHA256SUMS` を作り、
   GitHub Releases に公開する (`-alpha`・`-beta`・`-rc` を含むタグは pre-release)。
   タグと `version` が一致しない場合は失敗する。

アーカイブはローカルでも同じ手順で作れる。

```bash
cargo build --release --locked --workspace --target x86_64-unknown-linux-gnu
bash dist/package.sh x86_64-unknown-linux-gnu          # target/dist/ に作る
bash dist/test/smoke.sh target/dist/fast-shell-<version>-x86_64-unknown-linux-gnu
```

## ライセンス

[MIT License](LICENSE) © 2026 DaikiKobayashi

使用・改変・再配布・商用利用は自由です。ただし、ソフトウェアのコピーまたは主要部分には、上記の著作権表示と許諾表示を含めてください。

`.claude/hooks/japanese-guard.*` は第三者のソフトウェア ([claude-code-japanese-guard](https://github.com/minorun365/claude-code-japanese-guard)) を取り込んだもので、[Apache License 2.0](.claude/hooks/japanese-guard.LICENSE) が適用されます。

`crates/dircolors/src/dircolors.hin` (dircolors の既定のデータベース。実行ファイルにも埋め込まれ、`dircolors -p` で出力される) は [GNU coreutils](https://www.gnu.org/software/coreutils/) 9.4 から取り込んだもので、FSF all-permissive の許諾 (ファイルの先頭の著作権表示と許諾文。© Free Software Foundation, Inc.) が適用されます。

`.claude/skills/` の `rust-best-practices`・`rust-review` は [BeautifulRust](https://github.com/morganlinton/BeautifulRust) を取り込んだもので、[MIT License](.claude/skills/LICENSE-BeautifulRust) (© 2026 Morgan Linton) が適用されます。
