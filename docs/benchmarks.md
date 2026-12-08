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
- `kill`・`uptime`・`hostname`・`uname`・`arch` は、上流の coreutils 9.4 のソースからビルドしたもの
  (`/usr/bin` の `kill`・`uptime`・`hostname` は procps・net-tools のもの、`uname`・`arch` は Ubuntu の
  パッチで出力が違うため)。計測ではビルドした `src/` を `GNU_SRC_BIN` で指定した。
- `df` は Ubuntu のパッチ版 (devtmpfs・squashfs をダミーとして扱い、表示する行が少ない) のまま比べた
  (下の ※1)。

## 方法

- **hyperfine の設定**: ケースごとに GNU 版と fast-shell 版を続けて計測した。
  - 起動時間が支配的なケース (表の「-N」): `-N` (シェルを使わない)、ウォームアップ 50 回、1000 回
    (`--prepare` で毎回状態を作り直すものは 300 回)。
  - それ以外: ウォームアップ 2 回、10 回以上かつ計 3 秒以上 (`--min-runs 10`。hyperfine の既定の下限)。hyperfine 2.0 は既定でシェルを使わないので、パイプ・`$(...)`・
    ワイルドカードを含むケースだけ `--shell=default` (sh) で実行した。
  - 出力は `--output=pipe` (hyperfine が読むパイプ) に書いた。標準入力を与えるケース (表の「入力」) は
    `--input` を使った。
  - ファイルを作る・消すケースは `--prepare` で毎回作業場所 (`w/`) を作り直した (大きなファイルを書く
    ケースは `sync` も行う)。`chown`・`chgrp`・`chroot` は `unshare -m -u` の中で実行した。
  - 計測は `flock /tmp/fast-shell-bench.lock` で排他し、他の計測やビルドと並行させていない。
- **ロケール**: `LC_ALL=C`。ロケールで処理が変わる主なコマンド (`sort`・`wc`・`tr`・`uniq -i`・`ls -lR`) は
  `LC_ALL=C.UTF-8` も計測した (表の「C.UTF-8」)。`date` は `TZ=Asia/Tokyo`。
- **データ** (`bench/gen-data.sh`・`bench/gen.py` で作る。約 3.2 GiB。乱数の種は固定):
  - テキスト: 1000 語の英単語風の語彙で 1 行 0〜15 語 (`text.txt` 256 MiB、`text-64m.txt` 64 MiB)、
    タブ区切りの 6〜12 列 (`tsv.txt` 160 MiB。`tsv-exp.txt` はそれを GNU の `expand` で展開したもの)、
    `sort` 用のランダムな行 (`sort.txt` 100 MiB / 約 290 万行) と整数 (`num.txt` 200 万行)、`uniq` 用の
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
  - ※1 `df`: Ubuntu のパッチで GNU の表示する行が少ない (df の README の計測結果を参照)。数字 (使用量) は
    比べていない。`df -h /` は一致した。
  - ※2 `mktemp`: 出力が乱数の名前なので比べていない。
  - `uptime` は時刻と負荷、`date -f` は「N days ago」の行が実行の時刻で変わるので、数字を除いて比べた。
    `env`・`printenv` は、確認のときにシェルが設定する `_` の行を除いて比べた。
  - 標準エラー出力は、fast-shell がプログラム名にパスを付けない (各 README の「GNU との差異」) 点を除いて
    一致した。`dd` の転送速度の行だけが違う。
- **速度比**: GNU の平均 / fast-shell の平均。1 より大きいほど fast-shell が速い。

## 結果

表は `bench/report.py` の出力をそのまま載せた。時間は平均 ± 標準偏差。「-N」は起動時間のケース、「入力」は標準入力に与えたファイル、「tmpfs」は作業場所を tmpfs に置いたケース。※1・※2 は「方法」の出力の一致の例外。

