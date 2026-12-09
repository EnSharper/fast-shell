# ベンチマーク (v0.1.0-alpha.2)

fast-shell v0.1.0-alpha.2 の全コマンド (108 個。`[` と `arch` を含む) を、GNU coreutils 9.4 と
[hyperfine](https://github.com/sharkdp/hyperfine) で比べた結果。計測に使ったスクリプトは
[`bench/`](../bench/) にあり、同じ手順で再現できる (「再現のしかた」を参照)。

各コマンドの README の「計測結果」は、実装したときに別の条件 (入力の大きさ・他の作業との並行など) で
計測したもので、この文書の値とは一致しない。

## 計測の環境

| 項目 | 値 |
|---|---|
| CPU | Intel(R) Xeon(R) Processor @ 2.30GHz (`lscpu` の型番。AVX2・AVX-512・SHA-NI あり) |
| コア数 | 4 (1 コア 1 スレッド。仮想マシン) |
| メモリ | 15 GiB |
| カーネル | Linux 6.18.44 (x86-64) |
| ディストリビューション | Ubuntu 24.04.5 LTS |
| ファイルシステム | ext4 (仮想ディスク)。一部のケースは tmpfs (`/dev/shm`) |
| GNU | coreutils 9.4 (下記) |
| Rust | rustc 1.97.0 (`cargo build --release --locked --workspace`。ワークスペースの release プロファイル: `opt-level = 3`・`lto = "fat"`・`codegen-units = 1`・`panic = "abort"`) |
| fast-shell | 0.1.0-alpha.2 (コミット `6791102`、タグ `v0.1.0-alpha.2` と同じ) |
| hyperfine | 2.0.0 |
| 計測の日付 | 2026-12-08 |

比べた GNU の実行ファイル:

- 原則として Ubuntu の coreutils 9.4 (`/usr/bin`。`chroot` は `/usr/sbin/chroot`)。
- `kill`・`uptime`・`hostname`・`uname`・`arch`・`df` は、上流の coreutils 9.4 のソースからビルドしたもの
  (`/usr/bin` の `kill`・`uptime`・`hostname` は procps・net-tools のもの、`uname`・`arch`・`df` は Ubuntu の
  パッチで出力が違うため。Ubuntu の `df` は devtmpfs・squashfs をダミーとして扱い、表示する行が少ない)。
  計測ではビルドした `src/` を `GNU_SRC_BIN` で指定した。

## 方法

- **hyperfine の設定**: ケースごとに GNU 版と fast-shell 版を続けて計測した。
  - 起動時間が支配的なケース (表の「-N」): `-N` (シェルを使わない)、ウォームアップ 50 回、1000 回
    (`--prepare` で毎回状態を作り直すものは 300 回)。
  - それ以外: ウォームアップ 2 回、10 回以上かつ計 3 秒以上 (`--min-runs 10`。hyperfine の既定の下限)。hyperfine 2.0 は既定でシェルを使わないので、パイプ・`$(...)`・
    ワイルドカードを含むケースだけ `--shell=default` (sh) で実行した。
  - 出力は `--output=pipe` (hyperfine が読むパイプ) に書いた。標準入力を与えるケース (表の「入力」) は
    `--input` を使った。hyperfine はパイプから読んだデータを捨てるだけで、読み手の時間がほとんどかからない。
    このため、パイプへ `splice` 等でカーネルの中で書く fast-shell の `cat`・`tee` などは、実際の読み手が
    続く場合より速度比が大きく出る (「まとめ」を参照。`cat text.txt | wc -c` のケースも測った)。
  - ファイルを作る・消すケースは `--prepare` で毎回作業場所 (`w/`) を作り直した。作業場所がディスクの
    上なら、作り直した後に `sync` して、前の回の書き戻しを済ませてから計測した。
  - `chown`・`chgrp`・`chroot` は `unshare -m -u` の中で実行した。マウント・ホスト名の名前空間を分ける
    だけで、ファイルの変更は分けない (万一マウントやホスト名に触れても外に及ばないようにするための用心。
    変えるのは作業用のデータの所有者だけで、同じ所有者への変更なので内容は変わらない)。
  - 計測は `flock /tmp/fast-shell-bench.lock` で排他し、他の計測やビルドと並行させていない。
- **ロケール**: `LC_ALL=C`。ロケールで処理が変わる主なコマンド (`sort`・`wc`・`tr`・`uniq -i`・`ls -lR`) は
  `LC_ALL=C.UTF-8` も計測した (表の「C.UTF-8」)。`date` は `TZ=Asia/Tokyo`。
- **データ** (`bench/gen-data.sh`・`bench/gen.py` で作る。約 3.2 GiB。乱数の種は固定):
  - テキスト: 1000 語の英単語風の語彙で 1 行 0〜15 語 (`text.txt` 256 MiB、`text-64m.txt` 64 MiB)、
    タブ区切りの 6〜12 列 (`tsv.txt` 160 MiB。`tsv-exp.txt` はそれを GNU の `expand` で展開したもの)、
    `sort` 用のランダムな行 (`sort.txt` 100 MiB / 約 320 万行) と整数 (`num.txt` 200 万行)、`uniq` 用の
    同じ行が 1〜12 回続く 100 MiB (`sorted.txt`)、`join` 用の 400 万行・200 万行 (`j1.txt`・`j2.txt`)、
    `comm` 用の 300 万行・200 万行 (`c1.txt`・`c2.txt`)、`csplit` 用の 10 万行ごとに見出しのある 64 MiB
    (`chap.txt`)、`ptx` 用の 2 MiB など。
  - バイナリ: 乱数 512 MiB (`rand-512m.bin`) と、その先頭 256・64・16 MiB。`base64`・`base32`・`basenc` の
    復号用に GNU で符号化したもの。
  - 数値・その他: `factor` 用の 1〜200 万と 64 ビットの乱数 2 万個、`numfmt` 用の 200 万個 (と GNU の
    `--to=si` で変換したもの)、`tsort` 用の DAG (要素 20 万・関係 100 万)、`date -f` 用の 10 万行、
    `dircolors` 用の 200 万行、10 万件の wtmp (`who`・`users`・`uptime` 用)。
  - ディレクトリ: `tree` (100 ディレクトリ × 200 ファイル。1 割に 100 バイトの中身)、`lsdir` (30,000 項目の
    平らなディレクトリ)、`lnsrc` (空のファイル 5000 個)、`many` (2000 バイトのファイル 1000 個)、
    `list0` (`find /usr -print0`。readlink・realpath・pathchk 用)。
- **出力の一致**: 計測の前に `bench/check.sh` で、すべてのケースの標準出力・終了コード (と、ファイルを作る
  ケースは作ったファイルの内容) が GNU と fast-shell で一致することを確かめた。例外は次のとおり。
  - ※1 `mktemp`: 出力が乱数の名前なので比べていない。
  - `uptime` は時刻と負荷、`date -f` は「N days ago」の行、`df` は使用量が実行の時刻で変わるので、
    数字を除いて比べた。
    `env`・`printenv` は、確認のときにシェルが設定する `_` の行を除いて比べた。
  - 標準エラー出力は、fast-shell がプログラム名にパスを付けない (各 README の「GNU との差異」) 点を除いて
    一致した。`dd` の転送速度の行だけが違う。
- **速度比**: GNU の平均 / fast-shell の平均。1 より大きいほど fast-shell が速い。

## 結果

表は `bench/report.py` の出力をそのまま載せた。時間は平均 ± 標準偏差。「-N」は起動時間のケース、「入力」は標準入力に与えたファイル、「tmpfs」は作業場所を tmpfs に置いたケース。※1 は「方法」の出力の一致の例外。

### テキスト処理

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| cat | `cat text.txt` | 179 ms ± 18 | 8.32 ms ± 2.10 | 21.57 |
| cat | `cat -n text-64m.txt` | 126 ms ± 14 | 98.3 ms ± 9.9 | 1.29 |
| cat | `cat text.txt \| wc -c` (読み手は GNU の wc) | 238 ms ± 19 | 64.9 ms ± 12.5 | 3.67 |
| comm | `comm c1.txt c2.txt` | 708 ms ± 74 | 233 ms ± 37 | 3.04 |
| comm | `comm -12 c1.txt c2.txt` | 415 ms ± 43 | 181 ms ± 32 | 2.29 |
| csplit | `csplit -s -f w/xx chap.txt "/^== Chapter/" "{*}"` | 194 ms ± 24 | 63.9 ms ± 7.6 | 3.03 |
| cut | `cut -f1 tsv.txt` | 483 ms ± 53 | 124 ms ± 14 | 3.90 |
| cut | `cut -f2,5 tsv.txt` | 630 ms ± 54 | 211 ms ± 24 | 2.98 |
| cut | `cut -c5 tsv.txt` | 246 ms ± 19 | 61.8 ms ± 8.6 | 3.98 |
| date | `date -f dates.txt` | 302 ms ± 58 | 174 ms ± 36 | 1.74 |
| dircolors | `dircolors -b big_ext.txt` | 390 ms ± 42 | 168 ms ± 12 | 2.32 |
| expand | `expand tsv.txt` | 1.20 s ± 0.04 | 302 ms ± 28 | 3.98 |
| factor | `factor` (入力 `seq2m.txt`) | 705 ms ± 75 | 240 ms ± 19 | 2.94 |
| factor | `factor` (入力 `rand64.txt`) | 685 ms ± 31 | 333 ms ± 9 | 2.06 |
| fmt | `fmt text-64m.txt` | 921 ms ± 42 | 531 ms ± 86 | 1.74 |
| fmt | `fmt -u -w 40 text-64m.txt` | 908 ms ± 50 | 469 ms ± 84 | 1.93 |
| fold | `fold text.txt` | 1.32 s ± 0.12 | 246 ms ± 25 | 5.39 |
| fold | `fold -s -w 40 text-64m.txt` | 358 ms ± 15 | 97.0 ms ± 8.9 | 3.69 |
| head | `head -n 1000000 text.txt` | 89.0 ms ± 13.3 | 42.1 ms ± 3.5 | 2.11 |
| head | `head -n -10 text.txt` | 213 ms ± 27 | 8.11 ms ± 1.88 | 26.30 |
| join | `join j1.txt j2.txt` | 873 ms ± 86 | 277 ms ± 36 | 3.15 |
| join | `join -v1 j1.txt j2.txt` | 626 ms ± 81 | 261 ms ± 36 | 2.39 |
| nl | `nl text-64m.txt` | 399 ms ± 46 | 82.7 ms ± 7.2 | 4.83 |
| nl | `nl -ba text-64m.txt` | 425 ms ± 47 | 87.0 ms ± 7.3 | 4.89 |
| numfmt | `numfmt --to=si` (入力 `nums.txt`) | 713 ms ± 85 | 508 ms ± 53 | 1.40 |
| numfmt | `numfmt --from=si` (入力 `si.txt`) | 681 ms ± 85 | 383 ms ± 34 | 1.78 |
| od | `od rand-16m.bin` | 1.21 s ± 0.21 | 128 ms ± 17 | 9.45 |
| od | `od -A x -t x1z rand-16m.bin` | 2.14 s ± 0.29 | 125 ms ± 17 | 17.08 |
| paste | `paste text-64m.txt tsv.txt` | 913 ms ± 107 | 245 ms ± 24 | 3.73 |
| paste | `paste -s text-64m.txt` | 204 ms ± 32 | 55.4 ms ± 5.5 | 3.68 |
| pr | `pr text-64m.txt` | 683 ms ± 118 | 112 ms ± 16 | 6.11 |
| pr | `pr -3 text-64m.txt` | 497 ms ± 64 | 215 ms ± 28 | 2.32 |
| ptx | `ptx ptx.txt` | 308 ms ± 25 | 202 ms ± 31 | 1.52 |
| seq | `seq 1 50000000` | 1.04 s ± 0.05 | 469 ms ± 27 | 2.22 |
| seq | `seq 0 0.1 1000000` | 2.32 s ± 0.21 | 821 ms ± 121 | 2.83 |
| shuf | `shuf --random-source=rand-16m.bin text-64m.txt` | 471 ms ± 68 | 177 ms ± 19 | 2.66 |
| shuf | `shuf --random-source=rand-256m.bin -i 1-10000000` | 1.85 s ± 0.26 | 297 ms ± 34 | 6.22 |
| sort | `sort sort.txt` | 1.23 s ± 0.07 | 339 ms ± 18 | 3.63 |
| sort | `sort sort.txt` (C.UTF-8) | 1.59 s ± 0.14 | 349 ms ± 15 | 4.55 |
| sort | `sort -n num.txt` | 610 ms ± 40 | 157 ms ± 7 | 3.89 |
| split | `split -l 100000 text.txt w/x` | 168 ms ± 19 | 113 ms ± 17 | 1.49 |
| split | `split -n l/10 text.txt w/x` | 97.3 ms ± 10.3 | 92.3 ms ± 7.3 | 1.05 |
| tac | `tac text.txt` | 529 ms ± 27 | 328 ms ± 24 | 1.62 |
| tac | `tac -s "e " text-64m.txt` | 205 ms ± 11 | 147 ms ± 15 | 1.39 |
| tail | `tail -n 1000000 text.txt` | 67.3 ms ± 8.9 | 12.7 ms ± 2.6 | 5.32 |
| tail | `cat text.txt \| tail -n 10` | 245 ms ± 32 | 131 ms ± 16 | 1.87 |
| tee | `tee` (入力 `text.txt`) | 184 ms ± 18 | 6.72 ms ± 1.31 | 27.37 |
| tee | `tee w/o1` (入力 `text.txt`) | 354 ms ± 47 | 263 ms ± 26 | 1.35 |
| tr | `tr a-z A-Z` (入力 `text.txt`) | 341 ms ± 36 | 202 ms ± 7 | 1.69 |
| tr | `tr a-z A-Z` (C.UTF-8、入力 `text.txt`) | 353 ms ± 44 | 199 ms ± 10 | 1.78 |
| tr | `tr -d aeiou` (入力 `text.txt`) | 1.35 s ± 0.11 | 231 ms ± 13 | 5.84 |
| tsort | `tsort dag.txt` | 2.74 s ± 0.38 | 209 ms ± 34 | 13.10 |
| unexpand | `unexpand tsv-exp.txt` | 782 ms ± 96 | 208 ms ± 17 | 3.76 |
| unexpand | `unexpand -a tsv-exp.txt` | 1.80 s ± 0.11 | 576 ms ± 60 | 3.13 |
| uniq | `uniq sorted.txt` | 263 ms ± 30 | 72.6 ms ± 10.2 | 3.63 |
| uniq | `uniq -c sorted.txt` | 320 ms ± 13 | 76.9 ms ± 8.2 | 4.16 |
| uniq | `uniq -i sorted.txt` (C.UTF-8) | 286 ms ± 43 | 89.0 ms ± 13.8 | 3.22 |
| wc | `wc text.txt` | 4.20 s ± 0.45 | 243 ms ± 26 | 17.27 |
| wc | `wc text.txt` (C.UTF-8) | 1.05 s ± 0.08 | 216 ms ± 37 | 4.86 |
| wc | `wc -l text.txt` | 46.1 ms ± 5.8 | 39.7 ms ± 3.3 | 1.16 |

### ファイル操作

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| chcon | `chcon -R u:r:t:s0 ctree` | 56.1 ms ± 8.6 | 50.8 ms ± 7.1 | 1.10 |
| chcon | `chcon u:r:t:s0 ctree/d000/f000` (-N) | 1.25 ms ± 0.45 | 1.25 ms ± 0.18 | 1.00 |
| chgrp | `chgrp -R 0 tree` | 44.7 ms ± 5.2 | 40.3 ms ± 5.0 | 1.11 |
| chmod | `chmod -R u+w tree` | 54.5 ms ± 9.9 | 47.9 ms ± 5.8 | 1.14 |
| chmod | `chmod 644 w/one` (-N) | 1.30 ms ± 0.40 | 1.38 ms ± 0.18 | 0.94 |
| chown | `chown -R 0:0 tree` | 47.7 ms ± 7.5 | 51.4 ms ± 6.1 | 0.93 |
| chown | `chown 0:0 w/one` (-N) | 1.28 ms ± 0.22 | 1.57 ms ± 0.40 | 0.82 |
| cp | `cp rand-256m.bin w/out` | 87.2 ms ± 6.3 | 87.0 ms ± 4.6 | 1.00 |
| cp | `cp -r tree w/tree` | 2.94 s ± 1.25 | 4.23 s ± 0.62 | 0.69 |
| cp | `cp -r tree w/tree` (tmpfs) | 207 ms ± 16 | 123 ms ± 14 | 1.67 |
| dd | `dd if=rand-512m.bin of=/dev/null bs=1M` | 70.3 ms ± 11.0 | 5.03 ms ± 1.41 | 13.96 |
| dd | `dd if=rand-512m.bin of=/dev/null` | 329 ms ± 31 | 5.99 ms ± 1.18 | 54.97 |
| dd | `dd if=text.txt bs=1M conv=ucase` | 350 ms ± 40 | 224 ms ± 20 | 1.56 |
| df | `df` (-N) | 1.39 ms ± 0.90 | 1.51 ms ± 0.68 | 0.92 |
| df | `df -h /` (-N) | 1.24 ms ± 0.26 | 1.39 ms ± 0.31 | 0.90 |
| dir | `dir lsdir` | 29.4 ms ± 5.8 | 27.6 ms ± 5.6 | 1.06 |
| du | `du -s tree` | 29.2 ms ± 4.7 | 30.9 ms ± 4.9 | 0.95 |
| du | `du -a tree` | 101 ms ± 21 | 29.6 ms ± 4.6 | 3.42 |
| install | `install rand-256m.bin w/out` | 84.4 ms ± 7.6 | 86.5 ms ± 8.2 | 0.97 |
| install | `install -d w/a/b/c` (-N) | 1.39 ms ± 0.18 | 1.47 ms ± 0.29 | 0.95 |
| link | `link w/a w/b` (-N) | 1.20 ms ± 0.29 | 1.46 ms ± 0.66 | 0.82 |
| ln | `ln -t w/dst lnsrc/*` | 38.1 ms ± 6.2 | 38.8 ms ± 7.2 | 0.98 |
| ln | `ln -s -t w/dst lnsrc/*` | 287 ms ± 86 | 392 ms ± 252 | 0.73 |
| ln | `ln -s -t w/dst lnsrc/*` (tmpfs) | 14.9 ms ± 1.7 | 15.8 ms ± 3.8 | 0.94 |
| ls | `ls lsdir` | 22.6 ms ± 3.6 | 19.9 ms ± 3.5 | 1.13 |
| ls | `ls -l lsdir` | 111 ms ± 15 | 85.3 ms ± 12.1 | 1.30 |
| ls | `ls -lR tree` (C.UTF-8) | 66.8 ms ± 9.0 | 48.5 ms ± 8.5 | 1.38 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` | 1.61 s ± 0.35 | 3.04 s ± 0.58 | 0.53 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` (tmpfs) | 42.4 ms ± 3.9 | 29.4 ms ± 3.4 | 1.44 |
| mkdir | `mkdir w/e` (-N) | 1.24 ms ± 0.23 | 1.26 ms ± 0.23 | 0.98 |
| mkfifo | `mkfifo w/f` (-N) | 1.36 ms ± 0.33 | 1.41 ms ± 0.24 | 0.96 |
| mknod | `mknod w/f p` (-N) | 1.40 ms ± 0.38 | 1.40 ms ± 0.25 | 1.00 |
| mktemp | `mktemp -p w` (-N) ※1 | 1.30 ms ± 0.27 | 1.38 ms ± 0.27 | 0.94 |
| mktemp | `mktemp -u -p w XXXXXXXXXX` (-N) ※1 | 1.27 ms ± 0.29 | 1.32 ms ± 0.20 | 0.96 |
| mv | `mv w/a w/b` (-N) | 1.51 ms ± 0.33 | 1.43 ms ± 0.32 | 1.05 |
| mv | `mv -t w/dst w/files/*` | 25.1 ms ± 6.2 | 24.3 ms ± 5.0 | 1.03 |
| pathchk | `pathchk /usr/bin/sort` (-N) | 1.17 ms ± 0.21 | 1.25 ms ± 0.26 | 0.94 |
| pathchk | `xargs -0 -a list0 pathchk -p` | 137 ms ± 11 | 117 ms ± 9 | 1.18 |
| readlink | `readlink -f /usr/bin/ls` (-N) | 1.11 ms ± 0.18 | 1.43 ms ± 0.38 | 0.78 |
| readlink | `xargs -0 -a list0 readlink -f` | 401 ms ± 17 | 256 ms ± 18 | 1.57 |
| realpath | `realpath .` (-N) | 1.28 ms ± 0.53 | 1.34 ms ± 0.29 | 0.96 |
| realpath | `xargs -0 -a list0 realpath -q` | 429 ms ± 26 | 256 ms ± 19 | 1.67 |
| rm | `rm -rf w/tree` | 308 ms ± 31 | 308 ms ± 30 | 1.00 |
| rm | `rm -rf w/tree` (tmpfs) | 53.9 ms ± 6.2 | 59.9 ms ± 12.9 | 0.90 |
| rm | `rm nonexistent` (-N) | 1.16 ms ± 0.21 | 1.42 ms ± 0.38 | 0.82 |
| rmdir | `rmdir w/d/*` | 889 ms ± 93 | 856 ms ± 82 | 1.04 |
| rmdir | `rmdir w/d/*` (tmpfs) | 25.5 ms ± 2.9 | 29.0 ms ± 6.3 | 0.88 |
| rmdir | `rmdir -p w/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x` | 3.37 ms ± 0.90 | 3.44 ms ± 0.80 | 0.98 |
| shred | `shred -n 1 w/rand-64m.bin` | 105 ms ± 10 | 51.7 ms ± 11.9 | 2.04 |
| shred | `shred -n 0 -z w/rand-64m.bin` | 83.4 ms ± 13.3 | 41.5 ms ± 6.3 | 2.01 |
| stat | `stat lnsrc/*` | 55.8 ms ± 7.7 | 24.1 ms ± 4.7 | 2.32 |
| stat | `stat -c %s lnsrc/*` | 9.13 ms ± 1.78 | 8.88 ms ± 1.93 | 1.03 |
| stat | `stat text.txt` (-N) | 1.35 ms ± 0.33 | 1.42 ms ± 0.43 | 0.95 |
| sync | `sync small3.txt` (-N) | 1.27 ms ± 0.39 | 1.34 ms ± 0.28 | 0.95 |
| touch | `touch w/a` (-N) | 1.21 ms ± 0.21 | 1.44 ms ± 1.06 | 0.84 |
| touch | `touch w/files/*` | 13.8 ms ± 2.2 | 14.6 ms ± 2.3 | 0.95 |
| truncate | `truncate -s 1M w/a` (-N) | 1.23 ms ± 0.37 | 1.53 ms ± 0.27 | 0.80 |
| unlink | `unlink w/a` (-N) | 1.25 ms ± 0.23 | 1.38 ms ± 0.27 | 0.91 |
| vdir | `vdir lsdir` | 116 ms ± 19 | 85.8 ms ± 10.1 | 1.35 |

### ハッシュ・符号化

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| b2sum | `b2sum rand-512m.bin` | 703 ms ± 54 | 685 ms ± 57 | 1.03 |
| base32 | `base32 rand-256m.bin` | 646 ms ± 91 | 511 ms ± 51 | 1.26 |
| base32 | `base32 -d rand-256m.b32` | 1.22 s ± 0.11 | 465 ms ± 59 | 2.62 |
| base64 | `base64 rand-256m.bin` | 570 ms ± 83 | 388 ms ± 26 | 1.47 |
| base64 | `base64 -d rand-256m.b64` | 1.37 s ± 0.18 | 416 ms ± 56 | 3.29 |
| base64 | `base64 small3.txt` (-N) | 1.27 ms ± 0.40 | 1.71 ms ± 0.50 | 0.74 |
| basenc | `basenc --base64url rand-64m.bin` | 237 ms ± 29 | 103 ms ± 11 | 2.29 |
| basenc | `basenc --base16 -d rand-64m.b16` | 888 ms ± 48 | 196 ms ± 27 | 4.52 |
| cksum | `cksum rand-512m.bin` | 108 ms ± 21 | 97.9 ms ± 12.1 | 1.11 |
| cksum | `cksum -a sha256 rand-512m.bin` | 390 ms ± 18 | 390 ms ± 32 | 1.00 |
| cksum | `cksum many/*` | 14.1 ms ± 2.7 | 11.3 ms ± 2.8 | 1.25 |
| md5sum | `md5sum rand-512m.bin` | 761 ms ± 14 | 758 ms ± 19 | 1.00 |
| md5sum | `md5sum many/*` | 20.0 ms ± 2.0 | 16.7 ms ± 2.4 | 1.20 |
| sha1sum | `sha1sum rand-512m.bin` | 368 ms ± 17 | 361 ms ± 43 | 1.02 |
| sha224sum | `sha224sum rand-512m.bin` | 374 ms ± 13 | 382 ms ± 28 | 0.98 |
| sha256sum | `sha256sum rand-512m.bin` | 378 ms ± 11 | 405 ms ± 38 | 0.93 |
| sha256sum | `sha256sum many/*` | 18.5 ms ± 3.9 | 12.5 ms ± 2.6 | 1.48 |
| sha256sum | `sha256sum small3.txt` (-N) | 1.67 ms ± 3.18 | 1.53 ms ± 0.43 | 1.09 |
| sha384sum | `sha384sum rand-512m.bin` | 835 ms ± 70 | 1.02 s ± 0.18 | 0.81 |
| sha512sum | `sha512sum rand-512m.bin` | 831 ms ± 39 | 1.01 s ± 0.12 | 0.83 |
| sum | `sum rand-512m.bin` | 886 ms ± 47 | 375 ms ± 18 | 2.37 |
| sum | `sum -s rand-512m.bin` | 116 ms ± 18 | 98.1 ms ± 13.9 | 1.18 |

### 情報表示

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| arch | `arch` (-N) | 1.19 ms ± 0.57 | 1.37 ms ± 0.56 | 0.87 |
| date | `date -d "2024-01-01 12:00 +1 day"` (-N) | 1.27 ms ± 1.03 | 1.70 ms ± 0.62 | 0.75 |
| env | `env` (-N) | 1.28 ms ± 0.52 | 1.43 ms ± 0.34 | 0.89 |
| env | `env -i A=1 /usr/bin/true` (-N) | 2.08 ms ± 0.31 | 2.16 ms ± 0.36 | 0.96 |
| groups | `groups` (-N) | 1.33 ms ± 0.42 | 1.51 ms ± 0.45 | 0.88 |
| hostid | `hostid` (-N) | 1.38 ms ± 0.81 | 1.42 ms ± 0.33 | 0.97 |
| hostname | `hostname` (-N) | 1.34 ms ± 2.18 | 1.45 ms ± 0.43 | 0.93 |
| id | `id` (-N) | 1.51 ms ± 0.42 | 1.36 ms ± 0.30 | 1.11 |
| id | `id -Gn` (-N) | 1.35 ms ± 0.39 | 1.48 ms ± 0.43 | 0.91 |
| logname | `logname` (-N) | 1.19 ms ± 0.33 | 1.31 ms ± 0.24 | 0.91 |
| nproc | `nproc` (-N) | 1.22 ms ± 0.51 | 1.28 ms ± 0.23 | 0.95 |
| pinky | `pinky` (-N) | 1.28 ms ± 0.30 | 1.30 ms ± 0.48 | 0.98 |
| pinky | `pinky -l root` (-N) | 1.33 ms ± 0.62 | 1.34 ms ± 0.27 | 0.99 |
| printenv | `printenv HOME` (-N) | 1.34 ms ± 0.76 | 1.34 ms ± 0.51 | 1.00 |
| printenv | `printenv` (-N) | 1.24 ms ± 0.41 | 1.33 ms ± 0.33 | 0.93 |
| pwd | `pwd` (-N) | 1.14 ms ± 0.20 | 1.31 ms ± 0.28 | 0.87 |
| stty | `stty -F pty -a` (-N) | 1.24 ms ± 0.43 | 1.29 ms ± 0.29 | 0.96 |
| stty | `stty -F pty -g` (-N) | 1.23 ms ± 0.42 | 1.36 ms ± 0.33 | 0.91 |
| tty | `tty` (入力 `/dev/null`、-N) | 1.16 ms ± 0.28 | 1.33 ms ± 0.25 | 0.87 |
| uname | `uname -a` (-N) | 1.43 ms ± 0.40 | 1.49 ms ± 0.75 | 0.96 |
| uptime | `uptime` (-N) | 1.08 ms ± 0.20 | 1.28 ms ± 0.32 | 0.84 |
| uptime | `uptime wtmp.big` | 166 ms ± 23 | 39.8 ms ± 4.5 | 4.19 |
| users | `users` (-N) | 1.17 ms ± 0.28 | 1.37 ms ± 0.43 | 0.85 |
| users | `users wtmp.big` | 175 ms ± 19 | 54.2 ms ± 10.5 | 3.23 |
| who | `who -a` (-N) | 1.35 ms ± 0.49 | 1.81 ms ± 6.38 | 0.75 |
| who | `who wtmp.big` | 374 ms ± 46 | 132 ms ± 19 | 2.82 |
| whoami | `whoami` (-N) | 1.28 ms ± 0.39 | 1.56 ms ± 0.52 | 0.82 |

### その他

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| [ | `[ 1 -lt 2 ]` (-N) | 1.14 ms ± 0.21 | 1.49 ms ± 0.39 | 0.77 |
| basename | `basename /usr/bin/sort` (-N) | 1.12 ms ± 0.20 | 1.32 ms ± 0.21 | 0.85 |
| basename | `basename -a -s .txt $(seq -f /a/b/%g.txt 3000)` | 3.98 ms ± 0.80 | 4.53 ms ± 1.02 | 0.88 |
| chroot | `chroot / /usr/bin/true` (-N) | 2.20 ms ± 0.66 | 2.26 ms ± 0.86 | 0.97 |
| dirname | `dirname /usr/bin/sort` (-N) | 1.22 ms ± 0.45 | 1.36 ms ± 0.38 | 0.90 |
| echo | `echo hello world` (-N) | 1.30 ms ± 0.33 | 1.33 ms ± 0.31 | 0.98 |
| expr | `expr 1 + 2` (-N) | 1.30 ms ± 0.36 | 1.35 ms ± 0.18 | 0.96 |
| expr | `expr foo.tar.gz : ".*\.\(.*\)"` (-N) | 1.28 ms ± 0.44 | 1.38 ms ± 0.33 | 0.93 |
| false | `false` (-N) | 1.26 ms ± 0.47 | 1.40 ms ± 0.36 | 0.90 |
| kill | `kill -l` (-N) | 1.30 ms ± 0.45 | 1.42 ms ± 0.95 | 0.92 |
| kill | `kill -0 1` (-N) | 1.10 ms ± 0.25 | 1.28 ms ± 0.23 | 0.86 |
| nice | `nice -n 5 /usr/bin/true` (-N) | 1.84 ms ± 0.31 | 2.30 ms ± 0.49 | 0.80 |
| nohup | `nohup /usr/bin/true` (-N) | 2.04 ms ± 0.35 | 2.23 ms ± 0.37 | 0.92 |
| printf | `printf "%d %x %5.2f\n" 42 255 3.14159` (-N) | 1.14 ms ± 0.25 | 1.39 ms ± 0.36 | 0.82 |
| printf | `printf "%d\n" $(seq 100000)` | 41.1 ms ± 7.2 | 29.0 ms ± 3.0 | 1.42 |
| runcon | `runcon` (-N) | 1.26 ms ± 0.34 | 1.20 ms ± 0.15 | 1.05 |
| sleep | `sleep 0` (-N) | 1.31 ms ± 0.37 | 1.44 ms ± 0.24 | 0.91 |
| stdbuf | `stdbuf -oL /usr/bin/true` (-N) | 2.13 ms ± 0.66 | 2.53 ms ± 1.79 | 0.84 |
| test | `test -f text.txt` (-N) | 1.13 ms ± 0.15 | 1.27 ms ± 0.23 | 0.89 |
| timeout | `timeout 10 /usr/bin/true` (-N) | 2.34 ms ± 0.37 | 2.44 ms ± 0.32 | 0.96 |
| true | `true` (-N) | 1.09 ms ± 0.26 | 1.37 ms ± 0.32 | 0.79 |
| yes | `yes \| head -c 2G` (読み手は GNU の head) | 4.87 s ± 0.29 | 4.78 s ± 0.34 | 1.02 |
| yes | `yes \| head -c 2G` (読み手は fast-shell の head) | 629 ms ± 217 | 62.5 ms ± 7.4 | 10.06 |

### 集計

| 対象 | ケースの数 | 速度比の中央値 | 最小 | 最大 |
|---|---:|---:|---:|---:|
| 全体 | 191 | 1.10 | 0.53 | 54.97 |
| テキスト処理 | 60 | 3.14 | 1.05 | 27.37 |
| ファイル操作 | 59 | 0.98 | 0.53 | 54.97 |
| ハッシュ・符号化 | 22 | 1.14 | 0.74 | 4.52 |
| 情報表示 | 27 | 0.93 | 0.75 | 4.19 |
| その他 | 23 | 0.91 | 0.77 | 10.06 |
| 起動時間のケース (-N) | 67 | 0.92 | 0.74 | 1.11 |
| それ以外 | 124 | 1.78 | 0.53 | 54.97 |

コマンドの数: 108、ケースの数: 191

起動時間のケース (-N) は 67 件のうち 60 件が GNU より遅い。差 (fast-shell − GNU) の中央値は +0.12 ms (最小 -0.15 ms、最大 +0.46 ms)。

### GNU より遅いケース (速度比 < 1。起動時間のケースを除く)

丸める前の速度比で判定した (表示が 1.00 でも 1 未満のものを含む)。
上位の `mkdir -p`・`cp -r`・`ln -s` (ext4) の値は計測の順序による見かけの差で、実装の差ではない (まとめを参照。GNU と 1 回ずつ交互に計測すると同等 (差はばらつきの範囲) か fast-shell が速く、tmpfs でも fast-shell が速い)。

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` | 1.61 s ± 0.35 | 3.04 s ± 0.58 | 0.53 |
| cp | `cp -r tree w/tree` | 2.94 s ± 1.25 | 4.23 s ± 0.62 | 0.69 |
| ln | `ln -s -t w/dst lnsrc/*` | 287 ms ± 86 | 392 ms ± 252 | 0.73 |
| sha384sum | `sha384sum rand-512m.bin` | 835 ms ± 70 | 1.02 s ± 0.18 | 0.81 |
| sha512sum | `sha512sum rand-512m.bin` | 831 ms ± 39 | 1.01 s ± 0.12 | 0.83 |
| basename | `basename -a -s .txt $(seq -f /a/b/%g.txt 3000)` | 3.98 ms ± 0.80 | 4.53 ms ± 1.02 | 0.88 |
| rmdir | `rmdir w/d/*` (tmpfs) | 25.5 ms ± 2.9 | 29.0 ms ± 6.3 | 0.88 |
| rm | `rm -rf w/tree` (tmpfs) | 53.9 ms ± 6.2 | 59.9 ms ± 12.9 | 0.90 |
| chown | `chown -R 0:0 tree` | 47.7 ms ± 7.5 | 51.4 ms ± 6.1 | 0.93 |
| sha256sum | `sha256sum rand-512m.bin` | 378 ms ± 11 | 405 ms ± 38 | 0.93 |
| ln | `ln -s -t w/dst lnsrc/*` (tmpfs) | 14.9 ms ± 1.7 | 15.8 ms ± 3.8 | 0.94 |
| du | `du -s tree` | 29.2 ms ± 4.7 | 30.9 ms ± 4.9 | 0.95 |
| touch | `touch w/files/*` | 13.8 ms ± 2.2 | 14.6 ms ± 2.3 | 0.95 |
| install | `install rand-256m.bin w/out` | 84.4 ms ± 7.6 | 86.5 ms ± 8.2 | 0.97 |
| sha224sum | `sha224sum rand-512m.bin` | 374 ms ± 13 | 382 ms ± 28 | 0.98 |
| rmdir | `rmdir -p w/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x` | 3.37 ms ± 0.90 | 3.44 ms ± 0.80 | 0.98 |
| ln | `ln -t w/dst lnsrc/*` | 38.1 ms ± 6.2 | 38.8 ms ± 7.2 | 0.98 |
| cksum | `cksum -a sha256 rand-512m.bin` | 390 ms ± 18 | 390 ms ± 32 | 1.00 |

## まとめ

- **全体**: 108 コマンド・191 ケースで、速度比の中央値は 1.10。起動時間のケース (67 件) を除くと 1.78。
  カテゴリ別では、テキスト処理が 3.14 (60 件すべてで GNU より速い)、ハッシュ・符号化が 1.14、
  ファイル操作が 0.98、情報表示が 0.93、その他が 0.91 (情報表示・その他はほとんどが起動時間のケース)。
- **大きく速いもの**:
  - `dd of=/dev/null` (14〜55 倍): fast-shell は `sendfile` で `/dev/null` に送り、データをユーザー空間に
    読まない (GNU は `read` と `write` を繰り返す)。dd の README を参照。
  - パイプへの出力 (`cat` 22 倍・`tee` 27 倍): fast-shell は `splice` でカーネルの中でパイプに書く。
    この値は、hyperfine の `--output=pipe` が読んだデータを捨てるだけで読み手の時間がほとんどかからない
    ために最大に出たもの。実際の読み手が続く `cat text.txt | wc -c` (GNU の `wc`) では 3.67 倍だった。
  - 末尾から読めるもの (`head -n -10` 26 倍)、GNU の処理が 1 文字ずつのもの (`wc` の既定 (`LC_ALL=C`)
    17 倍、`od` 9〜17 倍、`tsort` 13 倍、`tr -d` 5.8 倍)。`wc` は GNU 9.4 の単一バイトのロケールの経路が、
    空白でない印字可能な文字ごとに `btowc` を呼ぶ (`isnbspace`) ため、`LC_ALL=C` のほうが `C.UTF-8`
    (1.05 s) より遅い (4.20 s)。
- **起動時間**: 起動だけのケースは 67 件のうち 60 件で GNU より遅く、差の中央値は 0.12 ms (最大 0.46 ms。
  GNU の平均は 1.08〜2.34 ms、中央値 1.28 ms で、その 1 割前後)。原因は `cpuid` 命令で、この計測の VM では
  `cpuid` が毎回 VM exit になり 1 回 5〜10 µs かかる。glibc の ld.so は GNU・fast-shell のどちらでも 68 回
  実行するが、v0.1.0-alpha.2 の fast-shell はさらに次の分を実行していた (ptrace で数えた)。
  - Rust の実行ファイルが読み込んでいた `libgcc_s.so.1` のコンストラクタ: 12 回 (全コマンド)。
  - 引数の数値を読むときに初めて呼ぶ memchr クレートの CPU の機能の判定: 8 回 (`sleep`・`truncate`・
    `chown`・`nice`・`timeout` など)。
  - どちらもその後に取り除いた (`libgcc_s.so` を読み込まないようにした。true の README を参照)。ld.so の中の
    時間・再配置・標準ライブラリの初期化の差は数 µs で、主な原因ではなかった。
  - `base64 small3.txt` (0.74) は、これに SSSE3 の判定の `cpuid` 8 回と読み込みのバッファの確保が加わる。
- **GNU より遅いケース (起動時間のケースを除く)**: 上の表の 18 件。見当は次のとおり。
  - ハッシュ: `sha384sum`・`sha512sum` (0.81・0.83) は SHA-512 系の計算が、Ubuntu の GNU が使う OpenSSL
    (libcrypto) のアセンブリ実装より遅い。時間の 94% が圧縮関数で、読み込み (`read` とカーネルからの
    コピー) は GNU と同じ。RustCrypto の `sha2` 0.10 の AVX2 版は BMI2 (`rorx`) を使わず、圧縮関数の速さが
    OpenSSL の 0.82 倍だった。この計測の後、SHA-2 を `fsh_common::sha2` の自前の実装 (BMI2 を使い、ラウンドを
    展開した AVX2 版) に替え、圧縮関数は 0.91 倍、コマンド全体は 0.92〜0.95 倍になった (cksum・sha512sum の README を参照)。
    SHA-256 系の `sha256sum`・`sha224sum`・`cksum -a sha256` (0.93・0.98・1.00) は、どちらも SHA-NI を使い
    圧縮関数の速さが同じで、0.93 は計測のばらつき (標準偏差 38 ms) の範囲 (同じ実行の中で交互に計測すると
    0.99〜1.01)。
  - ディスク (ext4) の上で大量に作るケース (`mkdir -p` 1 万個 0.53、`cp -r` 2 万ファイル 0.69、`ln -s`
    5000 個 0.73): 計測の順序による見かけの差で、実装の差ではない。計測の後の調査で、次のことを確かめた。
    - この ext4 はジャーナル無しで、新しい inode を割り当てるときに、最近 (60 秒以内、dirty なら 300 秒以内)
      削除された inode を読み飛ばす (カーネルの `recently_deleted`)。`mkdir -p` の `perf record` では、GNU も
      fast-shell もカーネルの時間の 75% 以上がこの処理だった。
    - `--prepare` が毎回数千〜2 万個の inode を消すので、計測が進むほど遅くなる。hyperfine は GNU を先に
      続けて計測するので、後の fast-shell が不利になる。GNU と fast-shell を 1 回ずつ交互に計測したときも、
      実装によらず時間が増えた (`mkdir -p` は 0.54 s から 3.5 s、`cp -r` は 0.48 s から 7 s)。
    - 交互に計測した中央値の速度比は `mkdir -p` 1.15、`cp -r` 1.04 で、fast-shell が同等か速い。削除から
      65〜70 秒待ってから計測しても、fast-shell が遅いとは言えなかった。
    - システムコール (tmpfs で strace で数えた) は、`mkdir -p` と `cp -r` では fast-shell のほうが少なく、
      `ln -s` は同じ (両者とも `symlinkat` 5000 回)。`mkdir -p` は GNU の mkdir・chdir・fchdir 約 6 万回に
      対して mkdir 約 1 万回。`cp -r` は、GNU がファイルごとに行う `mmap`・`munmap`・`ioctl(FICLONE)`・
      `fadvise64` (各 2 万回前後) が無く、ページフォールトも GNU 18100 回に対して 119 回。
    - 同じ `mkdir -p` を fast-shell・GNU・fast-shell の順に hyperfine で計測すると 1.44 s・3.24 s・2.01 s で、
      順序を入れ替えると逆転する。tmpfs の上では `cp -r` 1.67・`mkdir -p` 1.44 と fast-shell が速い。
      tmpfs の `rm -rf` 0.90 は、交互に計測すると 1.01 で差が無い (ばらつきの範囲)。tmpfs の `rmdir` 0.88・
      `ln -s` 0.94 は、下の多数の引数のケースを参照。
  - 1 つの大きなファイルの書き込み (`install` 256 MiB、0.97): 時間のほとんどがページキャッシュへの
    書き込みで、`cp` の同じケース (1.00) と同じく差はばらつきの範囲内 (交互に計測すると 1.00)。
  - 多数の引数を受け取るケース (`basename -a` 3000 個 0.88、`touch` 5000 個 0.95、tmpfs の `rmdir w/d/*`
    1 万個 0.88・`ln -s -t` 5000 個 0.94): 処理するファイルごとのシステムコールは GNU と同じ数。差は
    交互に計測すると 0.2〜1.3 ms で、起動時間の差と、引数を `OsString` に複製する分 (basename・ln 等の README を参照)。
    - 引数を複製する分は、計測の後の調査で確かめた。`args_os()` が引数ごとに確保する `OsString` とそれに
      伴うページフォールト (rmdir 1 万個で GNU 79 回に対して 331 回) により、1 引数あたり 50〜100 ns の差が出る。
    - argv を複製せずに使う試作では、速度比が basename 0.89 から 0.98、rmdir 0.93 から 0.98 になった
      (どちらも交互に計測した中央値)。
    - その後、引数の複製を取り除いた (`fsh_common::argv`)。
    - ディスク上の `ln -t` (0.98)・`rmdir -p` (0.98) も同じく、差は 0.1〜0.7 ms。
  - `chown -R` (0.93)・`du -s` (0.95): ほとんどがシステム時間 (`fchownat`・`fstatat`) で、差は標準偏差の
    範囲内 (同じ処理の `chgrp -R` は 1.11)。計測の後の調査で、GNU と 1 回ずつ交互に計測すると `du -s`
    1.02〜1.03・`chown -R` 0.99〜1.02 で差は無く、システムコールの列も GNU と同じ (走査は GNU の fts と同じく
    openat・getdents・newfstatat) ことを確かめた。
- **各 README の計測結果との違い** (条件が違うので目安):
  - `base64`・`base32` の符号化 (README 2.2 倍・1.8 倍、今回 1.47・1.26) と `basenc --base64url`
    (3.4 倍・2.29) は README より差が小さい。
  - `yes | head` (読み手は GNU の head) は README の 1.4 倍に対して 1.02。README も読み手は GNU の head
    だが、出力先が `> /dev/null` だった。今回は hyperfine のパイプに書くので、GNU の head がパイプへ
    8 KiB ずつ書くことが律速になり、GNU の yes でも 4.87 s かかる (README は 873 ms)。
  - `sort` (README 1.7 倍、今回 3.63。README は 288 MiB を `-o` で書いた) と `du -a` (README 約 1.2 倍、
    今回 3.42。出力をパイプに書いたため 1 行ごとの `write` の差が大きく出た) は README より差が大きい。
  - `mkdir -p` (README 約 1.2 倍。tmpfs で計測) と `cp -r` (README 1.15 倍) は、ext4 では上のとおり順序の
    影響で逆になった。tmpfs では README と同じく fast-shell が速い。
- **除外したもの**: なし (108 コマンドすべてを計測した)。時間で決まる `sleep` は `sleep 0`、`timeout` は
  すぐ終わるコマンドを包んだ場合、`yes` は `head -c 2G` で切った場合だけを測った。`stty` は試験用の擬似端末、
  `chroot` は `/` への chroot、`hostname`・`chown` 等は状態を変えない操作 (名前の表示・同じ所有者への変更) だけを
  測った。`libstdbuf` (コマンドではない共有ライブラリ) は `stdbuf` のケースに含まれる。
- **計測のばらつき**: 仮想マシンの上での計測で、同じケースの 2 回の計測の間でも、ディスクを使うケースは
  ±30% 以上、それ以外も ±10〜20% 程度変わることがある。速度比 0.9〜1.1 の差は、ばらつきの範囲と見るのがよい。

## 再現のしかた

root で実行する。`chroot`・`chown 0:0`・`chgrp 0`・`unshare` に root の権限が要り、`chcon` の文脈を付ける
データの生成 (`gen-data.sh`) も root で行う。データ (`BENCH_DATA`) はリポジトリの外に置く (中を指定すると
スクリプトが止まる)。tmpfs のケースは `BENCH_TMPFS` (既定 `/dev/shm/fsh-bench-w`) を毎回消して作り直す。

```bash
cargo build --release --locked --workspace
export BENCH_DATA=/path/to/data        # リポジトリの外。約 3.2 GiB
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
