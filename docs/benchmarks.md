# ベンチマーク (v0.1.0-alpha.3 の公開前の main)

fast-shell の v0.1.0-alpha.3 の公開前の main (コミット `81c4bae`) の全コマンド (108 個。`[` と `arch` を含む) を、
GNU coreutils 9.4 と [hyperfine](https://github.com/sharkdp/hyperfine) で比べた結果。計測に使ったスクリプトは
[`bench/`](../bench/) にあり、同じ手順で再現できる (「再現のしかた」を参照)。

各コマンドの README の「計測結果」は、実装したときに別の条件 (入力の大きさ・他の作業との並行など) で
計測したもので、この文書の値とは一致しない。

この文書の「前回」は、v0.1.0-alpha.2 の後の main (コミット `1b8a025`) を 2026-12-22 に計測したもの。
違いは「前回からの変化」にまとめた。

## 計測の環境

| 項目 | 値 |
|---|---|
| CPU | Intel(R) Xeon(R) Processor @ 2.10GHz (`lscpu` の型番。前回と同じ表示) |
| コア数 | 4 (仮想マシン) |
| メモリ | 15 GiB |
| カーネル | Linux 6.18.44 (x86-64) |
| ディストリビューション | Ubuntu 24.04.5 LTS |
| ファイルシステム | ext4 (仮想ディスク)。一部のケースは tmpfs (`/dev/shm`) |
| GNU | coreutils 9.4 (下記) |
| Rust | rustc 1.97.0 (`cargo build --release --locked --workspace`。配布物と同じく GCC 11 でリンクした: `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=gcc-11`) |
| fast-shell | コミット `81c4bae` (`--version` の表示は 0.1.0-alpha.2 のまま) |
| hyperfine | 2.0.0 |
| 計測の日付 | 2026-12-24 |

比べた GNU の実行ファイル:

- 原則として Ubuntu の coreutils 9.4 (`/usr/bin`。`chroot` は `/usr/sbin/chroot`)。
- `kill`・`uptime`・`hostname`・`uname`・`arch`・`df` は、上流の coreutils 9.4 のソースからビルドしたもの
  (`/usr/bin` の `kill`・`uptime`・`hostname` は procps・net-tools のもの、`uname`・`arch`・`df` は Ubuntu の
  パッチで出力が違うため)。ビルドした `src/` を `GNU_SRC_BIN` で指定した。

## 方法

- **hyperfine の設定**: ケースごとに GNU 版と fast-shell 版を続けて計測した。
  - 起動時間が支配的なケース (表の「-N」): `-N` (シェルを使わない)、ウォームアップ 50 回、1000 回
    (`--prepare` で毎回状態を作り直すものは 300 回)。
  - それ以外: ウォームアップ 2 回、10 回以上かつ計 3 秒以上。hyperfine 2.0 は既定でシェルを使わないので、
    パイプ・`$(...)`・ワイルドカードを含むケースだけ `--shell=default` (sh) で実行した。
  - 出力は `--output=pipe` (hyperfine が読むパイプ) に書いた。標準入力を与えるケース (表の「入力」) は
    `--input` を使った。hyperfine は読んだデータを捨てるだけなので、`splice` でカーネルの中で書く `cat`・`tee`
    などは、実際の読み手が続く場合 (`cat text.txt | wc -c`) より速度比が大きく出る。
  - ファイルを作る・消すケースは `--prepare` で毎回作業場所 (`w/`) を作り直した。作業場所がディスクの
    上なら、作り直した後に `sync` してから計測した。
  - `chown`・`chgrp`・`chroot` は、用心のため `unshare -m -u` の中で実行した。
  - 計測は `flock /tmp/fast-shell-bench.lock` で排他し、他の計測やビルドと並行させていない。
  - 表の値は、全ケースを 1 回通して計測したもの。計測し直した値で置き換えたケースは無い。
- **交互の計測**: 次のケースは、GNU・v0.1.0-alpha.2 (`6791102`)・前回の main (`1b8a025`)・今回の 4 つを、1 回ずつ
  無作為な順に実行して確かめ直した (中央値の比)。「交互」と書いた値はこれを指す。alpha.2 と前回の main も、同じ
  マシンで同じ手順 (GCC 11 でリンク) でビルドした。
  - 速度比が前回より 1 割以上下がったケースと、1 未満のケース (起動時間のケースを除く): 21 回。大きく上がったケースと
    今回足したケース: 13 回。`yes`: 5 回。起動時間のケースは 67 件のうち 8 件 (`true`・`test`・`env`・`id`・`nohup`・
    `chroot`・`base64`・`sha256sum`) だけを 300 回。
  - `sha512sum`・`sha384sum`・`b2sum`・`mv -t`・`ln -s` (ext4)・`cp`・`install` は、31 回の計測をもう一度行った。値は
    「・」で区切って両方を書く。
  - 後から、`tee`・`tail -n`・`cut -c5`・`uniq`・`uniq -c`・`fold -s` を足し、`cat`・`head -n -10`・`expand`・`cut -c1-2`・
    `dircolors`・`ln -s` (ext4)・`yes` とあわせて計測した (41 回か 61 回、`yes` は 15 回)。交互に計測したのは 210 件のうち 83 件。
    この計測の実行ファイルは、同じソースから対象のコマンドだけを `-p` で指定してビルドした。
  - 「時間の比」は組ごとの比の中央値で、括弧内は 95% 区間 (ブートストラップ)。1 より小さいと今回のほうが遅い。
  - この計測には `bench/` に無い一時的なスクリプトを使った。読み手 (Python で 256 KiB ずつ読む) が hyperfine と
    違うので、パイプの速さで決まるケース (`cat`・`head -n -10`・`tee`・`tail -n`) の比は表と一致しない。
- **ロケール**: `LC_ALL=C`。ロケールで処理が変わる主なコマンド (`sort`・`wc`・`tr`・`uniq -i`・`ls -lR`) は
  `LC_ALL=C.UTF-8` も計測した (表の「C.UTF-8」)。
- **データ** (`bench/gen-data.sh`・`bench/gen.py` で作る。約 3.4 GiB。乱数の種は固定。
  前回と同じデータで、別の場所に作り直したものと内容が一致することを確かめた。`list0` だけは作るマシンの `/usr` の中身で
  変わるので、前回のものを使った。今回足したケース用に `blank.txt`・`short.txt`・`log.txt`・`files16k` などを足した):
  - テキスト: 1000 語の英単語風の語彙で 1 行 0〜15 語 (`text.txt` 256 MiB、`text-64m.txt` 64 MiB)、
    タブ区切りの 6〜12 列 (`tsv.txt` 160 MiB。`tsv-exp.txt` はそれを GNU の `expand` で展開したもの)、
    `sort` 用のランダムな行 (`sort.txt` 100 MiB / 約 320 万行) と整数 (`num.txt` 200 万行)、`uniq` 用の
    同じ行が 1〜12 回続く 100 MiB (`sorted.txt`)、`join` 用の 400 万行・200 万行 (`j1.txt`・`j2.txt`)、
    `comm` 用の 300 万行・200 万行 (`c1.txt`・`c2.txt`)、`csplit` 用の 10 万行ごとに見出しのある 64 MiB
    (`chap.txt`)、`ptx` 用の 2 MiB など。
  - バイナリ: 乱数 512 MiB (`rand-512m.bin`) と、その先頭 256・64・16 MiB。`base64`・`base32`・`basenc` の
    復号用に GNU で符号化したもの。
  - 数値・その他: `factor` 用の 1〜200 万と 64 ビットの乱数 2 万個、`numfmt` 用の 200 万個 (と GNU の
    `--to=si` で変換したもの)、小数 200 万個 (`dec.txt`。整数部 1〜9 桁・小数部 1〜6 桁)、`tsort` 用の DAG (要素 20 万・関係 100 万)、`date -f` 用の 10 万行、
    `dircolors` 用の 200 万行、10 万件の wtmp (`who`・`users`・`uptime` 用)。
  - 短い行・ログ: 空行 1678 万行 (`blank.txt`)、0〜6 文字の行 1000 万行 (`short.txt`。`short-sorted.txt` はそれを
    GNU の `sort` で並べ替えたもの)、時刻・ホスト・サービス・レベルと 3〜10 語のログのような行 100 万行 (`log.txt` 94 MiB)。
  - 短い行・ログ: 空行約 1678 万行 (`blank.txt`)、0〜6 文字の行 1000 万行 (`short.txt`。`short-sorted.txt` はそれを
    GNU の `sort` で並べ替えたもの)、時刻・ホスト・サービス・レベルと 3〜10 語のログのような行 100 万行 (`log.txt` 94 MiB)。
  - ディレクトリ: `tree` (100 ディレクトリ × 200 ファイル。1 割に 100 バイトの中身)、`lsdir` (30,000 項目の
    平らなディレクトリ)、`lnsrc` (空のファイル 5000 個)、`many` (2000 バイトのファイル 1000 個)、
    `files16k` (16 KiB のファイル 4000 個)、
    `files16k` (16 KiB のファイル 4000 個)、
    `list0` (`find /usr -print0`。readlink・realpath・pathchk 用)。
- **出力の一致**: 計測の前に `bench/check.sh` で、すべてのケースの標準出力・終了コード (と、ファイルを作る
  ケースは作ったファイルの内容) が GNU と fast-shell で一致することを確かめた。
  - 210 件のうち、違ったものは無い (完全に一致 204 件、`dd` の転送速度の行だけの違い 4 件、比べていない `mktemp` 2 件)。
  - ※1 `mktemp` は出力が乱数の名前なので比べていない。
  - `uptime`・`date -f`・`df` は実行の時刻で変わる値があるので、数字を除いて比べた。`env`・`printenv` は、確認の
    ときにシェルが設定する `_` の行を除いて比べた。標準エラー出力は、プログラム名に付くパスを除いて比べた。
- **速度比**: GNU の平均 / fast-shell の平均。1 より大きいほど fast-shell が速い。経過時間の比で、CPU 時間の比では
  ない (「まとめ」の「並列の計算と CPU 時間」を参照)。

## 結果

この節は `bench/report.py` の出力をそのまま載せた。時間は平均 ± 標準偏差。「-N」は起動時間のケース、「入力」は標準入力に
与えたファイル、「tmpfs」は作業場所を tmpfs に置いたケース、`NAME=VALUE` は設定した環境変数。※1 は「方法」の
出力の一致の例外。

### テキスト処理

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| cat | `cat text.txt` | 185 ms ± 10 | 10.6 ms ± 1.8 | 17.53 |
| cat | `cat -n text-64m.txt` | 159 ms ± 19 | 82.9 ms ± 5.2 | 1.92 |
| cat | `cat text.txt \| wc -c` (読み手は GNU の wc) | 183 ms ± 9 | 56.1 ms ± 3.9 | 3.26 |
| cat | `cat -A short.txt` | 212 ms ± 9 | 89.7 ms ± 9.4 | 2.36 |
| comm | `comm c1.txt c2.txt` | 880 ms ± 60 | 211 ms ± 19 | 4.17 |
| comm | `comm -12 c1.txt c2.txt` | 559 ms ± 27 | 137 ms ± 12 | 4.08 |
| csplit | `csplit -s -f w/xx chap.txt "/^== Chapter/" "{*}"` | 290 ms ± 64 | 73.6 ms ± 11.1 | 3.94 |
| cut | `cut -f1 tsv.txt` | 626 ms ± 34 | 167 ms ± 11 | 3.75 |
| cut | `cut -f2,5 tsv.txt` | 870 ms ± 38 | 296 ms ± 18 | 2.94 |
| cut | `cut -c5 tsv.txt` | 452 ms ± 12 | 100.0 ms ± 6.2 | 4.52 |
| cut | `cut -c1-2 short.txt` | 262 ms ± 12 | 231 ms ± 14 | 1.13 |
| date | `date -f dates.txt` (`TZ=Asia/Tokyo`) | 463 ms ± 113 | 188 ms ± 46 | 2.47 |
| dircolors | `dircolors -b big_ext.txt` | 350 ms ± 61 | 186 ms ± 22 | 1.88 |
| expand | `expand tsv.txt` | 1.45 s ± 0.13 | 425 ms ± 33 | 3.42 |
| factor | `factor` (入力 `seq2m.txt`) | 1.03 s ± 0.18 | 264 ms ± 16 | 3.90 |
| factor | `factor` (入力 `rand64.txt`) | 913 ms ± 56 | 431 ms ± 12 | 2.12 |
| fmt | `fmt text-64m.txt` | 1.50 s ± 0.08 | 857 ms ± 151 | 1.75 |
| fmt | `fmt -u -w 40 text-64m.txt` | 1.23 s ± 0.14 | 719 ms ± 129 | 1.71 |
| fold | `fold text.txt` | 1.73 s ± 0.09 | 268 ms ± 15 | 6.46 |
| fold | `fold -s -w 40 text-64m.txt` | 467 ms ± 50 | 122 ms ± 8 | 3.81 |
| head | `head -n 1000000 text.txt` | 111 ms ± 7 | 25.1 ms ± 1.8 | 4.40 |
| head | `head -n -10 text.txt` | 233 ms ± 27 | 10.2 ms ± 1.4 | 22.71 |
| join | `join j1.txt j2.txt` | 1.03 s ± 0.12 | 378 ms ± 54 | 2.72 |
| join | `join -v1 j1.txt j2.txt` | 883 ms ± 101 | 356 ms ± 37 | 2.48 |
| nl | `nl text-64m.txt` | 538 ms ± 22 | 108 ms ± 6 | 5.00 |
| nl | `nl -ba text-64m.txt` | 524 ms ± 29 | 111 ms ± 6 | 4.74 |
| numfmt | `numfmt --to=si` (入力 `nums.txt`) | 998 ms ± 191 | 134 ms ± 14 | 7.46 |
| numfmt | `numfmt --from=si` (入力 `si.txt`) | 980 ms ± 185 | 128 ms ± 13 | 7.67 |
| numfmt | `numfmt --to=si` (入力 `dec.txt`) | 952 ms ± 210 | 184 ms ± 12 | 5.17 |
| od | `od rand-16m.bin` | 1.47 s ± 0.14 | 81.9 ms ± 15.0 | 17.89 |
| od | `od -A x -t x1z rand-16m.bin` | 2.85 s ± 0.48 | 81.8 ms ± 14.7 | 34.77 |
| paste | `paste text-64m.txt tsv.txt` | 1.14 s ± 0.08 | 236 ms ± 16 | 4.82 |
| paste | `paste -s text-64m.txt` | 310 ms ± 34 | 36.4 ms ± 2.6 | 8.52 |
| paste | `paste short.txt short.txt` | 528 ms ± 46 | 128 ms ± 17 | 4.13 |
| paste | `paste blank.txt blank.txt` | 249 ms ± 23 | 151 ms ± 31 | 1.65 |
| pr | `pr text-64m.txt` | 811 ms ± 152 | 135 ms ± 18 | 6.00 |
| pr | `pr -3 text-64m.txt` | 704 ms ± 90 | 289 ms ± 32 | 2.44 |
| ptx | `ptx ptx.txt` | 353 ms ± 36 | 232 ms ± 17 | 1.52 |
| seq | `seq 1 50000000` | 1.10 s ± 0.06 | 351 ms ± 30 | 3.13 |
| seq | `seq 0 0.1 1000000` | 2.80 s ± 0.39 | 76.9 ms ± 8.4 | 36.38 |
| shuf | `shuf --random-source=rand-16m.bin text-64m.txt` | 478 ms ± 63 | 161 ms ± 16 | 2.96 |
| shuf | `shuf --random-source=rand-256m.bin -i 1-10000000` | 2.10 s ± 0.37 | 343 ms ± 34 | 6.12 |
| sort | `sort sort.txt` | 1.41 s ± 0.06 | 351 ms ± 47 | 4.02 |
| sort | `sort sort.txt` (C.UTF-8) | 2.01 s ± 0.11 | 293 ms ± 17 | 6.87 |
| sort | `sort -n num.txt` | 844 ms ± 17 | 157 ms ± 6 | 5.38 |
| sort | `sort -n text-64m.txt` | 856 ms ± 17 | 201 ms ± 8 | 4.26 |
| sort | `sort -g dec.txt` | 3.80 s ± 0.09 | 181 ms ± 7 | 20.95 |
| sort | `sort log.txt` | 602 ms ± 13 | 172 ms ± 8 | 3.50 |
| sort | `sort -k2,2 -k4,4 -k3,3 log.txt` | 2.50 s ± 0.12 | 289 ms ± 9 | 8.67 |
| sort | `sort -c short-sorted.txt` | 154 ms ± 12 | 101 ms ± 14 | 1.52 |
| split | `split -l 100000 text.txt w/x` | 194 ms ± 17 | 105 ms ± 8 | 1.84 |
| split | `split -n l/10 text.txt w/x` | 101 ms ± 7 | 97.1 ms ± 6.6 | 1.04 |
| tac | `tac text.txt` | 639 ms ± 65 | 208 ms ± 25 | 3.08 |
| tac | `tac -s "e " text-64m.txt` | 246 ms ± 8 | 63.2 ms ± 5.1 | 3.89 |
| tac | `tac short.txt` | 296 ms ± 36 | 70.0 ms ± 12.7 | 4.23 |
| tac | `tac blank.txt` | 232 ms ± 33 | 87.7 ms ± 19.4 | 2.65 |
| tail | `tail -n 1000000 text.txt` | 73.3 ms ± 6.1 | 13.0 ms ± 1.3 | 5.62 |
| tail | `cat text.txt \| tail -n 10` | 267 ms ± 18 | 117 ms ± 6 | 2.29 |
| tee | `tee` (入力 `text.txt`) | 176 ms ± 29 | 9.00 ms ± 1.78 | 19.58 |
| tee | `tee w/o1` (入力 `text.txt`) | 379 ms ± 32 | 159 ms ± 11 | 2.38 |
| tr | `tr a-z A-Z` (入力 `text.txt`) | 526 ms ± 26 | 150 ms ± 6 | 3.50 |
| tr | `tr a-z A-Z` (C.UTF-8、入力 `text.txt`) | 527 ms ± 36 | 158 ms ± 11 | 3.34 |
| tr | `tr -d aeiou` (入力 `text.txt`) | 1.74 s ± 0.03 | 149 ms ± 8 | 11.68 |
| tsort | `tsort dag.txt` | 2.18 s ± 0.14 | 205 ms ± 26 | 10.63 |
| unexpand | `unexpand tsv-exp.txt` | 1.00 s ± 0.09 | 217 ms ± 19 | 4.61 |
| unexpand | `unexpand -a tsv-exp.txt` | 2.47 s ± 0.14 | 723 ms ± 32 | 3.42 |
| uniq | `uniq sorted.txt` | 344 ms ± 20 | 101 ms ± 9 | 3.41 |
| uniq | `uniq -c sorted.txt` | 460 ms ± 38 | 124 ms ± 12 | 3.72 |
| uniq | `uniq -i sorted.txt` (C.UTF-8) | 363 ms ± 56 | 119 ms ± 16 | 3.06 |
| wc | `wc text.txt` | 5.94 s ± 0.50 | 59.5 ms ± 7.4 | 99.67 |
| wc | `wc text.txt` (C.UTF-8) | 1.62 s ± 0.05 | 70.2 ms ± 6.9 | 23.01 |
| wc | `wc -l text.txt` | 53.5 ms ± 3.4 | 36.2 ms ± 2.2 | 1.48 |
| wc | `cat text.txt \| wc` | 6.48 s ± 0.44 | 113 ms ± 9 | 57.21 |

### ファイル操作

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| chcon | `chcon -R u:r:t:s0 ctree` | 81.0 ms ± 9.7 | 75.9 ms ± 12.0 | 1.07 |
| chcon | `chcon u:r:t:s0 ctree/d000/f000` (-N) | 1.52 ms ± 0.26 | 1.38 ms ± 0.16 | 1.10 |
| chgrp | `chgrp -R 0 tree` | 47.6 ms ± 5.7 | 48.0 ms ± 6.1 | 0.99 |
| chmod | `chmod -R u+w tree` | 54.9 ms ± 7.0 | 56.7 ms ± 6.4 | 0.97 |
| chmod | `chmod 644 w/one` (-N) | 1.34 ms ± 0.20 | 1.34 ms ± 0.20 | 1.00 |
| chown | `chown -R 0:0 tree` | 48.5 ms ± 6.3 | 47.1 ms ± 6.8 | 1.03 |
| chown | `chown 0:0 w/one` (-N) | 1.48 ms ± 0.22 | 1.50 ms ± 0.16 | 0.99 |
| cp | `cp rand-256m.bin w/out` | 84.4 ms ± 7.9 | 87.4 ms ± 8.3 | 0.97 |
| cp | `cp -r tree w/tree` | 316 ms ± 60 | 256 ms ± 51 | 1.23 |
| cp | `cp -r tree w/tree` (tmpfs) | 258 ms ± 47 | 135 ms ± 21 | 1.92 |
| dd | `dd if=rand-512m.bin of=/dev/null bs=1M` | 77.0 ms ± 5.1 | 6.80 ms ± 0.88 | 11.33 |
| dd | `dd if=rand-512m.bin of=/dev/null` | 521 ms ± 86 | 6.38 ms ± 0.85 | 81.66 |
| dd | `dd if=text.txt bs=1M conv=ucase` | 370 ms ± 21 | 175 ms ± 10 | 2.11 |
| dd | `dd if=rand-512m.bin bs=1M \| cat > /dev/null` (読み手は GNU の cat) | 473 ms ± 17 | 83.8 ms ± 6.0 | 5.64 |
| df | `df` (-N) | 1.59 ms ± 0.21 | 1.61 ms ± 0.18 | 0.99 |
| df | `df -h /` (-N) | 1.54 ms ± 0.21 | 1.49 ms ± 0.15 | 1.03 |
| dir | `dir lsdir` | 32.6 ms ± 4.8 | 16.3 ms ± 2.3 | 2.00 |
| du | `du -s tree` | 27.5 ms ± 4.1 | 25.5 ms ± 4.6 | 1.08 |
| du | `du -a tree` | 107 ms ± 31 | 28.9 ms ± 4.1 | 3.69 |
| install | `install rand-256m.bin w/out` | 84.3 ms ± 8.3 | 85.7 ms ± 8.3 | 0.98 |
| install | `install -d w/a/b/c` (-N) | 1.59 ms ± 0.19 | 1.41 ms ± 0.18 | 1.13 |
| link | `link w/a w/b` (-N) | 1.34 ms ± 0.40 | 1.36 ms ± 0.36 | 0.99 |
| ln | `ln -t w/dst lnsrc/*` | 46.9 ms ± 7.8 | 46.3 ms ± 7.4 | 1.01 |
| ln | `ln -s -t w/dst lnsrc/*` | 54.3 ms ± 8.5 | 56.1 ms ± 8.4 | 0.97 |
| ln | `ln -s -t w/dst lnsrc/*` (tmpfs) | 19.7 ms ± 1.9 | 18.8 ms ± 2.2 | 1.05 |
| ls | `ls lsdir` | 28.6 ms ± 4.4 | 16.9 ms ± 2.3 | 1.69 |
| ls | `ls -l lsdir` | 130 ms ± 24 | 79.7 ms ± 12.8 | 1.63 |
| ls | `ls -lR tree` (C.UTF-8) | 77.9 ms ± 14.1 | 45.1 ms ± 7.3 | 1.73 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` | 153 ms ± 25 | 145 ms ± 22 | 1.05 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` (tmpfs) | 54.5 ms ± 8.1 | 34.1 ms ± 5.5 | 1.60 |
| mkdir | `mkdir w/e` (-N) | 1.45 ms ± 0.22 | 1.29 ms ± 0.20 | 1.13 |
| mkfifo | `mkfifo w/f` (-N) | 1.54 ms ± 0.16 | 1.39 ms ± 0.25 | 1.10 |
| mknod | `mknod w/f p` (-N) | 1.52 ms ± 0.21 | 1.29 ms ± 0.18 | 1.18 |
| mktemp | `mktemp -p w` (-N) ※1 | 1.33 ms ± 0.17 | 1.32 ms ± 0.16 | 1.01 |
| mktemp | `mktemp -u -p w XXXXXXXXXX` (-N) ※1 | 1.30 ms ± 0.17 | 1.31 ms ± 0.18 | 1.00 |
| mv | `mv w/a w/b` (-N) | 1.51 ms ± 0.19 | 1.30 ms ± 0.19 | 1.16 |
| mv | `mv -t w/dst w/files/*` | 30.7 ms ± 5.7 | 33.4 ms ± 5.2 | 0.92 |
| pathchk | `pathchk /usr/bin/sort` (-N) | 1.30 ms ± 0.16 | 1.33 ms ± 0.19 | 0.98 |
| pathchk | `xargs -0 -a list0 pathchk -p` | 193 ms ± 7 | 152 ms ± 5 | 1.26 |
| readlink | `readlink -f /usr/bin/ls` (-N) | 1.22 ms ± 0.15 | 1.24 ms ± 0.16 | 0.99 |
| readlink | `xargs -0 -a list0 readlink -f` | 495 ms ± 14 | 247 ms ± 6 | 2.01 |
| realpath | `realpath .` (-N) | 1.25 ms ± 0.19 | 1.24 ms ± 0.16 | 1.01 |
| realpath | `xargs -0 -a list0 realpath -q` | 503 ms ± 31 | 274 ms ± 9 | 1.83 |
| rm | `rm -rf w/tree` | 310 ms ± 30 | 307 ms ± 19 | 1.01 |
| rm | `rm -rf w/tree` (tmpfs) | 66.8 ms ± 4.3 | 62.4 ms ± 9.6 | 1.07 |
| rm | `rm nonexistent` (-N) | 1.28 ms ± 0.22 | 1.29 ms ± 0.28 | 1.00 |
| rmdir | `rmdir w/d/*` | 804 ms ± 62 | 824 ms ± 69 | 0.98 |
| rmdir | `rmdir w/d/*` (tmpfs) | 33.2 ms ± 5.2 | 32.4 ms ± 5.4 | 1.02 |
| rmdir | `rmdir -p w/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x` | 3.70 ms ± 0.81 | 3.73 ms ± 0.76 | 0.99 |
| shred | `shred -n 1 w/rand-64m.bin` | 130 ms ± 14 | 44.2 ms ± 2.2 | 2.94 |
| shred | `shred -n 0 -z w/rand-64m.bin` | 89.7 ms ± 11.6 | 38.5 ms ± 3.1 | 2.33 |
| stat | `stat lnsrc/*` | 79.1 ms ± 11.4 | 30.3 ms ± 5.0 | 2.61 |
| stat | `stat -c %s lnsrc/*` | 12.3 ms ± 1.3 | 11.6 ms ± 1.2 | 1.06 |
| stat | `stat text.txt` (-N) | 1.63 ms ± 0.21 | 1.55 ms ± 0.23 | 1.06 |
| sync | `sync small3.txt` (-N) | 1.29 ms ± 0.15 | 1.24 ms ± 0.17 | 1.04 |
| touch | `touch w/a` (-N) | 1.32 ms ± 0.19 | 1.31 ms ± 0.17 | 1.01 |
| touch | `touch w/files/*` | 17.0 ms ± 2.4 | 17.1 ms ± 2.3 | 1.00 |
| truncate | `truncate -s 1M w/a` (-N) | 1.21 ms ± 0.14 | 1.22 ms ± 0.17 | 1.00 |
| unlink | `unlink w/a` (-N) | 1.33 ms ± 0.17 | 1.32 ms ± 0.15 | 1.01 |
| vdir | `vdir lsdir` | 135 ms ± 23 | 83.1 ms ± 12.5 | 1.63 |

### ハッシュ・符号化

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| b2sum | `b2sum rand-512m.bin` | 915 ms ± 80 | 967 ms ± 201 | 0.95 |
| b2sum | `b2sum files16k/*` | 191 ms ± 36 | 42.6 ms ± 4.8 | 4.49 |
| base32 | `base32 rand-256m.bin` | 614 ms ± 54 | 263 ms ± 16 | 2.34 |
| base32 | `base32 -d rand-256m.b32` | 1.30 s ± 0.23 | 372 ms ± 76 | 3.50 |
| base64 | `base64 rand-256m.bin` | 540 ms ± 43 | 205 ms ± 15 | 2.63 |
| base64 | `base64 -d rand-256m.b64` | 1.58 s ± 0.28 | 280 ms ± 26 | 5.65 |
| base64 | `base64 small3.txt` (-N) | 1.24 ms ± 0.23 | 1.33 ms ± 0.19 | 0.93 |
| basenc | `basenc --base64url rand-64m.bin` | 291 ms ± 50 | 56.7 ms ± 6.2 | 5.13 |
| basenc | `basenc --base16 -d rand-64m.b16` | 1.04 s ± 0.10 | 147 ms ± 33 | 7.08 |
| cksum | `cksum rand-512m.bin` | 110 ms ± 13 | 63.9 ms ± 5.9 | 1.72 |
| cksum | `cksum -a sha256 rand-512m.bin` | 469 ms ± 21 | 489 ms ± 34 | 0.96 |
| cksum | `cksum many/*` | 13.6 ms ± 2.8 | 10.8 ms ± 2.3 | 1.26 |
| cksum | `cat rand-512m.bin \| cksum` | 333 ms ± 14 | 202 ms ± 10 | 1.65 |
| md5sum | `md5sum rand-512m.bin` | 984 ms ± 20 | 959 ms ± 28 | 1.03 |
| md5sum | `md5sum many/*` | 20.5 ms ± 2.8 | 16.6 ms ± 2.4 | 1.24 |
| md5sum | `md5sum files16k/*` | 186 ms ± 10 | 41.7 ms ± 1.8 | 4.47 |
| sha1sum | `sha1sum rand-512m.bin` | 483 ms ± 59 | 457 ms ± 45 | 1.06 |
| sha224sum | `sha224sum rand-512m.bin` | 470 ms ± 27 | 470 ms ± 19 | 1.00 |
| sha256sum | `sha256sum rand-512m.bin` | 469 ms ± 20 | 470 ms ± 34 | 1.00 |
| sha256sum | `sha256sum many/*` | 19.3 ms ± 2.8 | 13.1 ms ± 2.5 | 1.47 |
| sha256sum | `sha256sum small3.txt` (-N) | 1.50 ms ± 0.20 | 1.23 ms ± 0.19 | 1.23 |
| sha256sum | `sha256sum files16k/*` | 129 ms ± 14 | 27.0 ms ± 1.8 | 4.78 |
| sha256sum | `sha256sum files16k/*` (`OMP_NUM_THREADS=1`) | 124 ms ± 13 | 102 ms ± 9 | 1.22 |
| sha384sum | `sha384sum rand-512m.bin` | 1.04 s ± 0.12 | 1.07 s ± 0.21 | 0.97 |
| sha512sum | `sha512sum rand-512m.bin` | 1.13 s ± 0.21 | 1.18 s ± 0.14 | 0.96 |
| sum | `sum rand-512m.bin` | 1.10 s ± 0.03 | 470 ms ± 10 | 2.34 |
| sum | `sum -s rand-512m.bin` | 132 ms ± 16 | 68.7 ms ± 6.0 | 1.92 |

### 情報表示

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| arch | `arch` (-N) | 1.31 ms ± 0.18 | 1.33 ms ± 0.18 | 0.98 |
| date | `date -d "2024-01-01 12:00 +1 day"` (`TZ=Asia/Tokyo`、-N) | 1.27 ms ± 0.17 | 1.26 ms ± 0.17 | 1.01 |
| env | `env` (-N) | 1.36 ms ± 0.21 | 1.35 ms ± 0.18 | 1.01 |
| env | `env -i A=1 /usr/bin/true` (-N) | 2.17 ms ± 0.33 | 2.21 ms ± 0.26 | 0.98 |
| groups | `groups` (-N) | 1.40 ms ± 0.22 | 1.39 ms ± 0.21 | 1.01 |
| hostid | `hostid` (-N) | 1.41 ms ± 0.21 | 1.32 ms ± 0.20 | 1.06 |
| hostname | `hostname` (-N) | 1.28 ms ± 0.19 | 1.29 ms ± 0.24 | 0.99 |
| id | `id` (-N) | 1.48 ms ± 0.20 | 1.41 ms ± 0.18 | 1.05 |
| id | `id -Gn` (-N) | 1.45 ms ± 0.21 | 1.44 ms ± 0.18 | 1.01 |
| logname | `logname` (-N) | 1.33 ms ± 0.19 | 1.37 ms ± 0.18 | 0.97 |
| nproc | `nproc` (-N) | 1.31 ms ± 0.16 | 1.29 ms ± 0.21 | 1.02 |
| pinky | `pinky` (-N) | 1.33 ms ± 0.18 | 1.34 ms ± 0.18 | 0.99 |
| pinky | `pinky -l root` (-N) | 1.40 ms ± 0.16 | 1.43 ms ± 0.16 | 0.98 |
| printenv | `printenv HOME` (-N) | 1.27 ms ± 0.20 | 1.26 ms ± 0.20 | 1.01 |
| printenv | `printenv` (-N) | 1.27 ms ± 0.22 | 1.33 ms ± 0.19 | 0.96 |
| pwd | `pwd` (-N) | 1.27 ms ± 0.19 | 1.24 ms ± 0.16 | 1.03 |
| stty | `stty -F pty -a` (-N) | 1.35 ms ± 0.21 | 1.31 ms ± 0.18 | 1.03 |
| stty | `stty -F pty -g` (-N) | 1.36 ms ± 0.31 | 1.30 ms ± 0.21 | 1.04 |
| tty | `tty` (入力 `/dev/null`、-N) | 1.30 ms ± 0.20 | 1.31 ms ± 0.18 | 0.99 |
| uname | `uname -a` (-N) | 1.30 ms ± 0.19 | 1.32 ms ± 0.20 | 0.98 |
| uptime | `uptime` (-N) | 1.38 ms ± 0.17 | 1.35 ms ± 0.18 | 1.02 |
| uptime | `uptime wtmp.big` | 241 ms ± 37 | 18.6 ms ± 2.2 | 12.93 |
| users | `users` (-N) | 1.32 ms ± 0.16 | 1.35 ms ± 0.21 | 0.98 |
| users | `users wtmp.big` | 257 ms ± 32 | 21.0 ms ± 2.4 | 12.26 |
| who | `who -a` (-N) | 1.41 ms ± 0.24 | 1.34 ms ± 0.20 | 1.05 |
| who | `who wtmp.big` | 535 ms ± 95 | 125 ms ± 18 | 4.27 |
| whoami | `whoami` (-N) | 1.38 ms ± 0.23 | 1.39 ms ± 0.25 | 0.99 |

### その他

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| [ | `[ 1 -lt 2 ]` (-N) | 1.29 ms ± 0.18 | 1.28 ms ± 0.16 | 1.01 |
| basename | `basename /usr/bin/sort` (-N) | 1.31 ms ± 0.18 | 1.29 ms ± 0.16 | 1.01 |
| basename | `basename -a -s .txt $(seq -f /a/b/%g.txt 3000)` | 4.84 ms ± 0.63 | 4.71 ms ± 0.63 | 1.03 |
| chroot | `chroot / /usr/bin/true` (-N) | 2.14 ms ± 0.28 | 2.29 ms ± 0.27 | 0.93 |
| dirname | `dirname /usr/bin/sort` (-N) | 1.24 ms ± 0.18 | 1.25 ms ± 0.19 | 0.99 |
| echo | `echo hello world` (-N) | 1.29 ms ± 0.20 | 1.28 ms ± 0.17 | 1.01 |
| expr | `expr 1 + 2` (-N) | 1.37 ms ± 0.17 | 1.27 ms ± 0.19 | 1.08 |
| expr | `expr foo.tar.gz : ".*\.\(.*\)"` (-N) | 1.38 ms ± 0.20 | 1.30 ms ± 0.18 | 1.06 |
| false | `false` (-N) | 1.29 ms ± 0.20 | 1.32 ms ± 0.18 | 0.98 |
| kill | `kill -l` (-N) | 1.37 ms ± 0.27 | 1.36 ms ± 0.18 | 1.01 |
| kill | `kill -0 1` (-N) | 1.38 ms ± 0.24 | 1.37 ms ± 0.16 | 1.01 |
| nice | `nice -n 5 /usr/bin/true` (-N) | 2.27 ms ± 0.28 | 2.27 ms ± 0.32 | 1.00 |
| nohup | `nohup /usr/bin/true` (-N) | 2.20 ms ± 0.29 | 2.28 ms ± 0.29 | 0.96 |
| printf | `printf "%d %x %5.2f\n" 42 255 3.14159` (-N) | 1.33 ms ± 0.16 | 1.31 ms ± 0.18 | 1.01 |
| printf | `printf "%d\n" $(seq 100000)` | 54.4 ms ± 7.9 | 35.1 ms ± 3.3 | 1.55 |
| runcon | `runcon` (-N) | 1.57 ms ± 0.17 | 1.37 ms ± 0.14 | 1.15 |
| sleep | `sleep 0` (-N) | 1.41 ms ± 0.22 | 1.28 ms ± 0.19 | 1.10 |
| stdbuf | `stdbuf -oL /usr/bin/true` (-N) | 2.26 ms ± 0.29 | 2.25 ms ± 0.27 | 1.00 |
| test | `test -f text.txt` (-N) | 1.27 ms ± 0.17 | 1.28 ms ± 0.20 | 0.99 |
| timeout | `timeout 10 /usr/bin/true` (-N) | 2.58 ms ± 0.29 | 2.59 ms ± 0.26 | 1.00 |
| true | `true` (-N) | 1.25 ms ± 0.17 | 1.25 ms ± 0.22 | 1.00 |
| yes | `yes \| head -c 2G` (読み手は GNU の head) | 3.78 s ± 0.17 | 3.78 s ± 0.22 | 1.00 |
| yes | `yes \| head -c 2G` (読み手は fast-shell の head) | 753 ms ± 52 | 184 ms ± 15 | 4.09 |

### 集計

| 対象 | ケースの数 | 速度比の中央値 | 最小 | 最大 |
|---|---:|---:|---:|---:|
| 全体 | 210 | 1.50 | 0.92 | 99.67 |
| テキスト処理 | 73 | 3.90 | 1.04 | 99.67 |
| ファイル操作 | 60 | 1.06 | 0.92 | 81.66 |
| ハッシュ・符号化 | 27 | 1.47 | 0.93 | 7.08 |
| 情報表示 | 27 | 1.01 | 0.96 | 12.93 |
| その他 | 23 | 1.01 | 0.93 | 4.09 |
| 起動時間のケース (-N) | 67 | 1.01 | 0.93 | 1.23 |
| それ以外 | 143 | 2.63 | 0.92 | 99.67 |

コマンドの数: 108、ケースの数: 210

起動時間のケース (-N) は 67 件のうち 29 件が GNU より遅い。差 (fast-shell − GNU) の中央値は -0.01 ms (最小 -0.28 ms、最大 +0.16 ms)。

### GNU より遅いケース (速度比 < 1。起動時間のケースを除く)

丸める前の速度比で判定した (表示が 1.00 でも 1 未満のものを含む)。

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| mv | `mv -t w/dst w/files/*` | 30.7 ms ± 5.7 | 33.4 ms ± 5.2 | 0.92 |
| b2sum | `b2sum rand-512m.bin` | 915 ms ± 80 | 967 ms ± 201 | 0.95 |
| cksum | `cksum -a sha256 rand-512m.bin` | 469 ms ± 21 | 489 ms ± 34 | 0.96 |
| sha512sum | `sha512sum rand-512m.bin` | 1.13 s ± 0.21 | 1.18 s ± 0.14 | 0.96 |
| cp | `cp rand-256m.bin w/out` | 84.4 ms ± 7.9 | 87.4 ms ± 8.3 | 0.97 |
| ln | `ln -s -t w/dst lnsrc/*` | 54.3 ms ± 8.5 | 56.1 ms ± 8.4 | 0.97 |
| chmod | `chmod -R u+w tree` | 54.9 ms ± 7.0 | 56.7 ms ± 6.4 | 0.97 |
| sha384sum | `sha384sum rand-512m.bin` | 1.04 s ± 0.12 | 1.07 s ± 0.21 | 0.97 |
| rmdir | `rmdir w/d/*` | 804 ms ± 62 | 824 ms ± 69 | 0.98 |
| install | `install rand-256m.bin w/out` | 84.3 ms ± 8.3 | 85.7 ms ± 8.3 | 0.98 |
| chgrp | `chgrp -R 0 tree` | 47.6 ms ± 5.7 | 48.0 ms ± 6.1 | 0.99 |
| rmdir | `rmdir -p w/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x` | 3.70 ms ± 0.81 | 3.73 ms ± 0.76 | 0.99 |
| touch | `touch w/files/*` | 17.0 ms ± 2.4 | 17.1 ms ± 2.3 | 1.00 |
| sha256sum | `sha256sum rand-512m.bin` | 469 ms ± 20 | 470 ms ± 34 | 1.00 |

## 前回からの変化

前回と同じ 195 ケースの速度比の比較。

| 対象 | ケースの数 | 中央値 (前回 → 今回) | 幾何平均 (前回 → 今回) | 1 未満のケース (前回 → 今回) |
|---|---:|---:|---:|---:|
| 全体 | 195 | 1.27 → 1.23 | 1.88 → 2.04 | 50 → 43 |
| 起動時間のケース (-N) | 67 | 1.00 → 1.01 | 1.01 → 1.02 | 34 → 29 |
| それ以外 | 128 | 2.13 → 2.54 | 2.60 → 2.94 | 16 → 14 |

- 0.9〜1.1 を同程度とみると、GNU より速いケースは 104 → 106 件、同程度は 90 → 89 件、遅いケースは 1 → 0 件。
- 今回足した 15 ケースを含む 210 件では、中央値 1.50・幾何平均 2.12 (起動時間のケースを除く 143 件では 2.63・2.99)。
  足したケースは今回までに速くした処理から選んだので、前回とは上の 195 件で比べる。

### 速くなったケース (主なもの)

交互に計測したケースから、主なものを抜き出した。「変更」は変更の内容から判断したもので、PR ごとの切り分けはしていない。

| ケース | 前回 | 今回 | 交互: alpha.2 | 交互: 前回の main | 交互: 今回 | 時間の比 (前回の main / 今回) | 変更 |
|---|---:|---:|---:|---:|---:|---:|---|
| `tr a-z A-Z` | 1.80 | 3.50 | 1.87 | 1.79 | 3.15 | 1.75 (1.73〜1.91) | 出力のパイプを 256 KiB に広げる (#184) |
| `tr -d aeiou` | 7.69 | 11.68 | 6.66 | 7.69 | 11.04 | 1.45 (1.38〜1.53) | 出力のパイプを 256 KiB に広げる (#184) |
| `head -n 1000000 text.txt` | 2.42 | 4.40 | 2.45 | 2.45 | 4.20 | 1.72 (1.62〜1.89) | 出力のパイプを 256 KiB に広げる (#184) |
| `seq 1 50000000` | 2.10 | 3.13 | 2.06 | 2.05 | 3.29 | 1.60 (1.57〜1.65) | 出力のパイプを 256 KiB に広げる (#184) |
| `seq 0 0.1 1000000` | 28.27 | 36.38 | 3.31 | 28.05 | 43.16 | 1.58 (1.46〜1.65) | 出力のパイプを 256 KiB に広げる (#184) |
| `od -A x -t x1z rand-16m.bin` | 21.44 | 34.77 | 18.18 | 22.66 | 30.06 | 1.36 (1.28〜1.43) | 出力のパイプを 256 KiB に広げる (#184) |
| `paste -s text-64m.txt` | 4.37 | 8.52 | 4.68 | 4.95 | 7.92 | 1.64 (1.59〜1.69) | 出力のパイプを 256 KiB に広げる (#184) |
| `tee w/o1` (入力 `text.txt`) | 1.66 | 2.38 | 1.34 | 1.30 | 2.09 | 1.63 (1.52〜1.67) | 同上 (#186) |
| `base64 rand-256m.bin` | 1.68 | 2.63 | 1.27 | 1.23 | 1.98 | 1.63 (1.52〜1.67) | 出力のパイプを 256 KiB に広げる (#184) |
| `base32 rand-256m.bin` | 1.32 | 2.34 | 1.09 | 1.06 | 2.08 | 1.96 (1.89〜2.05) | 出力のパイプを 256 KiB に広げる (#184) |
| `basenc --base64url rand-64m.bin` | 2.60 | 5.13 | 2.66 | 2.57 | 4.01 | 1.56 (1.44〜1.68) | 符号化の AVX2 化 (#181) と出力のパイプ (#184) |
| `comm c1.txt c2.txt` | 3.18 | 4.17 | 2.91 | 2.79 | 4.95 | 1.79 (1.50〜1.93) | 行の突き合わせを軽くする (#189) |
| `comm -12 c1.txt c2.txt` | 1.83 | 4.08 | 2.18 | 2.22 | 4.32 | 1.89 (1.71〜2.10) | 同上 |
| `tac text.txt` | 1.58 | 3.08 | 1.41 | 1.51 | 3.03 | 1.97 (1.83〜2.12) | 区切りをビットマスクでたどる (#189) |
| `tac -s "e " text-64m.txt` | 1.59 | 3.89 | 1.54 | 1.57 | 4.29 | 2.76 (2.60〜2.94) | 同上 |
| `tac short.txt` | - | 4.23 | 1.14 | 1.27 | 4.07 | 3.27 (2.53〜3.54) | 同上 |
| `tac blank.txt` | - | 2.65 | 0.77 | 0.89 | 2.59 | 2.90 (2.66〜3.06) | 同上 |
| `paste short.txt short.txt` | - | 4.13 | 1.23 | 1.27 | 4.51 | 3.63 (3.36〜3.66) | 短い行をまとめて並べる (#189・#192) |
| `paste blank.txt blank.txt` | - | 1.65 | 0.56 | 0.60 | 1.70 | 2.90 (2.61〜3.15) | 同上 |
| `cat -A short.txt` | - | 2.36 | 1.36 | 1.36 | 2.39 | 1.75 (1.71〜1.82) | 整形の短い行と空行 (#192) |
| `sort -n text-64m.txt` | 2.81 | 4.26 | 1.21 | 2.44 | 4.00 | 1.60 (1.59〜1.73) | 値の等しい行だけ続きを読み直す (#182) |
| `sort log.txt` | - | 3.50 | 1.59 | 1.52 | 3.06 | 1.95 (1.91〜2.07) | 同上 |
| `sort -k2,2 -k4,4 -k3,3 log.txt` | - | 8.67 | 1.10 | 1.04 | 7.68 | 7.08 (6.28〜7.84) | 同上と、複数のキーの範囲の求め方 (#191) |
| `sort -c short-sorted.txt` | - | 1.52 | 0.36 | 0.32 | 1.71 | 5.58 (4.27〜5.75) | 短い行の `-c` (#191) |
| `sha256sum files16k/*` | - | 4.78 | 1.07 | 1.13 | 3.87 | 3.48 (3.29〜3.65) | 多数のファイルを並列に計算する (#188) |
| `md5sum files16k/*` | - | 4.47 | 1.08 | 1.09 | 3.92 | 3.61 (3.56〜3.74) | 同上 |
| `b2sum files16k/*` | - | 4.49 | 1.29 | 1.30 | 4.15 | 3.24 (3.08〜3.89) | 同上 |
| `sha256sum files16k/*` (`OMP_NUM_THREADS=1`) | - | 1.22 | 1.19 | 1.17 | 1.16 | 1.00 (0.95〜1.04) | 並列にしない (参考) |
| `cat text.txt \| wc` | - | 57.21 | 14.95 | 27.97 | 41.25 | 1.48 (1.41〜1.55) | 入力のパイプを 256 KiB に広げる (#187) |
| `cat rand-512m.bin \| cksum` | - | 1.65 | 1.00 | 1.02 | 1.67 | 1.66 (1.57〜1.71) | 同上 |
| `users wtmp.big` | 3.81 | 12.26 | 5.36 | 5.61 | 10.38 | 2.04 (1.73〜2.26) | 切り分けていない |
| `uptime wtmp.big` | 4.54 | 12.93 | 6.56 | 6.74 | 11.02 | 1.61 (1.52〜1.66) | 切り分けていない |
| `sha512sum rand-512m.bin` | 0.89 | 0.96 | 0.73・0.69 | 0.88・0.89 | 1.08・0.92 | 1.14 (1.04〜1.24)・1.07 (1.00〜1.17) | SHA-512 の圧縮関数を書き直す (#175) |
| `sha384sum rand-512m.bin` | 1.04 | 0.97 | 0.76・0.73 | 1.00・0.92 | 1.03・1.03 | 1.10 (0.93〜1.15)・1.09 (1.05〜1.18) | 同上 |

`sort -c` の短い行・空行の `paste`・空行の `tac` は、前回の main では GNU より遅かった (0.32・0.60・0.89)。

### 速度比が 1 割以上下がったケース

| ケース | 前回 | 今回 | 交互: alpha.2 | 交互: 前回の main | 交互: 今回 | 時間の比 (前回の main / 今回) |
|---|---:|---:|---:|---:|---:|---:|
| `yes \| head -c 2G` (読み手は fast-shell の head) | 10.83 | 4.09 | 6.87 | 7.17 | 3.62 | 0.51 (0.43〜0.58) |
| `dircolors -b big_ext.txt` | 2.50 | 1.88 | 2.15 | 2.09 | 2.02 | 0.95 (0.90〜1.00) |
| `join j1.txt j2.txt` | 3.29 | 2.72 | 2.27 | 2.77 | 2.85 | 1.02 (0.90〜1.06) |
| `b2sum rand-512m.bin` | 1.14 | 0.95 | 1.16・1.01 | 0.89・1.07 | 1.17・1.17 | 1.07 (0.96〜1.39)・1.08 (0.99〜1.17) |
| `head -n -10 text.txt` | 27.09 | 22.71 | 4.36 | 4.63 | 3.55 | 0.78 (0.74〜0.80) |
| `cat text.txt \| tail -n 10` | 2.69 | 2.29 | 2.28 | 2.46 | 2.39 | 0.99 (0.93〜1.04) |
| `expand tsv.txt` | 4.01 | 3.42 | 3.86 | 3.97 | 3.56 | 0.90 (0.85〜0.98) |
| `fmt -u -w 40 text-64m.txt` | 1.93 | 1.71 | 1.75 | 1.66 | 1.76 | 1.05 (1.00〜1.16) |
| `nl -ba text-64m.txt` | 5.35 | 4.74 | 4.69 | 4.68 | 4.72 | 0.99 (0.97〜1.05) |
| `shuf --random-source=rand-256m.bin -i 1-10000000` | 6.89 | 6.12 | 6.51 | 6.42 | 6.31 | 0.99 (0.91〜1.09) |
| `cat text.txt` | 19.60 | 17.53 | 4.45 | 4.52 | 3.44 | 0.79 (0.77〜0.82) |

このうち、交互の計測でも前回の main より遅くなったのは `yes | head -c 2G`・`head -n -10`・`cat`・`dircolors` の 4 件。ほかの 7 件は、
交互の計測で差がはっきりしないか、確かめ直すと差が小さく、計測の揺れとみられる (`expand` は下の「v0.1.0-alpha.2 より
遅いケース」を参照)。

上の表に出ない悪化もある。`tee < text.txt` は、hyperfine の速度比では 19.56 → 19.58 と変わらないが、交互に計測すると
遅くなっていた (次の表。41 回ずつ)。hyperfine は読み手の時間がほとんどかからず、パイプの読み書きの速さの差が比に出にくい。
交互に計測していないケースには、同じように気付いていない悪化がありうる。

| ケース | 時間 (GNU / alpha.2 / 前回の main / 今回) | 時間の比 (前回の main / 今回) | 交互: 今回 (GNU との速度比) |
|---|---:|---:|---:|
| `tee < text.txt` | 120.3 / 40.7 / 40.6 / 51.5 ms | 0.78 (0.76〜0.81) | 2.34 |
| `tail -n 1000000 text.txt` | 62.5 / 18.6 / 18.1 / 20.2 ms | 0.89 (0.85〜0.93) | 3.10 |

- **`splice` によるパイプへのコピー (`cat text.txt`・`tee < text.txt`・`head -n -10`・`yes | head -c 2G`・`tail -n 1000000`)**: `splice` で
  広げるパイプの容量を 1 MiB から 256 KiB に下げた (#186) ため。この変更の直前と直後のビルドを交互に計測した時間の比は、
  順に 0.80・0.77・0.83・0.49・0.87。1 MiB に広げるとユーザーごとの上限に早く達し、他のプログラムのパイプまで遅くなるのを
  避けるための意図した変更 (ルートの README の「パイプの容量の変更 (Linux)」を参照)。それでも GNU より速く、交互の計測での
  速度比は `tee` が 2.3、ほかは 3.0 以上。実際の読み手が続く `cat text.txt | wc -c` は 3.13 → 3.26 で、下がっていない。
- **`dircolors -b big_ext.txt`** (200 万行の設定): 121 回の計測で前回の main との時間の比が 0.96 (0.95〜0.97)。#194 の前は
  1.06 (1.05〜1.07) で、#194 で約 1 割遅くなった。実行する命令の数は同じ (差は 100 万分の 1 以下) なので、機械語の配置の
  違いとみられる。GNU の約 2 倍速いことは変わらない。この 121 回の計測と命令の数は一時的な計測で、生データは残していない。

表の条件 (1 割以上の低下) には当たらないが、`cut -c` も空行でない行では数 % 遅くなった。空行をまとめて処理する変更 (#192) で
行ごとの判定が増えたため。#192 の直前と直後のビルドの時間の比は、`cut -c1-2 short.txt` 0.96・`cut -c5 tsv.txt` 0.96 (121 回ずつ。
生データは残していない)。前回の main と今回の比は、計測の回によって 0.91〜0.99 の幅がある。空行だけの入力
(`cut -c1-2 blank.txt`) は同じ変更で 8.0 倍速くなった。

### v0.1.0-alpha.2 より遅いケース

交互に計測した時間の比 (alpha.2 / 今回。1 より小さいと今回のほうが遅い)。複数回計測したものは「・」で区切って全部を書く。

| ケース | 時間の比 (95% 区間) | 判断 |
|---|---:|---|
| `yes \| head -c 2G` | 0.53 (0.48〜0.54)・0.48 (0.45〜0.50) | 遅い |
| `tee < text.txt` | 0.80 (0.77〜0.81) | 遅い |
| `head -n -10 text.txt` | 0.81 (0.77〜0.83)・0.79 (0.75〜0.81) | 遅い |
| `cat text.txt` | 0.82 (0.79〜0.83)・0.78 (0.75〜0.81) | 遅い |
| `tail -n 1000000 text.txt` | 0.91 (0.88〜0.95) | 遅い |
| `dircolors -b big_ext.txt` | 0.96 (0.87〜0.99)・0.92 (0.86〜0.98) | 僅かに遅い (前回の main との比と同じ向き) |
| `expand tsv.txt` | 0.95 (0.93〜0.99)・0.97 (0.94〜0.99) | 僅かな差の候補 |
| `cut -c1-2 short.txt` | 0.95 (0.88〜0.98)・0.96 (0.92〜0.99) | 僅かな差の候補 (#192 の影響) |
| `cut -c5 tsv.txt` | 0.96 (0.91〜1.01) | 同上 |
| `ln -s -t w/dst lnsrc/*` | 1.08 (1.02〜1.15)・0.96 (0.90〜0.99)・0.99 (0.95〜1.09) | 回によって向きが違い、差があるとは言えない (ext4) |

- 判断が「遅い」のものは #186 が理由で、GNU よりは速い (上の「速度比が 1 割以上下がったケース」を参照)。
- 確かめたのは、交互に計測したケースだけ (210 件のうち 83 件)。残りは alpha.2 と直接は比べていないので、これ以外に遅くなった
  ケースが無いとは言えない。`uniq`・`uniq -c` は差がばらつきの範囲で、`fold -s` は今回のほうが速かった。

### GNU より遅いケースの確かめ直し

起動時間のケースを除いて速度比が 1 未満だった 14 件は、どれも 0.92 以上。交互に計測した速度比は次のとおりで、`ln -s` (ext4) は
GNU より数 % 遅い可能性がある。ほかに、繰り返し GNU より遅く出たケースは無い。

| ケース | 交互: 今回 |
|---|---:|
| `mv -t w/dst w/files/*` | 0.94・1.01 |
| `b2sum rand-512m.bin` | 1.17・1.17 |
| `cksum -a sha256 rand-512m.bin` | 1.01 |
| `sha512sum rand-512m.bin` | 1.08・0.92 |
| `sha384sum rand-512m.bin` | 1.03・1.03 |
| `cp rand-256m.bin w/out` | 1.01・1.00 |
| `ln -s -t w/dst lnsrc/*` (ext4) | 0.98・0.90・1.02 |
| `chmod -R u+w tree` | 1.01 |
| `rmdir w/d/*` (ext4) | 1.01 |
| `rmdir -p w/x/x/…` | 1.15 |
| `install rand-256m.bin w/out` | 0.96・1.01 |
| `chgrp -R 0 tree` | 1.00 |
| `touch w/files/*` | 0.98 |
| `sha256sum rand-512m.bin` | 1.01 |

- `sha512sum` は回によって向きが逆で、GNU と同程度。GNU (OpenSSL のアセンブリ) より遅かった前回の main (0.88・0.89) から縮まった。
- `ln -s` (ext4) は、hyperfine (0.97) と交互の計測の 1・2 回目で GNU のほうが速い側に出た (2 回目の組ごとの比は 0.92 (0.86〜0.98))。
  3 回目 (61 回) は差が無かった (1.01 (0.95〜1.05))。前回の main (0.87・0.86・1.02) と alpha.2 (0.90・0.93・1.00) も
  似た傾向で、tmpfs では 1.05。ext4 の上で大量に作るケースは計測の順序の影響を受ける (「まとめ」を参照)。

## まとめ

- **全体**: 108 コマンド・210 ケースで、速度比の中央値は 1.50。起動時間のケース (67 件) を除くと 2.63。カテゴリ別では、
  テキスト処理 3.90、ハッシュ・符号化 1.47、ファイル操作 1.06、情報表示 1.01、その他 1.01 (情報表示・その他は
  ほとんどが起動時間のケース)。テキスト処理に 1 未満のケースは無い。
- **大きく速いもの**:
  - `wc` の既定 (`LC_ALL=C` 100 倍、`C.UTF-8` 23 倍、パイプの入力 57 倍): 単語数を SIMD で数える。GNU 9.4 は `LC_ALL=C` で
    文字ごとに `btowc` を呼ぶため、`C.UTF-8` より遅い。
  - `dd of=/dev/null` (11〜82 倍): `sendfile` で送り、データをユーザー空間に読まない。
  - `cat` (18 倍)・`tee` (20 倍): `splice` でカーネルの中でパイプに書く。読み手の時間がほとんどかからない hyperfine の
    パイプへの値で、`cat text.txt | wc -c` では 3.26 倍。
  - `seq` の小数 36 倍、`od` 18〜35 倍、`head -n -10` 23 倍、`sort -g` の小数 21 倍、`tr -d` 12 倍、複数のキーの `sort` 8.7 倍。
- **並列の計算と CPU 時間**: `sort` と、合計 8 MiB 以上の複数のファイルの `sha256sum`・`md5sum`・`b2sum` などは、複数の
  CPU で並列に計算する。経過時間は短くなるが、CPU 時間の合計は 1 スレッドの場合より増える。同時に動く他の処理があれば、
  経過時間の差は表より小さくなる。
  - 並列の場合と 1 スレッドの場合 (`OMP_NUM_THREADS=1`、`sort` は `--parallel=1`) を、出力を `/dev/null` にして無作為な順に
    15 回ずつ計測した値 (経過時間は中央値、CPU 時間はユーザーとシステムの合計の平均。一時的な計測で、生データは残していない):

    | ケース | 経過時間 (並列 / 1 スレッド) | CPU 時間 (並列 / 1 スレッド) |
    |---|---:|---:|
    | `sha256sum files16k/*` | 30 / 83 ms | 95 / 81 ms |
    | `md5sum files16k/*` | 45 / 142 ms | 152 / 144 ms |
    | `sort sort.txt` | 265 / 580 ms | 701 / 567 ms |
    | `sort log.txt` | 140 / 299 ms | 341 / 284 ms |

    ハッシュの小さいファイルでの増え方は条件で変わる (cksum の README を参照)。
  - GNU のハッシュのコマンドは 1 スレッドで計算するので、並列の分は 1 スレッドどうしの速さの差ではない
    (`sha256sum files16k/*` は `OMP_NUM_THREADS=1` では 1.22 倍)。GNU の `sort` は並列に計算する。
- **起動時間**: 差 (fast-shell − GNU) の中央値は -0.01 ms (最小 -0.28 ms、最大 +0.16 ms) で、GNU と同程度。交互に計測した
  8 件では前回の main との時間の比が 0.98〜1.01 で、起動時間は変わっていない。
- **ディスク (ext4) の上で大量に作る・消すケースの注意** (`mkdir -p`・`cp -r`・`ln -s`・`rm -rf`・`rmdir`): この ext4 は
  ジャーナル無しで、最近削除された inode を割り当てのときに読み飛ばす (カーネルの `recently_deleted`)。`--prepare` が毎回
  多数の inode を消すので、計測が進むほど遅くなり、後に計測する fast-shell が不利になることがある。tmpfs のケースは
  この影響を受けない。
- **除外したもの**: なし。時間で決まる `sleep` は `sleep 0`、`timeout` はすぐ終わるコマンドを包んだ場合、`yes` は
  `head -c 2G` で切った場合だけを測った。`stty` は試験用の擬似端末、`chroot` は `/` への chroot、`hostname`・`chown` 等は
  状態を変えない操作だけを測った。`libstdbuf` は `stdbuf` のケースに含まれる。
- **計測のばらつき**: 共有の仮想マシンの上での計測で、同じケースの 2 回の計測の間でも、ディスクを使うケースは
  ±30% 以上、それ以外も ±10〜20% 程度変わることがある。速度比 0.9〜1.1 の差は、ばらつきの範囲と見るのがよい。
  絶対時間は、他のマシンや前回の値と直接は比べられない。

## 再現のしかた

root で実行する。`chroot`・`chown 0:0`・`chgrp 0`・`unshare` に root の権限が要り、`chcon` の文脈を付ける
データの生成 (`gen-data.sh`) も root で行う。データ (`BENCH_DATA`) はリポジトリの外に置く (中を指定すると
スクリプトが止まる)。tmpfs のケースは `BENCH_TMPFS` (既定 `/dev/shm/fsh-bench-w`) を毎回消して作り直す。

```bash
cargo build --release --locked --workspace
export BENCH_DATA=/path/to/data        # リポジトリの外。約 3.4 GiB
export GNU_SRC_BIN=/path/to/coreutils-9.4/src   # 上流の 9.4 をビルドした src/ (未設定なら kill 等を飛ばす)
bench/gen-data.sh                      # データを作る
bench/check.sh                         # 出力の一致を確かめる ($BENCH_DATA/results/check.tsv)
bench/run.sh                           # 計測する ($BENCH_DATA/results/*.json)
python3 bench/report.py "$BENCH_DATA/results" > table.md
```

- `bench/cases.sh` がケースの一覧 (コマンド行・ロケール・前準備・確認の方法)。`check.sh`・`run.sh` に
  コマンド名を渡すと、そのコマンドのケースだけを実行する (例: `bench/run.sh sort wc`)。
- `bench/prep.sh` は `--prepare` から呼ぶ前準備、`bench/lib.sh` は共通の設定 (実行ファイルの場所など)。
- 計測の環境は `$BENCH_DATA/results/env.txt` に書かれる。