### テキスト処理

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| cat | `cat text.txt` | 180 ms ± 13 | 7.44 ms ± 2.05 | 24.20 |
| cat | `cat -n text-64m.txt` | 98.1 ms ± 7.6 | 74.8 ms ± 3.8 | 1.31 |
| comm | `comm c1.txt c2.txt` | 624 ms ± 23 | 194 ms ± 19 | 3.21 |
| comm | `comm -12 c1.txt c2.txt` | 368 ms ± 20 | 159 ms ± 13 | 2.31 |
| csplit | `csplit -s -f w/xx chap.txt "/^== Chapter/" "{*}"` | 208 ms ± 15 | 68.8 ms ± 8.1 | 3.02 |
| cut | `cut -f1 tsv.txt` | 471 ms ± 69 | 121 ms ± 7 | 3.90 |
| cut | `cut -f2,5 tsv.txt` | 586 ms ± 32 | 208 ms ± 24 | 2.82 |
| cut | `cut -c5 tsv.txt` | 248 ms ± 20 | 60.7 ms ± 5.5 | 4.09 |
| date | `date -f dates.txt` | 297 ms ± 40 | 147 ms ± 14 | 2.02 |
| dircolors | `dircolors -b big_ext.txt` | 305 ms ± 34 | 151 ms ± 17 | 2.03 |
| expand | `expand tsv.txt` | 1.28 s ± 0.15 | 356 ms ± 35 | 3.60 |
| factor | `factor` (入力 `seq2m.txt`) | 751 ms ± 71 | 221 ms ± 13 | 3.39 |
| factor | `factor` (入力 `rand64.txt`) | 684 ms ± 15 | 334 ms ± 11 | 2.05 |
| fmt | `fmt text-64m.txt` | 1.08 s ± 0.10 | 621 ms ± 103 | 1.73 |
| fmt | `fmt -u -w 40 text-64m.txt` | 958 ms ± 72 | 500 ms ± 73 | 1.92 |
| fold | `fold text.txt` | 1.36 s ± 0.16 | 322 ms ± 67 | 4.22 |
| fold | `fold -s -w 40 text-64m.txt` | 381 ms ± 23 | 90.1 ms ± 8.3 | 4.23 |
| head | `head -n 1000000 text.txt` | 82.3 ms ± 15.8 | 34.8 ms ± 2.6 | 2.36 |
| head | `head -n -10 text.txt` | 204 ms ± 22 | 6.03 ms ± 1.10 | 33.87 |
| join | `join j1.txt j2.txt` | 892 ms ± 131 | 325 ms ± 46 | 2.74 |
| join | `join -v1 j1.txt j2.txt` | 606 ms ± 48 | 238 ms ± 16 | 2.54 |
| nl | `nl text-64m.txt` | 384 ms ± 26 | 83.3 ms ± 12.3 | 4.61 |
| nl | `nl -ba text-64m.txt` | 382 ms ± 19 | 82.4 ms ± 5.4 | 4.64 |
| numfmt | `numfmt --to=si` (入力 `nums.txt`) | 662 ms ± 96 | 495 ms ± 41 | 1.34 |
| numfmt | `numfmt --from=si` (入力 `si.txt`) | 765 ms ± 118 | 385 ms ± 41 | 1.99 |
| od | `od rand-16m.bin` | 1.15 s ± 0.23 | 124 ms ± 15 | 9.27 |
| od | `od -A x -t x1z rand-16m.bin` | 1.93 s ± 0.24 | 124 ms ± 15 | 15.55 |
| paste | `paste text-64m.txt tsv.txt` | 818 ms ± 62 | 202 ms ± 14 | 4.04 |
| paste | `paste -s text-64m.txt` | 195 ms ± 17 | 48.5 ms ± 3.8 | 4.03 |
| pr | `pr text-64m.txt` | 589 ms ± 80 | 115 ms ± 17 | 5.13 |
| pr | `pr -3 text-64m.txt` | 481 ms ± 32 | 217 ms ± 30 | 2.22 |
| ptx | `ptx ptx.txt` | 303 ms ± 30 | 191 ms ± 18 | 1.58 |
| seq | `seq 1 50000000` | 1.02 s ± 0.08 | 484 ms ± 28 | 2.11 |
| seq | `seq 0 0.1 1000000` | 2.43 s ± 0.24 | 838 ms ± 106 | 2.90 |
| shuf | `shuf --random-source=rand-16m.bin text-64m.txt` | 447 ms ± 73 | 141 ms ± 18 | 3.18 |
| shuf | `shuf --random-source=rand-256m.bin -i 1-10000000` | 2.25 s ± 0.28 | 308 ms ± 38 | 7.29 |
| sort | `sort sort.txt` | 1.16 s ± 0.08 | 361 ms ± 21 | 3.20 |
| sort | `sort sort.txt` (C.UTF-8) | 1.71 s ± 0.08 | 356 ms ± 23 | 4.81 |
| sort | `sort -n num.txt` | 564 ms ± 36 | 140 ms ± 12 | 4.02 |
| split | `split -l 100000 text.txt w/x` | 165 ms ± 14 | 99.6 ms ± 9.8 | 1.66 |
| split | `split -n l/10 text.txt w/x` | 99.7 ms ± 12.2 | 108 ms ± 12 | 0.92 |
| tac | `tac text.txt` | 554 ms ± 62 | 403 ms ± 27 | 1.38 |
| tac | `tac -s "e " text-64m.txt` | 222 ms ± 16 | 133 ms ± 11 | 1.67 |
| tail | `tail -n 1000000 text.txt` | 60.4 ms ± 7.3 | 13.2 ms ± 2.0 | 4.56 |
| tail | `cat text.txt \| tail -n 10` | 222 ms ± 20 | 105 ms ± 14 | 2.11 |
| tee | `tee` (入力 `text.txt`) | 184 ms ± 18 | 6.87 ms ± 1.26 | 26.86 |
| tee | `tee w/o1` (入力 `text.txt`) | 390 ms ± 84 | 238 ms ± 19 | 1.63 |
| tr | `tr a-z A-Z` (入力 `text.txt`) | 327 ms ± 25 | 215 ms ± 18 | 1.52 |
| tr | `tr a-z A-Z` (C.UTF-8、入力 `text.txt`) | 333 ms ± 30 | 193 ms ± 15 | 1.72 |
| tr | `tr -d aeiou` (入力 `text.txt`) | 1.30 s ± 0.06 | 201 ms ± 16 | 6.49 |
| tsort | `tsort dag.txt` | 3.44 s ± 0.43 | 323 ms ± 55 | 10.68 |
| unexpand | `unexpand tsv-exp.txt` | 809 ms ± 135 | 218 ms ± 15 | 3.70 |
| unexpand | `unexpand -a tsv-exp.txt` | 1.89 s ± 0.10 | 591 ms ± 45 | 3.20 |
| uniq | `uniq sorted.txt` | 265 ms ± 33 | 64.4 ms ± 7.7 | 4.12 |
| uniq | `uniq -c sorted.txt` | 323 ms ± 23 | 72.5 ms ± 6.5 | 4.46 |
| uniq | `uniq -i sorted.txt` (C.UTF-8) | 277 ms ± 33 | 83.5 ms ± 13.6 | 3.32 |
| wc | `wc text.txt` | 3.34 s ± 0.20 | 202 ms ± 6 | 16.51 |
| wc | `wc text.txt` (C.UTF-8) | 1.02 s ± 0.08 | 233 ms ± 39 | 4.38 |
| wc | `wc -l text.txt` | 44.8 ms ± 7.4 | 39.0 ms ± 5.2 | 1.15 |

