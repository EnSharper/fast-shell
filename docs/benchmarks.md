# ベンチマーク (v0.1.0-alpha.2 の後の main)

fast-shell の v0.1.0-alpha.2 の後の main (コミット `1b8a025`) の全コマンド (108 個。`[` と `arch` を含む) を、GNU coreutils 9.4 と
[hyperfine](https://github.com/sharkdp/hyperfine) で比べた結果。計測に使ったスクリプトは
[`bench/`](../bench/) にあり、同じ手順で再現できる (「再現のしかた」を参照)。

各コマンドの README の「計測結果」は、実装したときに別の条件 (入力の大きさ・他の作業との並行など) で
計測したもので、この文書の値とは一致しない。

前回 (v0.1.0-alpha.2、2026-12-08) の計測からは、`wc`・`seq`・`numfmt`・`sort`・`od`・`ls`・`date` などの高速化と、
起動時間の短縮が入っている。前回との違いは「v0.1.0-alpha.2 からの変化」にまとめた。

## 計測の環境

| 項目 | 値 |
|---|---|
| CPU | Intel(R) Xeon(R) Processor @ 2.10GHz (`lscpu` の型番。AVX2・AVX-512・SHA-NI あり)。前回は 2.30GHz と表示される別の CPU だった |
| コア数 | 4 (1 コア 1 スレッド。仮想マシン) |
| メモリ | 15 GiB |
| カーネル | Linux 6.18.44 (x86-64) |
| ディストリビューション | Ubuntu 24.04.5 LTS |
| ファイルシステム | ext4 (仮想ディスク)。一部のケースは tmpfs (`/dev/shm`) |
| GNU | coreutils 9.4 (下記) |
| Rust | rustc 1.97.0 (`cargo build --release --locked --workspace`。ワークスペースの release プロファイル: `opt-level = 3`・`lto = "fat"`・`codegen-units = 1`・`panic = "abort"`) |
| fast-shell | v0.1.0-alpha.2 の後の main (コミット `1b8a025`。`--version` の表示は 0.1.0-alpha.2 のまま)。実行ファイルはマージ前の `f490f61` からビルドした (`crates/` と `Cargo.toml`・`Cargo.lock` は同じ内容) |
| hyperfine | 2.0.0 |
| 計測の日付 | 2026-12-22 |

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
  - 表の値は、全ケースを 1 回通して計測したもの。計測し直した値で置き換えたケースは無い。
- **交互の計測**: 速度比が前回より 1 割以上下がったケース、1 未満のケース (起動時間のケースを除く)、前回から大きく
  変わったケースは、GNU・v0.1.0-alpha.2・今回の 3 つを同じ VM で 1 回ずつ無作為な順に実行して確かめ直した
  (中央値の比。回数は下記)。「交互」と書いた値はこれを指す。hyperfine は
  GNU を先に続けて計測するので、順序や時間による揺れが比に入るが、交互の計測では入りにくい。この計測には
  `bench/` に無い一時的なスクリプトを使い、読み手 (64 KiB のパイプから読む) も hyperfine と違うので、
  `cat`・`tee` のようにパイプの速さで決まるケースの比は表と一致しない。
  - 実行の回数: 速度比が下がったケースと 1 未満のケースは 21 回、大きく変わったケースは 13 回 (`yes` は 5 回、
    起動時間のケースは 300 回)。起動時間のケースは 67 件のうち 5 件 (`true`・`[`・`who -a`・`date -d`・`base64`) だけを
    交互に計測した。
  - 次のケースは、この計測を複数回行った。値は回の順に「・」で区切って全部の回を書く:
    `sha512sum` 4 回 (21・41・21・21 回ずつ)、`sha384sum`・`fmt`・`mkdir -p` (ext4)・`uniq -c`・`shred -z`・`split -n` 3 回
    (21 回ずつ)、`yes | head` 3 回 (5 回ずつ)、`join j1.txt j2.txt` 3 回 (13・21・21 回ずつ)。それ以外は 1 回。
  - ほかに `fmt`・`mkdir -p`・`sha384sum`・`join` を計測した回があるが、時間切れで打ち切られて生データが残らな
    かったので、値は載せていない (この 4 ケースはその後で計測し直した)。
- **ロケール**: `LC_ALL=C`。ロケールで処理が変わる主なコマンド (`sort`・`wc`・`tr`・`uniq -i`・`ls -lR`) は
  `LC_ALL=C.UTF-8` も計測した (表の「C.UTF-8」)。`date` は `TZ=Asia/Tokyo`。
- **データ** (`bench/gen-data.sh`・`bench/gen.py` で作る。約 3.2 GiB。乱数の種は固定。
  前回と同じデータで、乱数から作るファイルは別の場所に作り直したものと内容が一致することを確かめた。`dec.txt` だけを足した):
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
  - 195 件のうち、違ったものは無い (完全に一致 189 件、`dd` の転送速度だけの違い 4 件、比べていない `mktemp` 2 件)。
- **速度比**: GNU の平均 / fast-shell の平均。1 より大きいほど fast-shell が速い。

## 結果

表は `bench/report.py` の出力をそのまま載せた (「交互」の列だけは後から足した)。時間は平均 ± 標準偏差。「-N」は起動時間のケース、「入力」は標準入力に与えたファイル、「tmpfs」は作業場所を tmpfs に置いたケース。※1 は「方法」の出力の一致の例外。

### テキスト処理

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| cat | `cat text.txt` | 196 ms ± 11 | 10.0 ms ± 1.9 | 19.60 |
| cat | `cat -n text-64m.txt` | 147 ms ± 12 | 99.0 ms ± 7.5 | 1.48 |
| cat | `cat text.txt \| wc -c` (読み手は GNU の wc) | 204 ms ± 6 | 65.2 ms ± 7.7 | 3.13 |
| comm | `comm c1.txt c2.txt` | 804 ms ± 60 | 253 ms ± 15 | 3.18 |
| comm | `comm -12 c1.txt c2.txt` | 456 ms ± 52 | 249 ms ± 39 | 1.83 |
| csplit | `csplit -s -f w/xx chap.txt "/^== Chapter/" "{*}"` | 282 ms ± 46 | 76.5 ms ± 7.1 | 3.68 |
| cut | `cut -f1 tsv.txt` | 577 ms ± 42 | 158 ms ± 22 | 3.66 |
| cut | `cut -f2,5 tsv.txt` | 731 ms ± 43 | 237 ms ± 27 | 3.09 |
| cut | `cut -c5 tsv.txt` | 298 ms ± 22 | 81.1 ms ± 9.7 | 3.68 |
| date | `date -f dates.txt` | 422 ms ± 59 | 179 ms ± 27 | 2.35 |
| dircolors | `dircolors -b big_ext.txt` | 473 ms ± 56 | 189 ms ± 20 | 2.50 |
| expand | `expand tsv.txt` | 1.42 s ± 0.08 | 355 ms ± 25 | 4.01 |
| factor | `factor` (入力 `seq2m.txt`) | 1.08 s ± 0.13 | 326 ms ± 13 | 3.31 |
| factor | `factor` (入力 `rand64.txt`) | 858 ms ± 39 | 398 ms ± 10 | 2.15 |
| fmt | `fmt text-64m.txt` | 1.20 s ± 0.11 | 787 ms ± 165 | 1.52 |
| fmt | `fmt -u -w 40 text-64m.txt` | 1.14 s ± 0.11 | 592 ms ± 87 | 1.93 |
| fold | `fold text.txt` | 1.64 s ± 0.14 | 309 ms ± 16 | 5.30 |
| fold | `fold -s -w 40 text-64m.txt` | 487 ms ± 47 | 115 ms ± 11 | 4.22 |
| head | `head -n 1000000 text.txt` | 98.1 ms ± 10.6 | 40.5 ms ± 3.2 | 2.42 |
| head | `head -n -10 text.txt` | 239 ms ± 22 | 8.84 ms ± 2.14 | 27.09 |
| join | `join j1.txt j2.txt` | 996 ms ± 140 | 303 ms ± 41 | 3.29 |
| join | `join -v1 j1.txt j2.txt` | 859 ms ± 123 | 316 ms ± 51 | 2.72 |
| nl | `nl text-64m.txt` | 517 ms ± 62 | 110 ms ± 12 | 4.71 |
| nl | `nl -ba text-64m.txt` | 615 ms ± 45 | 115 ms ± 11 | 5.35 |
| numfmt | `numfmt --to=si` (入力 `nums.txt`) | 791 ms ± 183 | 118 ms ± 23 | 6.73 |
| numfmt | `numfmt --from=si` (入力 `si.txt`) | 812 ms ± 121 | 121 ms ± 8 | 6.73 |
| numfmt | `numfmt --to=si` (入力 `dec.txt`) | 817 ms ± 102 | 180 ms ± 14 | 4.52 |
| od | `od rand-16m.bin` | 1.28 s ± 0.17 | 101 ms ± 11 | 12.74 |
| od | `od -A x -t x1z rand-16m.bin` | 2.61 s ± 0.45 | 122 ms ± 10 | 21.44 |
| paste | `paste text-64m.txt tsv.txt` | 992 ms ± 63 | 275 ms ± 14 | 3.62 |
| paste | `paste -s text-64m.txt` | 263 ms ± 46 | 60.1 ms ± 6.2 | 4.37 |
| pr | `pr text-64m.txt` | 859 ms ± 117 | 138 ms ± 6 | 6.21 |
| pr | `pr -3 text-64m.txt` | 594 ms ± 43 | 249 ms ± 25 | 2.38 |
| ptx | `ptx ptx.txt` | 372 ms ± 37 | 231 ms ± 19 | 1.61 |
| seq | `seq 1 50000000` | 1.13 s ± 0.06 | 537 ms ± 23 | 2.10 |
| seq | `seq 0 0.1 1000000` | 3.04 s ± 0.33 | 108 ms ± 7 | 28.27 |
| shuf | `shuf --random-source=rand-16m.bin text-64m.txt` | 586 ms ± 111 | 187 ms ± 22 | 3.14 |
| shuf | `shuf --random-source=rand-256m.bin -i 1-10000000` | 2.33 s ± 0.41 | 338 ms ± 28 | 6.89 |
| sort | `sort sort.txt` | 1.39 s ± 0.04 | 326 ms ± 11 | 4.25 |
| sort | `sort sort.txt` (C.UTF-8) | 1.95 s ± 0.13 | 328 ms ± 17 | 5.96 |
| sort | `sort -n num.txt` | 810 ms ± 56 | 163 ms ± 12 | 4.97 |
| sort | `sort -n text-64m.txt` | 857 ms ± 45 | 305 ms ± 20 | 2.81 |
| sort | `sort -g dec.txt` | 3.23 s ± 0.15 | 202 ms ± 13 | 15.96 |
| split | `split -l 100000 text.txt w/x` | 194 ms ± 16 | 116 ms ± 9 | 1.67 |
| split | `split -n l/10 text.txt w/x` | 120 ms ± 6 | 127 ms ± 35 | 0.95 |
| tac | `tac text.txt` | 590 ms ± 23 | 372 ms ± 15 | 1.58 |
| tac | `tac -s "e " text-64m.txt` | 254 ms ± 30 | 160 ms ± 11 | 1.59 |
| tail | `tail -n 1000000 text.txt` | 70.7 ms ± 8.7 | 11.6 ms ± 1.3 | 6.08 |
| tail | `cat text.txt \| tail -n 10` | 330 ms ± 36 | 123 ms ± 8 | 2.69 |
| tee | `tee` (入力 `text.txt`) | 219 ms ± 13 | 11.2 ms ± 3.1 | 19.56 |
| tee | `tee w/o1` (入力 `text.txt`) | 503 ms ± 28 | 303 ms ± 29 | 1.66 |
| tr | `tr a-z A-Z` (入力 `text.txt`) | 411 ms ± 79 | 228 ms ± 13 | 1.80 |
| tr | `tr a-z A-Z` (C.UTF-8、入力 `text.txt`) | 416 ms ± 49 | 232 ms ± 12 | 1.79 |
| tr | `tr -d aeiou` (入力 `text.txt`) | 1.56 s ± 0.09 | 203 ms ± 11 | 7.69 |
| tsort | `tsort dag.txt` | 3.04 s ± 0.19 | 319 ms ± 16 | 9.53 |
| unexpand | `unexpand tsv-exp.txt` | 995 ms ± 86 | 224 ms ± 8 | 4.44 |
| unexpand | `unexpand -a tsv-exp.txt` | 2.23 s ± 0.10 | 693 ms ± 47 | 3.22 |
| uniq | `uniq sorted.txt` | 309 ms ± 30 | 91.4 ms ± 8.3 | 3.38 |
| uniq | `uniq -c sorted.txt` | 397 ms ± 47 | 108 ms ± 14 | 3.69 |
| uniq | `uniq -i sorted.txt` (C.UTF-8) | 328 ms ± 52 | 112 ms ± 13 | 2.94 |
| wc | `wc text.txt` | 4.92 s ± 0.69 | 55.8 ms ± 11.2 | 88.24 |
| wc | `wc text.txt` (C.UTF-8) | 1.29 s ± 0.12 | 66.9 ms ± 11.1 | 19.21 |
| wc | `wc -l text.txt` | 49.5 ms ± 5.1 | 33.0 ms ± 4.1 | 1.50 |

### ファイル操作

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| chcon | `chcon -R u:r:t:s0 ctree` | 66.5 ms ± 9.7 | 65.9 ms ± 10.6 | 1.01 |
| chcon | `chcon u:r:t:s0 ctree/d000/f000` (-N) | 1.56 ms ± 0.18 | 1.51 ms ± 0.24 | 1.03 |
| chgrp | `chgrp -R 0 tree` | 46.5 ms ± 5.9 | 48.3 ms ± 6.6 | 0.96 |
| chmod | `chmod -R u+w tree` | 53.7 ms ± 7.6 | 51.3 ms ± 8.1 | 1.05 |
| chmod | `chmod 644 w/one` (-N) | 1.47 ms ± 0.18 | 1.56 ms ± 0.38 | 0.94 |
| chown | `chown -R 0:0 tree` | 49.5 ms ± 6.0 | 47.4 ms ± 6.3 | 1.05 |
| chown | `chown 0:0 w/one` (-N) | 1.62 ms ± 0.19 | 1.73 ms ± 0.23 | 0.94 |
| cp | `cp rand-256m.bin w/out` | 94.7 ms ± 10.5 | 98.0 ms ± 8.5 | 0.97 |
| cp | `cp -r tree w/tree` | 389 ms ± 31 | 287 ms ± 14 | 1.35 |
| cp | `cp -r tree w/tree` (tmpfs) | 323 ms ± 19 | 174 ms ± 8 | 1.86 |
| dd | `dd if=rand-512m.bin of=/dev/null bs=1M` | 84.4 ms ± 4.1 | 7.54 ms ± 0.82 | 11.20 |
| dd | `dd if=rand-512m.bin of=/dev/null` | 427 ms ± 45 | 7.32 ms ± 0.81 | 58.32 |
| dd | `dd if=text.txt bs=1M conv=ucase` | 370 ms ± 19 | 185 ms ± 11 | 1.99 |
| dd | `dd if=rand-512m.bin bs=1M \| cat > /dev/null` (読み手は GNU の cat) | 499 ms ± 21 | 90.1 ms ± 8.8 | 5.54 |
| df | `df` (-N) | 1.65 ms ± 0.19 | 1.62 ms ± 0.22 | 1.02 |
| df | `df -h /` (-N) | 1.53 ms ± 0.18 | 1.54 ms ± 0.19 | 0.99 |
| dir | `dir lsdir` | 39.8 ms ± 4.9 | 21.3 ms ± 3.1 | 1.87 |
| du | `du -s tree` | 31.5 ms ± 3.8 | 30.3 ms ± 3.8 | 1.04 |
| du | `du -a tree` | 115 ms ± 23 | 31.5 ms ± 3.5 | 3.66 |
| install | `install rand-256m.bin w/out` | 95.6 ms ± 6.3 | 100.0 ms ± 9.1 | 0.96 |
| install | `install -d w/a/b/c` (-N) | 2.03 ms ± 0.32 | 1.75 ms ± 0.28 | 1.16 |
| link | `link w/a w/b` (-N) | 1.58 ms ± 0.29 | 1.67 ms ± 0.36 | 0.95 |
| ln | `ln -t w/dst lnsrc/*` | 55.8 ms ± 4.2 | 52.6 ms ± 5.3 | 1.06 |
| ln | `ln -s -t w/dst lnsrc/*` | 61.5 ms ± 5.6 | 64.4 ms ± 6.5 | 0.96 |
| ln | `ln -s -t w/dst lnsrc/*` (tmpfs) | 21.6 ms ± 1.9 | 21.8 ms ± 1.9 | 0.99 |
| ls | `ls lsdir` | 30.8 ms ± 4.1 | 20.2 ms ± 2.2 | 1.52 |
| ls | `ls -l lsdir` | 142 ms ± 15 | 96.4 ms ± 9.0 | 1.47 |
| ls | `ls -lR tree` (C.UTF-8) | 83.9 ms ± 11.1 | 50.3 ms ± 4.7 | 1.67 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` | 163 ms ± 15 | 167 ms ± 17 | 0.97 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` (tmpfs) | 56.0 ms ± 5.0 | 40.1 ms ± 3.8 | 1.40 |
| mkdir | `mkdir w/e` (-N) | 1.74 ms ± 0.25 | 1.62 ms ± 0.29 | 1.07 |
| mkfifo | `mkfifo w/f` (-N) | 1.79 ms ± 0.44 | 1.61 ms ± 0.32 | 1.11 |
| mknod | `mknod w/f p` (-N) | 1.66 ms ± 0.21 | 1.46 ms ± 0.21 | 1.14 |
| mktemp | `mktemp -p w` (-N) ※1 | 1.44 ms ± 0.17 | 1.52 ms ± 0.23 | 0.95 |
| mktemp | `mktemp -u -p w XXXXXXXXXX` (-N) ※1 | 1.41 ms ± 0.18 | 1.44 ms ± 0.25 | 0.98 |
| mv | `mv w/a w/b` (-N) | 2.07 ms ± 0.65 | 1.69 ms ± 0.37 | 1.23 |
| mv | `mv -t w/dst w/files/*` | 32.0 ms ± 3.8 | 33.5 ms ± 5.0 | 0.96 |
| pathchk | `pathchk /usr/bin/sort` (-N) | 1.37 ms ± 0.20 | 1.46 ms ± 0.21 | 0.94 |
| pathchk | `xargs -0 -a list0 pathchk -p` | 179 ms ± 5 | 138 ms ± 4 | 1.29 |
| readlink | `readlink -f /usr/bin/ls` (-N) | 1.42 ms ± 0.17 | 1.38 ms ± 0.19 | 1.03 |
| readlink | `xargs -0 -a list0 readlink -f` | 514 ms ± 14 | 278 ms ± 9 | 1.85 |
| realpath | `realpath .` (-N) | 1.38 ms ± 0.16 | 1.39 ms ± 0.20 | 0.99 |
| realpath | `xargs -0 -a list0 realpath -q` | 542 ms ± 12 | 284 ms ± 7 | 1.91 |
| rm | `rm -rf w/tree` | 375 ms ± 17 | 371 ms ± 20 | 1.01 |
| rm | `rm -rf w/tree` (tmpfs) | 65.0 ms ± 10.1 | 69.2 ms ± 6.0 | 0.94 |
| rm | `rm nonexistent` (-N) | 1.43 ms ± 0.18 | 1.54 ms ± 0.29 | 0.93 |
| rmdir | `rmdir w/d/*` | 1.04 s ± 0.07 | 1.06 s ± 0.08 | 0.98 |
| rmdir | `rmdir w/d/*` (tmpfs) | 38.3 ms ± 5.0 | 41.2 ms ± 4.5 | 0.93 |
| rmdir | `rmdir -p w/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x` | 5.46 ms ± 1.40 | 5.94 ms ± 2.44 | 0.92 |
| shred | `shred -n 1 w/rand-64m.bin` | 171 ms ± 19 | 69.8 ms ± 5.1 | 2.45 |
| shred | `shred -n 0 -z w/rand-64m.bin` | 112 ms ± 17 | 65.4 ms ± 6.5 | 1.72 |
| stat | `stat lnsrc/*` | 66.9 ms ± 8.5 | 29.1 ms ± 3.0 | 2.30 |
| stat | `stat -c %s lnsrc/*` | 12.8 ms ± 1.2 | 12.1 ms ± 1.2 | 1.06 |
| stat | `stat text.txt` (-N) | 1.76 ms ± 0.25 | 1.61 ms ± 0.20 | 1.09 |
| sync | `sync small3.txt` (-N) | 1.41 ms ± 0.18 | 1.46 ms ± 0.21 | 0.97 |
| touch | `touch w/a` (-N) | 1.55 ms ± 0.24 | 1.57 ms ± 0.23 | 0.99 |
| touch | `touch w/files/*` | 19.0 ms ± 1.9 | 19.3 ms ± 2.0 | 0.98 |
| truncate | `truncate -s 1M w/a` (-N) | 1.53 ms ± 0.18 | 1.64 ms ± 0.35 | 0.93 |
| unlink | `unlink w/a` (-N) | 1.63 ms ± 0.44 | 1.63 ms ± 0.45 | 1.00 |
| vdir | `vdir lsdir` | 139 ms ± 16 | 90.6 ms ± 7.9 | 1.53 |

### ハッシュ・符号化

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| b2sum | `b2sum rand-512m.bin` | 859 ms ± 80 | 755 ms ± 75 | 1.14 |
| base32 | `base32 rand-256m.bin` | 736 ms ± 78 | 557 ms ± 20 | 1.32 |
| base32 | `base32 -d rand-256m.b32` | 1.24 s ± 0.20 | 460 ms ± 32 | 2.68 |
| base64 | `base64 rand-256m.bin` | 667 ms ± 74 | 398 ms ± 26 | 1.68 |
| base64 | `base64 -d rand-256m.b64` | 1.56 s ± 0.09 | 423 ms ± 45 | 3.69 |
| base64 | `base64 small3.txt` (-N) | 1.43 ms ± 0.19 | 1.48 ms ± 0.25 | 0.96 |
| basenc | `basenc --base64url rand-64m.bin` | 252 ms ± 16 | 97.0 ms ± 7.8 | 2.60 |
| basenc | `basenc --base16 -d rand-64m.b16` | 994 ms ± 72 | 214 ms ± 15 | 4.64 |
| cksum | `cksum rand-512m.bin` | 107 ms ± 9 | 79.4 ms ± 4.6 | 1.34 |
| cksum | `cksum -a sha256 rand-512m.bin` | 479 ms ± 65 | 468 ms ± 29 | 1.02 |
| cksum | `cksum many/*` | 17.2 ms ± 2.6 | 13.5 ms ± 2.5 | 1.27 |
| md5sum | `md5sum rand-512m.bin` | 932 ms ± 67 | 888 ms ± 32 | 1.05 |
| md5sum | `md5sum many/*` | 22.3 ms ± 2.3 | 19.0 ms ± 1.9 | 1.17 |
| sha1sum | `sha1sum rand-512m.bin` | 421 ms ± 36 | 429 ms ± 41 | 0.98 |
| sha224sum | `sha224sum rand-512m.bin` | 475 ms ± 25 | 457 ms ± 26 | 1.04 |
| sha256sum | `sha256sum rand-512m.bin` | 464 ms ± 24 | 461 ms ± 52 | 1.01 |
| sha256sum | `sha256sum many/*` | 22.6 ms ± 2.6 | 15.9 ms ± 2.4 | 1.42 |
| sha256sum | `sha256sum small3.txt` (-N) | 1.91 ms ± 0.23 | 1.50 ms ± 0.22 | 1.27 |
| sha384sum | `sha384sum rand-512m.bin` | 1.15 s ± 0.22 | 1.11 s ± 0.13 | 1.04 |
| sha512sum | `sha512sum rand-512m.bin` | 1.01 s ± 0.15 | 1.14 s ± 0.18 | 0.89 |
| sum | `sum rand-512m.bin` | 1.04 s ± 0.04 | 439 ms ± 13 | 2.38 |
| sum | `sum -s rand-512m.bin` | 133 ms ± 13 | 70.5 ms ± 9.4 | 1.88 |

### 情報表示

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| arch | `arch` (-N) | 1.43 ms ± 0.24 | 1.35 ms ± 0.21 | 1.06 |
| date | `date -d "2024-01-01 12:00 +1 day"` (-N) | 1.48 ms ± 0.28 | 1.48 ms ± 0.23 | 1.00 |
| env | `env` (-N) | 1.41 ms ± 0.33 | 1.38 ms ± 0.19 | 1.03 |
| env | `env -i A=1 /usr/bin/true` (-N) | 2.25 ms ± 0.42 | 2.25 ms ± 0.29 | 1.00 |
| groups | `groups` (-N) | 1.47 ms ± 0.16 | 1.47 ms ± 0.17 | 1.00 |
| hostid | `hostid` (-N) | 1.49 ms ± 0.24 | 1.47 ms ± 0.18 | 1.01 |
| hostname | `hostname` (-N) | 1.42 ms ± 0.18 | 1.42 ms ± 0.25 | 1.00 |
| id | `id` (-N) | 1.68 ms ± 0.29 | 1.55 ms ± 0.18 | 1.08 |
| id | `id -Gn` (-N) | 1.63 ms ± 0.22 | 1.50 ms ± 0.18 | 1.09 |
| logname | `logname` (-N) | 1.40 ms ± 0.20 | 1.46 ms ± 0.22 | 0.96 |
| nproc | `nproc` (-N) | 1.40 ms ± 0.21 | 1.40 ms ± 0.19 | 1.00 |
| pinky | `pinky` (-N) | 1.40 ms ± 0.23 | 1.44 ms ± 0.28 | 0.97 |
| pinky | `pinky -l root` (-N) | 1.44 ms ± 0.21 | 1.43 ms ± 0.16 | 1.01 |
| printenv | `printenv HOME` (-N) | 1.39 ms ± 0.29 | 1.33 ms ± 0.20 | 1.04 |
| printenv | `printenv` (-N) | 1.38 ms ± 0.24 | 1.39 ms ± 0.24 | 0.99 |
| pwd | `pwd` (-N) | 1.35 ms ± 0.21 | 1.37 ms ± 0.28 | 0.99 |
| stty | `stty -F pty -a` (-N) | 1.42 ms ± 0.24 | 1.45 ms ± 0.29 | 0.98 |
| stty | `stty -F pty -g` (-N) | 1.43 ms ± 0.18 | 1.42 ms ± 0.23 | 1.00 |
| tty | `tty` (入力 `/dev/null`、-N) | 1.41 ms ± 0.18 | 1.41 ms ± 0.19 | 1.00 |
| uname | `uname -a` (-N) | 1.44 ms ± 0.24 | 1.46 ms ± 0.53 | 0.99 |
| uptime | `uptime` (-N) | 1.46 ms ± 0.17 | 1.45 ms ± 0.20 | 1.01 |
| uptime | `uptime wtmp.big` | 189 ms ± 20 | 41.6 ms ± 3.7 | 4.54 |
| users | `users` (-N) | 1.36 ms ± 0.20 | 1.45 ms ± 0.23 | 0.94 |
| users | `users wtmp.big` | 204 ms ± 24 | 53.6 ms ± 5.5 | 3.81 |
| who | `who -a` (-N) | 1.46 ms ± 0.21 | 1.47 ms ± 0.21 | 0.99 |
| who | `who wtmp.big` | 480 ms ± 70 | 151 ms ± 12 | 3.18 |
| whoami | `whoami` (-N) | 1.44 ms ± 0.16 | 1.46 ms ± 0.16 | 0.98 |

### その他

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| [ | `[ 1 -lt 2 ]` (-N) | 1.41 ms ± 0.18 | 1.44 ms ± 0.25 | 0.98 |
| basename | `basename /usr/bin/sort` (-N) | 1.37 ms ± 0.21 | 1.32 ms ± 0.21 | 1.04 |
| basename | `basename -a -s .txt $(seq -f /a/b/%g.txt 3000)` | 4.64 ms ± 0.61 | 4.52 ms ± 0.58 | 1.03 |
| chroot | `chroot / /usr/bin/true` (-N) | 2.33 ms ± 0.30 | 2.41 ms ± 0.40 | 0.97 |
| dirname | `dirname /usr/bin/sort` (-N) | 1.35 ms ± 0.26 | 1.38 ms ± 0.23 | 0.98 |
| echo | `echo hello world` (-N) | 1.35 ms ± 0.18 | 1.33 ms ± 0.20 | 1.01 |
| expr | `expr 1 + 2` (-N) | 1.47 ms ± 0.24 | 1.39 ms ± 0.26 | 1.06 |
| expr | `expr foo.tar.gz : ".*\.\(.*\)"` (-N) | 1.47 ms ± 0.30 | 1.36 ms ± 0.26 | 1.08 |
| false | `false` (-N) | 1.35 ms ± 0.25 | 1.34 ms ± 0.21 | 1.01 |
| kill | `kill -l` (-N) | 1.46 ms ± 0.17 | 1.42 ms ± 0.20 | 1.03 |
| kill | `kill -0 1` (-N) | 1.42 ms ± 0.17 | 1.45 ms ± 0.33 | 0.98 |
| nice | `nice -n 5 /usr/bin/true` (-N) | 2.40 ms ± 0.28 | 2.47 ms ± 0.82 | 0.97 |
| nohup | `nohup /usr/bin/true` (-N) | 2.45 ms ± 0.71 | 2.45 ms ± 0.27 | 1.00 |
| printf | `printf "%d %x %5.2f\n" 42 255 3.14159` (-N) | 1.40 ms ± 0.35 | 1.37 ms ± 0.20 | 1.02 |
| printf | `printf "%d\n" $(seq 100000)` | 46.4 ms ± 5.9 | 34.3 ms ± 3.2 | 1.35 |
| runcon | `runcon` (-N) | 1.62 ms ± 0.24 | 1.50 ms ± 0.21 | 1.08 |
| sleep | `sleep 0` (-N) | 1.49 ms ± 0.25 | 1.36 ms ± 0.22 | 1.09 |
| stdbuf | `stdbuf -oL /usr/bin/true` (-N) | 2.49 ms ± 0.31 | 2.45 ms ± 0.31 | 1.02 |
| test | `test -f text.txt` (-N) | 1.36 ms ± 0.29 | 1.41 ms ± 0.19 | 0.96 |
| timeout | `timeout 10 /usr/bin/true` (-N) | 2.90 ms ± 0.33 | 2.90 ms ± 0.26 | 1.00 |
| true | `true` (-N) | 1.35 ms ± 0.28 | 1.35 ms ± 0.29 | 1.00 |
| yes | `yes \| head -c 2G` (読み手は GNU の head) | 4.60 s ± 0.09 | 4.85 s ± 0.12 | 0.95 |
| yes | `yes \| head -c 2G` (読み手は fast-shell の head) | 832 ms ± 60 | 76.8 ms ± 9.8 | 10.83 |

### 集計

| 対象 | ケースの数 | 速度比の中央値 | 最小 | 最大 |
|---|---:|---:|---:|---:|
| 全体 | 195 | 1.27 | 0.89 | 88.24 |
| テキスト処理 | 63 | 3.62 | 0.95 | 88.24 |
| ファイル操作 | 60 | 1.04 | 0.92 | 58.32 |
| ハッシュ・符号化 | 22 | 1.27 | 0.89 | 4.64 |
| 情報表示 | 27 | 1.00 | 0.94 | 4.54 |
| その他 | 23 | 1.01 | 0.95 | 10.83 |
| 起動時間のケース (-N) | 67 | 1.00 | 0.93 | 1.27 |
| それ以外 | 128 | 2.13 | 0.89 | 88.24 |

コマンドの数: 108、ケースの数: 195

起動時間のケース (-N) は 67 件のうち 34 件が GNU より遅い。差 (fast-shell − GNU) の中央値は +0.00 ms (最小 -0.41 ms、最大 +0.11 ms)。

### GNU より遅いケース (速度比 < 1。起動時間のケースを除く)

丸める前の速度比で判定した (表示が 1.00 でも 1 未満のものを含む)。
「交互」は、GNU と 1 回ずつ交互に計測し直した中央値の速度比。複数の値は、計測を繰り返した各回の値 (「方法」を参照)。

| コマンド | ケース | GNU | fast-shell | 速度比 | 交互 |
|---|---|---:|---:|---:|---:|
| sha512sum | `sha512sum rand-512m.bin` | 1.01 s ± 0.15 | 1.14 s ± 0.18 | 0.89 | 0.97・0.93・0.95・0.96 |
| rmdir | `rmdir -p w/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x` | 5.46 ms ± 1.40 | 5.94 ms ± 2.44 | 0.92 | 1.01 |
| rmdir | `rmdir w/d/*` (tmpfs) | 38.3 ms ± 5.0 | 41.2 ms ± 4.5 | 0.93 | 1.03 |
| rm | `rm -rf w/tree` (tmpfs) | 65.0 ms ± 10.1 | 69.2 ms ± 6.0 | 0.94 | 0.97 |
| split | `split -n l/10 text.txt w/x` | 120 ms ± 6 | 127 ms ± 35 | 0.95 | 1.02・1.11・0.98 |
| yes | `yes \| head -c 2G` (読み手は GNU の head) | 4.60 s ± 0.09 | 4.85 s ± 0.12 | 0.95 | 0.96・1.02・0.98 |
| mv | `mv -t w/dst w/files/*` | 32.0 ms ± 3.8 | 33.5 ms ± 5.0 | 0.96 | 1.01 |
| ln | `ln -s -t w/dst lnsrc/*` | 61.5 ms ± 5.6 | 64.4 ms ± 6.5 | 0.96 | 0.97 |
| install | `install rand-256m.bin w/out` | 95.6 ms ± 6.3 | 100.0 ms ± 9.1 | 0.96 | 1.02 |
| chgrp | `chgrp -R 0 tree` | 46.5 ms ± 5.9 | 48.3 ms ± 6.6 | 0.96 | 0.97 |
| cp | `cp rand-256m.bin w/out` | 94.7 ms ± 10.5 | 98.0 ms ± 8.5 | 0.97 | 0.97 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` | 163 ms ± 15 | 167 ms ± 17 | 0.97 | 1.00・1.11・1.10 |
| touch | `touch w/files/*` | 19.0 ms ± 1.9 | 19.3 ms ± 2.0 | 0.98 | 1.00 |
| rmdir | `rmdir w/d/*` | 1.04 s ± 0.07 | 1.06 s ± 0.08 | 0.98 | 1.03 |
| sha1sum | `sha1sum rand-512m.bin` | 421 ms ± 36 | 429 ms ± 41 | 0.98 | 1.04 |
| ln | `ln -s -t w/dst lnsrc/*` (tmpfs) | 21.6 ms ± 1.9 | 21.8 ms ± 1.9 | 0.99 | 1.01 |

## v0.1.0-alpha.2 からの変化

前回と同じ 191 ケースの速度比 (GNU の平均 / fast-shell の平均) の比較。

| 対象 | ケースの数 | 中央値 (前回 → 今回) | 幾何平均 (前回 → 今回) | 1 未満のケース (前回 → 今回) |
|---|---:|---:|---:|---:|
| 全体 | 191 | 1.10 → 1.17 | 1.62 → 1.84 | 78 → 50 |
| 起動時間のケース (-N) | 67 | 0.92 → 1.00 | 0.91 → 1.01 | 60 → 34 |
| それ以外 | 124 | 1.78 → 1.96 | 2.21 → 2.54 | 18 → 16 |

- 0.9〜1.1 を同程度とみると、GNU より速いケースは 96 → 100 件、同程度は 60 → 90 件、遅いケースは 35 → 1 件
  (`sha512sum`)。
- 今回足した 4 ケース (`sort -n text-64m.txt`・`sort -g dec.txt`・`numfmt --to=si` の `dec.txt`・`dd | cat`) を
  含む 195 件では、中央値 1.27・幾何平均 1.88。

変化の大きいケース。前回と今回では CPU が違うので、「前回」「今回」の列の差には VM の違いも含まれる。
右の 2 列は、v0.1.0-alpha.2 のビルドと今回のビルドを今回の VM で交互に計測した速度比 (GNU の中央値 / 各版の
中央値) で、コードの変更の効果はこちらで見るのがよい。

| ケース | 前回 | 今回 | 交互: alpha.2 | 交互: 今回 | 変更 |
|---|---:|---:|---:|---:|---|
| `wc text.txt` | 17.27 | 88.24 | 16.60 | 85.43 | 単語数を 64 バイトごとのビットマスクで数える・`mmap` で読む |
| `wc text.txt` (C.UTF-8) | 4.86 | 19.21 | 5.47 | 21.16 | 同上 |
| `wc -l text.txt` | 1.16 | 1.50 | 1.06 | 1.38 | `mmap` で読む |
| `seq 0 0.1 1000000` | 2.83 | 28.27 | 3.09 | 25.19 | 小数の列を 10 進の整数の足し算で作る |
| `numfmt --to=si` (入力 `nums.txt`) | 1.40 | 6.73 | 1.35 | 6.88 | よくある形の数値を 80 ビットの計算を使わずに変換する |
| `numfmt --from=si` (入力 `si.txt`) | 1.78 | 6.73 | 2.08 | 7.82 | 同上 |
| `numfmt --to=si` (入力 `dec.txt`) | - | 4.52 | 1.07 | 4.70 | 同上 (小数の入力) |
| `sort -g dec.txt` | - | 15.96 | 0.62 | 15.49 | 比較でキーを読み直さない・`strtold` の高速化 |
| `sort -n text-64m.txt` (数値でない行) | - | 2.81 | 1.22 | 2.58 | 値が等しい行のキーを読み直さない |
| `sort sort.txt` | 3.63 | 4.25 | 3.11 | 3.92 | 大きなバッファに Transparent Huge Pages を使う |
| `sort sort.txt` (C.UTF-8) | 4.55 | 5.96 | 4.36 | 5.41 | 同上 |
| `sort -n num.txt` | 3.89 | 4.97 | 3.90 | 4.76 | 同上 |
| `od rand-16m.bin` | 9.45 | 12.74 | 9.06 | 13.59 | 8 進数を表で書く |
| `od -A x -t x1z rand-16m.bin` | 17.08 | 21.44 | 16.37 | 20.00 | 行ごとの処理を軽くする |
| `tr -d aeiou` | 5.84 | 7.69 | 6.31 | 7.41 | AVX2 の経路で `popcnt` を使う |
| `date -f dates.txt` | 1.74 | 2.35 | 2.19 | 2.63 | 行ごとのメモリの確保と時刻の変換を減らす |
| `dir lsdir` | 1.06 | 1.87 | 1.04 | 1.83 | 並べ替え・引用の判定・列の計算を軽くする |
| `ls lsdir` | 1.13 | 1.52 | 1.05 | 1.59 | 同上 |
| `sum -s rand-512m.bin` | 1.18 | 1.88 | 1.28 | 1.80 | `mmap` で読む |
| `cksum rand-512m.bin` | 1.11 | 1.34 | 1.04 | 1.33 | 同上 |
| `dd if=text.txt bs=1M conv=ucase` | 1.56 | 1.99 | 1.41 | 1.82 | 出力のパイプを 128 KiB に広げる |
| `base64 small3.txt` (-N) | 0.74 | 0.96 | 0.82 | 0.98 | 起動時の `cpuid`・メモリの確保を減らす |
| `true` (-N) | 0.79 | 1.00 | 0.91 | 0.99 | `libgcc_s.so` を読み込まない |
| `sha512sum rand-512m.bin` | 0.83 | 0.89 | 0.78・0.83・0.92・0.83 | 0.97・0.93・0.95・0.96 | SHA-512 の圧縮関数の自前の実装 (AVX2・BMI2) |

速度比が前回より 1 割以上下がったのは次の 10 ケース (丸める前の値で判定した)。右端は時間の比 (alpha.2 / 今回) で、
1 より小さいと今回の版のほうが遅い。

| ケース | 前回 | 今回 | 交互: alpha.2 | 交互: 今回 | 時間の比 (alpha.2 / 今回) |
|---|---:|---:|---:|---:|---:|
| `tee` (入力 `text.txt`) | 27.37 | 19.56 | 3.38 | 3.46 | 1.02 |
| `tsort dag.txt` | 13.10 | 9.53 | 9.50 | 10.47 | 1.10 |
| `comm -12 c1.txt c2.txt` | 2.29 | 1.83 | 2.04 | 2.12 | 1.04 |
| `dd if=rand-512m.bin of=/dev/null bs=1M` | 13.96 | 11.20 | 10.28 | 10.58 | 1.03 |
| `cat text.txt \| wc -c` | 3.67 | 3.13 | 3.03 | 3.14 | 1.03 |
| `shred -n 0 -z w/rand-64m.bin` | 2.01 | 1.72 | 1.62・1.73・1.62 | 1.59・1.71・1.55 | 0.98・0.99・0.96 |
| `chgrp -R 0 tree` | 1.11 | 0.96 | 0.95 | 0.97 | 1.01 |
| `fmt text-64m.txt` | 1.74 | 1.52 | 1.60・1.80・1.83 | 1.54・1.79・1.78 | 0.96・1.00・0.98 |
| `uniq -c sorted.txt` | 4.16 | 3.69 | 3.87・3.67・4.05 | 3.85・4.10・3.56 | 0.99・1.12・0.88 |
| `split -n l/10 text.txt w/x` | 1.05 | 0.95 | 1.02・1.04・1.00 | 1.02・1.11・0.98 | 1.00・1.07・0.98 |

- 交互に測った範囲では、コードの変更による低下と言えるケースは見つからなかった。`uniq -c` は回によって向きが逆で、
  まとめると 1.00。
- `shred -z` と `fmt` は、3 回とも今回の版が同じかわずかに遅い側に出た (3 回分の 63 組をまとめた、組ごとの時間の比の
  中央値は 0.98 と 0.97、95% 区間は 0.95〜1.02 と 0.90〜1.00)。そこで 2026-12-23 に v0.1.0-alpha.2 (`6791102`) と main
  (`fc9fbb2`) を同じ場所でビルドし直して調べたところ、2〜3% の低下は再現しなかった。
  - 命令数 (callgrind。デバッグ情報を付けたビルドで計測) は `fmt text-64m.txt` が 76.531 億と 76.530 億、`shred -n 0 -z` が 139.0 万と 136.7 万で、今回の版が
    わずかに少ない。`fmt` の整形の関数の機械語は、参照先の番地を除いて同じ (64 バイト境界からの位置は違う)。書き込みの
    システムコールの回数も同じ (`fmt` 1027 回、`shred` 1 MiB を 64 回と `fdatasync` 1 回) で、ページフォルトは
    `shred` で 6〜7 回、`fmt` で 13〜14 回少ない。
  - 時間は、2 版とそれぞれの複製の計 4 つを 1 コアに固定して無作為な順に実行し、組ごとの時間の比 (alpha.2 / 今回。1 より
    小さいと今回の版のほうが遅い) の中央値と 95% 区間を求めた。1 組は 4 つを 1 回ずつ実行したもので、比は 2 対の比の
    幾何平均。同じ版の複製どうしの比の
    中央値も、回ごとに 0.98〜1.02 の範囲でばらつく。

    | ケース | 組数 | 時間の比 (回ごと) | まとめ (95% 区間) |
    |---|---:|---|---|
    | `shred -n 0 -z` (ext4) | 240 | 1.00・1.01 | 1.010 (0.995〜1.016) |
    | `shred -n 0 -z` (tmpfs) | 240 | 1.02・1.01 | 1.017 (1.002〜1.029) |
    | `fmt text-64m.txt` (出力はパイプ) | 480 | 0.975・0.990・1.002 | 0.994 (0.987〜1.000) |
    | `fmt text-64m.txt` (出力は `/dev/null`) | 480 | 0.997・0.998・1.008 | 1.002 (0.994〜1.012) |

  - `fmt` のパイプへの出力は、初めの 2 回 (120 組ずつ) をまとめると 0.988 (0.968〜0.997) と遅い側に出たが、確かめ直した
    3 回目 (240 組) では 1.002 (0.992〜1.017) だった。1% ほどの差までは否定できず、関数の配置の違いによる差は
    ありうるが、実行する命令がほぼ同じなので、コードは変えていない。CPU のサイクル数は、VM で性能カウンターを使えないため測っていない。
- 前回より速度比が下がったのは CPU や VM の状態の違いによるものと見ているが、個々の原因は調べていない。GNU の
  時間は多くのケースで前回より 1〜4 割長いが、`cat text.txt | wc -c` では GNU が 14% 短く、`chgrp -R` では 4% 長いだけ
  なので、「GNU も同じように遅くなった」だけではこの 2 件の低下は説明できない。
- `join j1.txt j2.txt` は、交互の計測の 1 回目で時間の比が 0.94 (今回の版が遅い側) だったが、95% 区間は 0.8〜1.1 で
  ばらつきの範囲。残りの 2 回は 1.14・1.06 だった。
- 起動時間のケースのうちの 62 件など、交互に測っていないケースは、hyperfine の比だけで判断している。

ディスク (ext4) の上で大量に作るケースは、前回は計測の順序による見かけの差で fast-shell が遅く出ていた
(`mkdir -p` 0.53・`cp -r` 0.69・`ln -s` 0.73)。今回は GNU の `mkdir -p` も 1.61 s から 163 ms になるなど時間が全体に
短く、`mkdir -p` 0.97・`cp -r` 1.35・`ln -s` 0.96 になった。同じ VM で alpha.2 と今回の版を交互に計測しても時間はほぼ
同じ (時間の比は `mkdir -p` 0.92・0.97・1.05、`cp -r` 1.02、`ln -s` 0.96) なので、これは環境の違いで、高速化の効果ではない。

## まとめ

- **全体**: 108 コマンド・195 ケースで、速度比の中央値は 1.27。起動時間のケース (67 件) を除くと 2.13。
  カテゴリ別では、テキスト処理が 3.62、ハッシュ・符号化が 1.27、ファイル操作が 1.04、情報表示が 1.00、その他が
  1.01 (情報表示・その他はほとんどが起動時間のケース)。テキスト処理で 1 未満なのは `split -n l/10` (0.95。交互に
  計測すると 1.02・1.11・0.98) だけ。
- **大きく速いもの**:
  - `wc` の既定 (`LC_ALL=C` 88 倍、`C.UTF-8` 19 倍): 単語数を SIMD で 64 バイトずつ数え、ページキャッシュを `mmap` で
    直接読む。GNU 9.4 の単一バイトのロケールの経路は、空白でない印字可能な文字ごとに `btowc` を呼ぶ (`isnbspace`)
    ため、`LC_ALL=C` のほうが `C.UTF-8` (1.29 s) より遅い (4.92 s)。
  - `dd of=/dev/null` (11〜58 倍): fast-shell は `sendfile` で `/dev/null` に送り、データをユーザー空間に
    読まない (GNU は `read` と `write` を繰り返す)。dd の README を参照。
  - パイプへの出力 (`cat` 20 倍・`tee` 20 倍): fast-shell は `splice` でカーネルの中でパイプに書く。
    この値は、hyperfine の `--output=pipe` が読んだデータを捨てるだけで読み手の時間がほとんどかからない
    ために最大に出たもの。実際の読み手が続く `cat text.txt | wc -c` (GNU の `wc`) では 3.13 倍だった。
  - `seq` の小数 28 倍、末尾から読める `head -n -10` 27 倍、`od` 13〜21 倍、`sort -g` の小数 16 倍、`tsort` 9.5 倍、
    `tr -d` 7.7 倍、`numfmt` 4.5〜6.7 倍。
- **起動時間**: 起動だけのケースの差 (fast-shell − GNU) の中央値は 0.00 ms (最小 -0.41 ms、最大 +0.11 ms) で、
  GNU と同程度になった (前回は +0.12 ms)。67 件のうち 34 件は平均が GNU より大きいが、速度比は 0.93 以上で、
  ばらつき (標準偏差は多くが 0.2〜0.3 ms) の範囲。
  - 前回遅かった主な原因は `cpuid` 命令 (VM では毎回 VM exit になり 1 回 5〜10 µs)。`libgcc_s.so.1` のコンストラクタの
    12 回と、memchr クレートの CPU の機能の判定の 8 回を取り除いた (true の README を参照)。Rust の標準の起動処理も
    省いた (起動時のシステムコールが約 20 回減る)。
- **GNU より遅いケース (起動時間のケースを除く)**: 上の表の 16 件。この 16 件のうちでは、交互に計測しても
  差が残ったのは `sha512sum` だけだった。
  - `sha512sum` (0.89。交互 0.97・0.93・0.95・0.96): SHA-512 系の圧縮関数が、Ubuntu の GNU が使う
    OpenSSL (libcrypto) のアセンブリ実装よりやや遅い。前回の後に自前の実装 (BMI2 を使い、ラウンドを展開した
    AVX2 版) に替えて差を縮めた (同じ VM での交互の計測で alpha.2 は 0.78・0.83・0.92・0.83。cksum・sha512sum の README を参照)。同じ圧縮関数を
    使う `sha384sum` は、表では 1.04 だが、交互に計測すると 0.91・0.92・0.87 (alpha.2 は
    0.85・0.84・0.76) で、やはり GNU のほうが速い。
  - 残りの 15 件: 交互の速度比は 0.96〜1.11 で、差はばらつきの範囲。ほとんどがシステムコールか、ページキャッシュ・
    パイプへの書き込みの時間 (`yes | head` は、GNU の head が hyperfine のパイプへ 8 KiB ずつ書くことが律速)。
  - 前回遅かった多数の引数を受け取るケース (`basename -a` 0.88 → 1.03、tmpfs の `rmdir` 0.88 → 0.93、`touch`
    0.95 → 0.98) は、引数の複製を取り除き (`fsh_common::argv`)、交互に計測すると 0.97〜1.03 で差が無い。
- **ディスク (ext4) の上で大量に作る・消すケースの注意** (`mkdir -p`・`cp -r`・`ln -s`・`rm -rf`・`rmdir`):
  前回の調査で、計測の順序の影響を受けることを確かめた。この ext4 はジャーナル無しで、新しい inode を
  割り当てるときに最近 (60 秒以内、dirty なら 300 秒以内) 削除された inode を読み飛ばす (カーネルの
  `recently_deleted`)。`--prepare` が毎回数千〜2 万個の inode を消すので、計測が進むほど遅くなり、後に計測する
  fast-shell が不利になることがある。今回は前回ほどの影響は見えなかったが、条件によって再び出うる
  (その理由は調べていない)。tmpfs のケースはこの影響を受けない。
- **各 README の計測結果との違い** (条件が違うので目安): `base64`・`base32` の符号化 (README 2.2 倍・1.8 倍、今回
  1.68・1.32) と `basenc --base64url` (3.4 倍・2.60) は README より差が小さい。`sort` (README 1.7 倍、今回 4.25。README は
  288 MiB を `-o` で書いた) と `du -a` (README 約 1.2 倍、今回 3.66。出力をパイプに書いたため 1 行ごとの `write` の差が
  大きく出た) は README より差が大きい。`yes | head` (GNU の head) は README の 1.4 倍に対して 0.95 (README は出力先が
  `/dev/null`)。
- **除外したもの**: なし (108 コマンドすべてを計測した)。時間で決まる `sleep` は `sleep 0`、`timeout` は
  すぐ終わるコマンドを包んだ場合、`yes` は `head -c 2G` で切った場合だけを測った。`stty` は試験用の擬似端末、
  `chroot` は `/` への chroot、`hostname`・`chown` 等は状態を変えない操作 (名前の表示・同じ所有者への変更) だけを
  測った。`libstdbuf` (コマンドではない共有ライブラリ) は `stdbuf` のケースに含まれる。
- **計測のばらつき**: 共有の仮想マシンの上での計測で、同じケースの 2 回の計測の間でも、ディスクを使うケースは
  ±30% 以上、それ以外も ±10〜20% 程度変わることがある。速度比 0.9〜1.1 の差は、ばらつきの範囲と見るのがよい。
  今回の VM は CPU の型番の表示も動作の速さも前回と違い (GNU の時間が多くのケースで長い)、絶対時間は前回と比べられない。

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