### ファイル操作

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| chcon | `chcon -R u:r:t:s0 ctree` | 59.5 ms ± 8.2 | 56.8 ms ± 6.2 | 1.05 |
| chcon | `chcon u:r:t:s0 ctree/d000/f000` (-N) | 1.20 ms ± 0.23 | 1.29 ms ± 0.18 | 0.93 |
| chgrp | `chgrp -R 0 tree` | 43.7 ms ± 6.2 | 46.7 ms ± 7.3 | 0.94 |
| chmod | `chmod -R u+w tree` | 49.5 ms ± 5.6 | 47.5 ms ± 6.2 | 1.04 |
| chmod | `chmod 644 w/one` (-N) | 1.17 ms ± 0.24 | 1.40 ms ± 0.45 | 0.83 |
| chown | `chown -R 0:0 tree` | 40.6 ms ± 5.4 | 43.6 ms ± 7.7 | 0.93 |
| chown | `chown 0:0 w/one` (-N) | 1.35 ms ± 0.28 | 1.57 ms ± 0.53 | 0.86 |
| cp | `cp rand-256m.bin w/out` | 88.6 ms ± 9.1 | 80.6 ms ± 12.3 | 1.10 |
| cp | `cp -r tree w/tree` | 5.18 s ± 2.07 | 5.30 s ± 0.83 | 0.98 |
| cp | `cp -r tree w/tree` (tmpfs) | 200 ms ± 24 | 110 ms ± 17 | 1.83 |
| dd | `dd if=rand-512m.bin of=/dev/null bs=1M` | 79.2 ms ± 8.9 | 5.95 ms ± 1.30 | 13.31 |
| dd | `dd if=rand-512m.bin of=/dev/null` | 310 ms ± 13 | 6.19 ms ± 0.88 | 50.05 |
| dd | `dd if=text.txt bs=1M conv=ucase` | 311 ms ± 19 | 231 ms ± 25 | 1.35 |
| df | `df` (-N) ※1 | 1.59 ms ± 0.38 | 1.57 ms ± 0.36 | 1.01 |
| df | `df -h /` (-N) | 1.18 ms ± 0.22 | 1.38 ms ± 0.19 | 0.86 |
| dir | `dir lsdir` | 28.7 ms ± 5.6 | 26.7 ms ± 5.5 | 1.08 |
| du | `du -s tree` | 30.5 ms ± 4.8 | 26.4 ms ± 4.1 | 1.16 |
| du | `du -a tree` | 101 ms ± 11 | 27.1 ms ± 4.2 | 3.72 |
| install | `install rand-256m.bin w/out` | 73.0 ms ± 6.4 | 82.1 ms ± 12.2 | 0.89 |
| install | `install -d w/a/b/c` (-N) | 1.49 ms ± 0.87 | 1.41 ms ± 0.25 | 1.06 |
| link | `link w/a w/b` (-N) | 1.23 ms ± 0.25 | 1.44 ms ± 0.54 | 0.85 |
| ln | `ln -t w/dst lnsrc/*` | 35.9 ms ± 7.1 | 35.9 ms ± 5.3 | 1.00 |
| ln | `ln -s -t w/dst lnsrc/*` | 470 ms ± 126 | 598 ms ± 211 | 0.79 |
| ln | `ln -s -t w/dst lnsrc/*` (tmpfs) | 15.2 ms ± 2.1 | 16.1 ms ± 2.3 | 0.94 |
| ls | `ls lsdir` | 23.7 ms ± 4.0 | 22.0 ms ± 4.6 | 1.08 |
| ls | `ls -l lsdir` | 127 ms ± 20 | 86.0 ms ± 13.3 | 1.48 |
| ls | `ls -lR tree` (C.UTF-8) | 66.9 ms ± 9.6 | 49.3 ms ± 7.2 | 1.36 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` | 2.45 s ± 0.67 | 2.62 s ± 0.74 | 0.94 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` (tmpfs) | 38.3 ms ± 4.4 | 28.1 ms ± 3.8 | 1.36 |
| mkdir | `mkdir w/e` (-N) | 1.30 ms ± 0.25 | 1.37 ms ± 0.28 | 0.95 |
| mkfifo | `mkfifo w/f` (-N) | 1.38 ms ± 0.44 | 1.32 ms ± 0.37 | 1.04 |
| mknod | `mknod w/f p` (-N) | 1.42 ms ± 0.72 | 1.37 ms ± 0.26 | 1.04 |
| mktemp | `mktemp -p w` (-N) ※2 | 1.19 ms ± 0.20 | 1.36 ms ± 0.26 | 0.88 |
| mktemp | `mktemp -u -p w XXXXXXXXXX` (-N) ※2 | 1.01 ms ± 0.19 | 1.28 ms ± 0.32 | 0.79 |
| mv | `mv w/a w/b` (-N) | 1.49 ms ± 0.32 | 1.40 ms ± 0.39 | 1.06 |
| mv | `mv -t w/dst w/files/*` | 22.0 ms ± 4.6 | 23.7 ms ± 4.5 | 0.93 |
| pathchk | `pathchk /usr/bin/sort` (-N) | 1.13 ms ± 0.17 | 1.24 ms ± 0.38 | 0.92 |
| pathchk | `xargs -0 -a list0 pathchk -p` | 129 ms ± 10 | 112 ms ± 8 | 1.16 |
| readlink | `readlink -f /usr/bin/ls` (-N) | 1.30 ms ± 0.46 | 1.45 ms ± 0.32 | 0.90 |
| readlink | `xargs -0 -a list0 readlink -f` | 413 ms ± 30 | 230 ms ± 11 | 1.79 |
| realpath | `realpath .` (-N) | 1.32 ms ± 0.33 | 1.32 ms ± 0.29 | 0.99 |
| realpath | `xargs -0 -a list0 realpath -q` | 411 ms ± 29 | 233 ms ± 18 | 1.77 |
| rm | `rm -rf w/tree` | 276 ms ± 18 | 267 ms ± 18 | 1.03 |
| rm | `rm -rf w/tree` (tmpfs) | 48.8 ms ± 8.2 | 49.1 ms ± 5.4 | 1.00 |
| rm | `rm nonexistent` (-N) | 1.14 ms ± 0.55 | 1.20 ms ± 0.24 | 0.95 |
| rmdir | `rmdir w/d/*` | 842 ms ± 91 | 849 ms ± 75 | 0.99 |
| rmdir | `rmdir w/d/*` (tmpfs) | 24.8 ms ± 3.5 | 28.2 ms ± 4.5 | 0.88 |
| rmdir | `rmdir -p w/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x` | 3.06 ms ± 1.22 | 3.15 ms ± 0.42 | 0.97 |
| shred | `shred -n 1 w/rand-64m.bin` | 112 ms ± 14 | 43.5 ms ± 9.0 | 2.58 |
| shred | `shred -n 0 -z w/rand-64m.bin` | 78.8 ms ± 7.7 | 42.9 ms ± 5.9 | 1.84 |
| stat | `stat lnsrc/*` | 47.5 ms ± 2.9 | 20.5 ms ± 2.6 | 2.32 |
| stat | `stat -c %s lnsrc/*` | 9.64 ms ± 1.87 | 9.18 ms ± 1.35 | 1.05 |
| stat | `stat text.txt` (-N) | 1.37 ms ± 0.19 | 1.29 ms ± 0.17 | 1.06 |
| sync | `sync small3.txt` (-N) | 1.13 ms ± 0.28 | 1.39 ms ± 0.28 | 0.81 |
| touch | `touch w/a` (-N) | 1.24 ms ± 0.31 | 1.39 ms ± 0.25 | 0.89 |
| touch | `touch w/files/*` | 11.4 ms ± 1.2 | 12.7 ms ± 2.6 | 0.90 |
| truncate | `truncate -s 1M w/a` (-N) | 1.17 ms ± 0.22 | 1.43 ms ± 0.23 | 0.82 |
| unlink | `unlink w/a` (-N) | 1.19 ms ± 0.23 | 1.42 ms ± 0.33 | 0.84 |
| vdir | `vdir lsdir` | 105 ms ± 10 | 80.2 ms ± 11.3 | 1.30 |

### ハッシュ・符号化

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| b2sum | `b2sum rand-512m.bin` | 669 ms ± 83 | 579 ms ± 32 | 1.16 |
| base32 | `base32 rand-256m.bin` | 668 ms ± 124 | 516 ms ± 56 | 1.29 |
| base32 | `base32 -d rand-256m.b32` | 995 ms ± 70 | 415 ms ± 51 | 2.40 |
| base64 | `base64 rand-256m.bin` | 530 ms ± 41 | 362 ms ± 30 | 1.46 |
| base64 | `base64 -d rand-256m.b64` | 1.25 s ± 0.14 | 368 ms ± 27 | 3.40 |
| base64 | `base64 small3.txt` (-N) | 1.13 ms ± 0.20 | 1.52 ms ± 0.41 | 0.74 |
| basenc | `basenc --base64url rand-64m.bin` | 207 ms ± 24 | 91.3 ms ± 10.9 | 2.26 |
| basenc | `basenc --base16 -d rand-64m.b16` | 786 ms ± 36 | 162 ms ± 9 | 4.86 |
| cksum | `cksum rand-512m.bin` | 106 ms ± 11 | 90.6 ms ± 12.1 | 1.17 |
| cksum | `cksum -a sha256 rand-512m.bin` | 385 ms ± 9 | 382 ms ± 20 | 1.01 |
| cksum | `cksum many/*` | 12.4 ms ± 2.8 | 9.87 ms ± 3.03 | 1.26 |
| md5sum | `md5sum rand-512m.bin` | 770 ms ± 24 | 752 ms ± 46 | 1.02 |
| md5sum | `md5sum many/*` | 19.0 ms ± 2.8 | 15.2 ms ± 2.9 | 1.25 |
| sha1sum | `sha1sum rand-512m.bin` | 353 ms ± 10 | 340 ms ± 16 | 1.04 |
| sha224sum | `sha224sum rand-512m.bin` | 376 ms ± 32 | 378 ms ± 38 | 0.99 |
| sha256sum | `sha256sum rand-512m.bin` | 383 ms ± 24 | 377 ms ± 33 | 1.01 |
| sha256sum | `sha256sum many/*` | 18.6 ms ± 2.4 | 11.7 ms ± 3.0 | 1.60 |
| sha256sum | `sha256sum small3.txt` (-N) | 1.57 ms ± 0.35 | 1.51 ms ± 0.59 | 1.04 |
| sha384sum | `sha384sum rand-512m.bin` | 803 ms ± 80 | 964 ms ± 156 | 0.83 |
| sha512sum | `sha512sum rand-512m.bin` | 800 ms ± 60 | 887 ms ± 41 | 0.90 |
| sum | `sum rand-512m.bin` | 873 ms ± 34 | 363 ms ± 13 | 2.41 |
| sum | `sum -s rand-512m.bin` | 104 ms ± 11 | 91.8 ms ± 10.2 | 1.13 |

### 情報表示

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| arch | `arch` (-N) | 1.03 ms ± 0.18 | 1.23 ms ± 0.29 | 0.84 |
| date | `date -d "2024-01-01 12:00 +1 day"` (-N) | 1.09 ms ± 0.31 | 1.40 ms ± 0.35 | 0.78 |
| env | `env` (-N) | 1.02 ms ± 0.14 | 1.22 ms ± 0.29 | 0.84 |
| env | `env -i A=1 /usr/bin/true` (-N) | 1.85 ms ± 0.47 | 1.91 ms ± 0.58 | 0.97 |
| groups | `groups` (-N) | 1.10 ms ± 0.19 | 1.24 ms ± 0.21 | 0.88 |
| hostid | `hostid` (-N) | 1.28 ms ± 0.29 | 1.57 ms ± 0.46 | 0.81 |
| hostname | `hostname` (-N) | 1.15 ms ± 0.47 | 1.36 ms ± 0.38 | 0.85 |
| id | `id` (-N) | 1.38 ms ± 0.34 | 1.43 ms ± 0.37 | 0.97 |
| id | `id -Gn` (-N) | 1.32 ms ± 0.35 | 1.38 ms ± 0.23 | 0.96 |
| logname | `logname` (-N) | 1.06 ms ± 0.17 | 1.27 ms ± 0.31 | 0.83 |
| nproc | `nproc` (-N) | 1.08 ms ± 0.33 | 1.15 ms ± 0.20 | 0.93 |
| pinky | `pinky` (-N) | 1.30 ms ± 0.50 | 1.23 ms ± 0.22 | 1.06 |
| pinky | `pinky -l root` (-N) | 1.19 ms ± 0.32 | 1.34 ms ± 0.28 | 0.89 |
| printenv | `printenv HOME` (-N) | 1.11 ms ± 0.37 | 1.23 ms ± 0.27 | 0.90 |
| printenv | `printenv` (-N) | 1.01 ms ± 0.18 | 1.15 ms ± 0.17 | 0.88 |
| pwd | `pwd` (-N) | 1.08 ms ± 0.27 | 1.23 ms ± 0.26 | 0.88 |
| stty | `stty -F pty -a` (-N) | 1.00 ms ± 0.16 | 1.18 ms ± 0.31 | 0.85 |
| stty | `stty -F pty -g` (-N) | 1.13 ms ± 0.71 | 1.18 ms ± 0.17 | 0.96 |
| tty | `tty` (入力 `/dev/null`、-N) | 0.96 ms ± 0.21 | 1.15 ms ± 0.17 | 0.84 |
| uname | `uname -a` (-N) | 1.19 ms ± 0.29 | 1.22 ms ± 0.21 | 0.98 |
| uptime | `uptime` (-N) | 1.13 ms ± 0.26 | 1.23 ms ± 0.19 | 0.92 |
| uptime | `uptime wtmp.big` | 168 ms ± 25 | 34.5 ms ± 3.9 | 4.89 |
| users | `users` (-N) | 1.12 ms ± 0.20 | 1.23 ms ± 0.29 | 0.91 |
| users | `users wtmp.big` | 163 ms ± 15 | 49.5 ms ± 10.1 | 3.30 |
| who | `who -a` (-N) | 1.19 ms ± 0.56 | 1.32 ms ± 0.52 | 0.90 |
| who | `who wtmp.big` | 357 ms ± 56 | 132 ms ± 19 | 2.72 |
| whoami | `whoami` (-N) | 1.16 ms ± 0.23 | 1.25 ms ± 0.20 | 0.93 |

### その他

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| [ | `[ 1 -lt 2 ]` (-N) | 1.12 ms ± 0.53 | 1.24 ms ± 0.33 | 0.90 |
| basename | `basename /usr/bin/sort` (-N) | 1.20 ms ± 0.32 | 1.29 ms ± 0.35 | 0.93 |
| basename | `basename -a -s .txt $(seq -f /a/b/%g.txt 3000)` | 3.61 ms ± 0.87 | 3.89 ms ± 0.52 | 0.93 |
| chroot | `chroot / /usr/bin/true` (-N) | 1.98 ms ± 0.77 | 2.25 ms ± 0.36 | 0.88 |
| dirname | `dirname /usr/bin/sort` (-N) | 1.06 ms ± 0.18 | 1.21 ms ± 0.39 | 0.88 |
| echo | `echo hello world` (-N) | 1.02 ms ± 0.22 | 1.18 ms ± 0.29 | 0.87 |
| expr | `expr 1 + 2` (-N) | 1.14 ms ± 0.50 | 1.39 ms ± 0.82 | 0.82 |
| expr | `expr foo.tar.gz : ".*\.\(.*\)"` (-N) | 1.33 ms ± 0.34 | 1.39 ms ± 0.42 | 0.96 |
| false | `false` (-N) | 1.04 ms ± 0.39 | 1.14 ms ± 0.21 | 0.91 |
| kill | `kill -l` (-N) | 1.14 ms ± 0.40 | 1.27 ms ± 0.24 | 0.90 |
| kill | `kill -0 1` (-N) | 1.10 ms ± 0.25 | 1.33 ms ± 0.34 | 0.83 |
| nice | `nice -n 5 /usr/bin/true` (-N) | 1.92 ms ± 0.49 | 2.14 ms ± 0.43 | 0.90 |
| nohup | `nohup /usr/bin/true` (-N) | 1.96 ms ± 0.40 | 2.15 ms ± 0.50 | 0.91 |
| printf | `printf "%d %x %5.2f\n" 42 255 3.14159` (-N) | 1.06 ms ± 0.26 | 1.18 ms ± 0.21 | 0.90 |
| printf | `printf "%d\n" $(seq 100000)` | 36.4 ms ± 5.8 | 27.6 ms ± 3.7 | 1.32 |
| runcon | `runcon` (-N) | 1.20 ms ± 0.35 | 1.35 ms ± 0.45 | 0.89 |
| sleep | `sleep 0` (-N) | 1.21 ms ± 0.28 | 1.35 ms ± 0.35 | 0.90 |
| stdbuf | `stdbuf -oL /usr/bin/true` (-N) | 2.03 ms ± 0.33 | 2.13 ms ± 0.43 | 0.96 |
| test | `test -f text.txt` (-N) | 1.10 ms ± 0.47 | 1.19 ms ± 0.23 | 0.92 |
| timeout | `timeout 10 /usr/bin/true` (-N) | 2.35 ms ± 0.50 | 2.45 ms ± 0.55 | 0.96 |
| true | `true` (-N) | 1.03 ms ± 0.20 | 1.21 ms ± 0.33 | 0.86 |
| yes | `yes \| head (GNU) -c 2G` | 4.56 s ± 0.18 | 4.51 s ± 0.18 | 1.01 |
| yes | `yes \| head (fast-shell) -c 2G` | 548 ms ± 127 | 66.0 ms ± 15.2 | 8.31 |

### 集計

| 対象 | ケースの数 | 速度比の中央値 | 最小 | 最大 |
|---|---:|---:|---:|---:|
| 全体 | 190 | 1.07 | 0.74 | 50.05 |
| テキスト処理 | 59 | 3.20 | 0.92 | 33.87 |
| ファイル操作 | 59 | 1.00 | 0.79 | 50.05 |
| ハッシュ・符号化 | 22 | 1.16 | 0.74 | 4.86 |
| 情報表示 | 27 | 0.90 | 0.78 | 4.89 |
| その他 | 23 | 0.90 | 0.82 | 8.31 |
| 起動時間のケース (-N) | 67 | 0.90 | 0.74 | 1.06 |
| それ以外 | 123 | 1.84 | 0.79 | 50.05 |

コマンドの数: 108、ケースの数: 190

起動時間のケース (-N) は 67 件のうち 59 件が GNU より遅い。差 (fast-shell − GNU) の中央値は +0.13 ms (最小 -0.09 ms、最大 +0.39 ms)。

### GNU より遅いケース (速度比 < 1.00。起動時間のケースを除く)

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| ln | `ln -s -t w/dst lnsrc/*` | 470 ms ± 126 | 598 ms ± 211 | 0.79 |
| sha384sum | `sha384sum rand-512m.bin` | 803 ms ± 80 | 964 ms ± 156 | 0.83 |
| rmdir | `rmdir w/d/*` (tmpfs) | 24.8 ms ± 3.5 | 28.2 ms ± 4.5 | 0.88 |
| install | `install rand-256m.bin w/out` | 73.0 ms ± 6.4 | 82.1 ms ± 12.2 | 0.89 |
| touch | `touch w/files/*` | 11.4 ms ± 1.2 | 12.7 ms ± 2.6 | 0.90 |
| sha512sum | `sha512sum rand-512m.bin` | 800 ms ± 60 | 887 ms ± 41 | 0.90 |
| split | `split -n l/10 text.txt w/x` | 99.7 ms ± 12.2 | 108 ms ± 12 | 0.92 |
| basename | `basename -a -s .txt $(seq -f /a/b/%g.txt 3000)` | 3.61 ms ± 0.87 | 3.89 ms ± 0.52 | 0.93 |
| mv | `mv -t w/dst w/files/*` | 22.0 ms ± 4.6 | 23.7 ms ± 4.5 | 0.93 |
| chown | `chown -R 0:0 tree` | 40.6 ms ± 5.4 | 43.6 ms ± 7.7 | 0.93 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` | 2.45 s ± 0.67 | 2.62 s ± 0.74 | 0.94 |
| chgrp | `chgrp -R 0 tree` | 43.7 ms ± 6.2 | 46.7 ms ± 7.3 | 0.94 |
| ln | `ln -s -t w/dst lnsrc/*` (tmpfs) | 15.2 ms ± 2.1 | 16.1 ms ± 2.3 | 0.94 |
| rmdir | `rmdir -p w/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x` | 3.06 ms ± 1.22 | 3.15 ms ± 0.42 | 0.97 |
| cp | `cp -r tree w/tree` | 5.18 s ± 2.07 | 5.30 s ± 0.83 | 0.98 |
| rmdir | `rmdir w/d/*` | 842 ms ± 91 | 849 ms ± 75 | 0.99 |
| sha224sum | `sha224sum rand-512m.bin` | 376 ms ± 32 | 378 ms ± 38 | 0.99 |
| rm | `rm -rf w/tree` (tmpfs) | 48.8 ms ± 8.2 | 49.1 ms ± 5.4 | 1.00 |

## まとめ

- **全体**: 108 コマンド・190 ケースで、速度比の中央値は 1.07。起動時間のケース (67 件) を除くと 1.84。
  カテゴリ別では、テキスト処理が 3.20 (59 件すべてが 0.9 以上、`split -n l/10` 以外は GNU より速い)、
  ハッシュ・符号化が 1.16、ファイル操作が 1.00、情報表示・その他が 0.90 (ほとんどが起動時間のケース)。
- **大きく速いもの**: ユーザー空間へのコピーを省けるもの (`dd of=/dev/null` 13〜50 倍、`cat`・`tee` の
  パイプへの出力 24〜27 倍。`splice`・`sendfile` 等でカーネルの中で転送する。各 README を参照)、末尾から
  読めるもの (`head -n -10` 34 倍)、GNU の処理が 1 文字ずつのもの
  (`wc` の既定 (`LC_ALL=C`) 16.5 倍、`od` 9〜16 倍、`tsort` 11 倍、`tr -d` 6.5 倍)。
  `wc` は GNU 9.4 の単一バイトのロケールの経路が、空白でない印字可能な文字ごとに `btowc` を呼ぶ
  (`isnbspace`) ため、`LC_ALL=C` のほうが `C.UTF-8` (1.02 s) より遅い (3.34 s)。
- **起動時間**: 起動だけのケースは 67 件のうち 59 件で GNU より遅く、差の中央値は 0.13 ms (最大 0.39 ms。
  GNU の 1.0〜1.4 ms に対して 1 割前後)。各 README のとおり、Rust の実行ファイルが `libgcc_s.so` を
  動的にリンクする分と標準ライブラリの初期化の分 (true の README を参照)。`base64 small3.txt` (0.74) は
  これに読み込みのバッファの確保が加わる。
- **GNU より遅いケース (起動時間のケースを除く)**: 上の表の 18 件。見当は次のとおり。
  - `sha384sum`・`sha512sum` (0.83・0.90)、`sha224sum` (0.99): Ubuntu の GNU は OpenSSL (libcrypto) の
    アセンブリ実装を使い、SHA-512 系はそれより遅い (cksum の README の「実装」を参照)。SHA-1・SHA-256 系はほぼ
    同等。
  - ディスク (ext4) の上で大量に作る・消すケース (`ln -s` 0.79、`mkdir -p` 0.94、`cp -r` 0.98、`rmdir` 0.99、
    `install` 0.89): 時間のほとんどがカーネルと書き戻しで、標準偏差が平均の 1〜4 割と大きい。GNU・fast-shell を
    続けて計測するため、先に走った側の書き戻しが後の側に重なる。実際、`mkdir -p` は (この表の前に行い、採らなかった) 1 回目の計測で
    0.38、順序を入れ替えた計測では fast-shell が 1.6 倍速かった。同じケースを tmpfs で測ると `cp -r` 1.83・
    `mkdir -p` 1.36・`rm -rf` 1.00・`ln -s` 0.94 で、差はほぼ無くなる。
  - 多数の引数を受け取るケース (`touch` 5000 個 0.90、`mv` 2000 個 0.93、`basename -a` 3000 個 0.93、
    `rmdir` 1 万個 (tmpfs) 0.88、`ln -s` (tmpfs) 0.94): 処理はファイルごとに 1〜2 回のシステムコールで GNU と
    同じ。差は 0.3〜3 ms で、起動時間の差と、引数を `OsString` に複製する分 (ln・basename 等の README を参照)。
  - `chown -R`・`chgrp -R` (0.93・0.94): ほとんどがシステム時間 (`fchownat`) で、差は標準偏差の範囲内
    (chown の README と同じ)。
  - `split -n l/10` (0.92): 1 GiB 弱を 10 個のファイルに書く処理で、書き込み (ページキャッシュ) が律速
    (split の README と同じ傾向)。
  - `rmdir -p` (20 階層、0.97): 3 ms 程度で、ほぼ起動時間の差。
- **各 README の計測結果との違い** (条件が違うので目安): `base64`・`base32` の符号化 (README 2.2 倍・1.8 倍、
  今回 1.46・1.29) と `basenc --base64url` (3.4 倍・2.26) は README より差が小さい。`yes | head` (GNU の head)
  は README の 1.4 倍に対して 1.01 (読み手の GNU の head が律速)。逆に `sort` (README 1.7 倍、今回 3.20。
  README は 288 MiB を `-o` で書いた) と `du -a` (README 約 1.2 倍、今回 3.72。出力をパイプに書いたため 1 行
  ごとの `write` の差が大きく出た) は README より差が大きい。
- **除外したもの**: なし (108 コマンドすべてを計測した)。時間で決まる `sleep` は `sleep 0`、`timeout` は
  すぐ終わるコマンドを包んだ場合、`yes` は `head -c 2G` で切った場合だけを測った。`stty` は試験用の擬似端末、
  `chroot` は `/` への chroot、`hostname`・`chown` 等は状態を変えない操作 (名前の表示・同じ所有者への変更) だけを
  測った。`libstdbuf` (コマンドではない共有ライブラリ) は `stdbuf` のケースに含まれる。
- **計測のばらつき**: 仮想マシンの上での計測で、同じケースの 2 回の計測の間でも、ディスクを使うケースは
  ±30% 以上、それ以外も ±10% 程度変わることがある。速度比 0.9〜1.1 の差は、ばらつきの範囲と見るのがよい。

## 再現のしかた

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
