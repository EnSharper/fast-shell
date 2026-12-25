# ベンチマーク (v0.1.0-alpha.4 の公開前の main)

fast-shell の v0.1.0-alpha.4 の公開前の main (コミット `eff5343`) の全コマンド (108 個。`[` と `arch` を含む) を、
GNU coreutils 9.4 と [hyperfine](https://github.com/sharkdp/hyperfine) で比べた結果。計測に使ったスクリプトは
[`bench/`](../bench/) にあり、同じ手順で再現できる (「再現のしかた」を参照)。

各コマンドの README の「計測結果」は、実装したときに別の条件 (入力の大きさ・他の作業との並行など) で
計測したもので、この文書の値とは一致しない。

この文書の「前回」は、v0.1.0-alpha.3 の公開前の main (コミット `81c4bae`) を 2026-12-24 に計測したもの。
v0.1.0-alpha.3 からの速度の変化は、配布物を今回と同じ日に測り直して比べた (「v0.1.0-alpha.3 からの変化」)。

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
| Rust | rustc 1.101.0 (`cargo build --release --locked --workspace --target x86_64-unknown-linux-gnu`。v0.1.0-alpha.3 の配布物と同じ版で、同じく GCC 11 でリンクした: `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=gcc-11`)。前回は 1.97.0 |
| fast-shell | コミット `eff5343` (`--version` の表示は 0.1.0-alpha.3 のまま) |
| hyperfine | 2.0.0 |
| 計測の日付 | 2026-12-25 |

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
    パイプ・リダイレクト・`$(...)`・ワイルドカードを含むケースだけ `--shell=default` (sh) で実行した。
  - 出力は `--output=pipe` (hyperfine が読むパイプ) に書いた。標準入力を与えるケース (表の「入力」) は
    `--input` を使った。hyperfine は読んだデータを捨てるだけなので、`splice` でカーネルの中で書く `cat`・`tee`
    などは、実際の読み手が続く場合 (`cat text.txt | wc -c`) より速度比が大きく出る。
  - ファイルを作る・消すケースは `--prepare` で毎回作業場所 (`w/`) を作り直した。作業場所がディスクの
    上なら、作り直した後に `sync` してから計測した。
  - `chown`・`chgrp`・`chroot` は、用心のため `unshare -m -u` の中で実行した。
  - 計測は `flock /tmp/fast-shell-bench.lock` で排他し、他の計測やビルドと並行させていない。
  - 表の値は、全ケースを 1 回通して計測したもの。計測し直した値で置き換えたケースは無い。
- **交互の計測**: v0.1.0-alpha.3 との比較と、差が微妙なケースの確かめ直しには、比べる版を 1 回ずつ無作為な順に
  実行することを繰り返した値を使った。「交互」と書いた値はこれを指す。機械の調子が変わっても、全部の版に同じように影響する。
  - 1 回目: 236 ケースすべてを、GNU・v0.1.0-alpha.3 の配布物・今回の 3 つで 15 回ずつ (起動時間のケースは 200 回ずつ)。
  - 2 回目: alpha.3 より遅く出たケースなど 15 件を、alpha.3・今回それぞれの実行ファイルの複製も加えて 41 回ずつ。複製との差は、
    計測の揺れの目安になる。
  - 3 回目: GNU より遅く出たケース、前回「alpha.2 より遅い」としたケース、標準入出力の扱いで遅くなったケースの 36 件を、
    GNU・v0.1.0-alpha.2 の配布物・v0.1.0-alpha.3 の配布物・今回・今回の複製で 41 回ずつ。
  - 4 回目: `cut`・`sort -k`・`ls -v` など 10 件を、2 回目と同じ 4 つで 31 回ずつ。
  - 「時間の比」は組ごとの比の中央値で、括弧内は 95% 区間 (ブートストラップ)。1 より小さいと今回のほうが遅い。複数回
    計測したものは「・」で区切って全部を書く。
  - この計測には `bench/` に無い一時的なスクリプトを使った。読み手 (Python で 256 KiB ずつ読む) が hyperfine と
    違うので、パイプの速さで決まるケース (`cat`・`head -n -10`・`tee`・`tail -n`) の比は表と一致しない。
- **ロケール**: `LC_ALL=C`。ロケールで処理が変わる主なコマンド (`sort`・`wc`・`tr`・`uniq -i`・`ls -lR`) と日本語の入力は
  `LC_ALL=C.UTF-8` も計測した (表の「C.UTF-8」)。
- **データ** (`bench/gen-data.sh`・`bench/gen.py` で作る。約 4.1 GiB。乱数の種は固定。前回のデータをそのまま使い、
  今回足したケース用に `ver.txt`・`verdir`・`merge16`・`merge300`・`ja.txt`・`blanky.txt`・`holes.bin` を足した):
  - テキスト: 1000 語の英単語風の語彙で 1 行 0〜15 語 (`text.txt` 256 MiB、`text-64m.txt` 64 MiB)、
    タブ区切りの 6〜12 列 (`tsv.txt` 160 MiB。`tsv-exp.txt` はそれを GNU の `expand` で展開したもの)、
    `sort` 用のランダムな行 (`sort.txt` 100 MiB / 約 320 万行) と整数 (`num.txt` 200 万行)、`uniq` 用の
    同じ行が 1〜12 回続く 100 MiB (`sorted.txt`)、`join` 用の 400 万行・200 万行 (`j1.txt`・`j2.txt`)、
    `comm` 用の 300 万行・200 万行 (`c1.txt`・`c2.txt`)、`csplit` 用の 10 万行ごとに見出しのある 64 MiB
    (`chap.txt`)、`ptx` 用の 2 MiB など。
  - バイナリ: 乱数 512 MiB (`rand-512m.bin`) と、その先頭 256・64・16 MiB。1 MiB ごとに 4 分の 3 が 0 の 512 MiB (`holes.bin`。穴の無いファイル)。`base64`・`base32`・`basenc` の
    復号用に GNU で符号化したもの。
  - 数値・その他: `factor` 用の 1〜200 万と 64 ビットの乱数 2 万個、`numfmt` 用の 200 万個 (と GNU の
    `--to=si` で変換したもの)、小数 200 万個 (`dec.txt`。整数部 1〜9 桁・小数部 1〜6 桁)、`tsort` 用の DAG (要素 20 万・関係 100 万)、`date -f` 用の 10 万行、
    `dircolors` 用の 200 万行、10 万件の wtmp (`who`・`users`・`uptime` 用)。
  - 短い行・ログ: 空行約 1678 万行 (`blank.txt`)、0〜6 文字の行 1000 万行 (`short.txt`。`short-sorted.txt` はそれを
    GNU の `sort` で並べ替えたもの)、時刻・ホスト・サービス・レベルと 3〜10 語のログのような行 100 万行 (`log.txt` 94 MiB)。
  - 版の番号・日本語・空行: 版の番号の付いた名前 40 万行 (`ver.txt`)、日本語風のテキスト 64 MiB (`ja.txt`)、1〜4 語の行の後に
    空行が 0〜60 行続く 64 MiB (`blanky.txt`)。
  - ディレクトリ: `tree` (100 ディレクトリ × 200 ファイル。1 割に 100 バイトの中身)、`lsdir` (30,000 項目の
    平らなディレクトリ)、`lnsrc` (空のファイル 5000 個)、`many` (2000 バイトのファイル 1000 個)、
    `files16k` (16 KiB のファイル 4000 個)、
    `verdir` (版の番号の付いた名前の空のファイル 2 万個)、`merge16`・`merge300` (並べ替え済みのファイル 16 個・300 個。それぞれ計 100 万行)、
    `list0` (`find /usr -print0`。readlink・realpath・pathchk 用)。
- **出力の一致**: 計測の前に `bench/check.sh` で、すべてのケースの標準出力・終了コード (と、ファイルを作る
  ケースは作ったファイルの内容) が GNU と fast-shell で一致することを確かめた。
  - 236 件のうち、違ったものは無い (完全に一致 226 件、`dd` の転送速度の行だけの違い 8 件、比べていない `mktemp` 2 件)。
  - ※1 `mktemp` は出力が乱数の名前なので比べていない。
  - 出力を `/dev/null` に捨てるケースは、終了コードと標準エラー出力だけを比べたことになる。
  - `uptime`・`date -f`・`df` は実行の時刻で変わる値があるので、数字を除いて比べた。`env`・`printenv` は、確認の
    ときにシェルが設定する `_` の行を除いて比べた。標準エラー出力は、プログラム名に付くパスを除いて比べた。
- **速度比**: GNU の平均 / fast-shell の平均。1 より大きいほど fast-shell が速い。経過時間の比で、CPU 時間の比では
  ない (「まとめ」の「並列の計算と CPU 時間」を参照)。

## 結果

この節は `bench/report.py` の出力をそのまま載せた。時間は平均 ± 標準偏差。「-N」は起動時間のケース、「入力」は標準入力に
与えたファイル、「tmpfs」は作業場所を tmpfs に置いたケース、`NAME=VALUE` は設定した環境変数。※1 は「方法」の
出力の一致の例外。

パイプのケースのうち、「読み手は」と書いたもの以外で複数のコマンドが並ぶものは、GNU どうし・fast-shell どうしで比べた。
ただし `cat ... | tail -n 10`・`cat ... | wc`・`cat ... | cksum`・`cat rand-256m.bin | ... > w/out` の先頭の `cat` は、どちらも GNU のもの。

### テキスト処理

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| cat | `cat text.txt` | 179 ms ± 9 | 11.3 ms ± 1.8 | 15.81 |
| cat | `cat -n text-64m.txt` | 122 ms ± 11 | 76.2 ms ± 4.6 | 1.60 |
| cat | `cat text.txt \| wc -c` (読み手は GNU の wc) | 199 ms ± 11 | 63.9 ms ± 6.6 | 3.11 |
| cat | `cat -A short.txt` | 179 ms ± 12 | 72.9 ms ± 6.7 | 2.46 |
| cat | `cat text.txt \| cat > /dev/null` | 184 ms ± 11 | 8.31 ms ± 1.26 | 22.18 |
| cat | `cat < rand-512m.bin > /dev/null` | 76.9 ms ± 4.0 | 75.7 ms ± 5.8 | 1.02 |
| cat | `cat rand-256m.bin \| cat > w/out` | 151 ms ± 7 | 116 ms ± 13 | 1.30 |
| comm | `comm c1.txt c2.txt` | 687 ms ± 32 | 143 ms ± 19 | 4.81 |
| comm | `comm -12 c1.txt c2.txt` | 400 ms ± 54 | 95.8 ms ± 15.8 | 4.18 |
| csplit | `csplit -s -f w/xx chap.txt "/^== Chapter/" "{*}"` | 225 ms ± 29 | 64.7 ms ± 7.8 | 3.48 |
| cut | `cut -f1 tsv.txt` | 486 ms ± 38 | 105 ms ± 13 | 4.62 |
| cut | `cut -f2,5 tsv.txt` | 658 ms ± 41 | 155 ms ± 9 | 4.23 |
| cut | `cut -c5 tsv.txt` | 283 ms ± 28 | 65.8 ms ± 10.4 | 4.30 |
| cut | `cut -c1-2 short.txt` | 202 ms ± 20 | 145 ms ± 31 | 1.40 |
| cut | `cut -d" " -f1 blanky.txt` | 331 ms ± 45 | 105 ms ± 6 | 3.16 |
| date | `date -f dates.txt` (`TZ=Asia/Tokyo`) | 306 ms ± 57 | 124 ms ± 28 | 2.48 |
| dircolors | `dircolors -b big_ext.txt` | 278 ms ± 36 | 131 ms ± 19 | 2.12 |
| expand | `expand tsv.txt` | 1.19 s ± 0.11 | 327 ms ± 10 | 3.64 |
| factor | `factor` (入力 `seq2m.txt`) | 719 ms ± 108 | 194 ms ± 19 | 3.71 |
| factor | `factor` (入力 `rand64.txt`) | 706 ms ± 57 | 354 ms ± 34 | 2.00 |
| fmt | `fmt text-64m.txt` | 1.13 s ± 0.21 | 538 ms ± 24 | 2.10 |
| fmt | `fmt -u -w 40 text-64m.txt` | 932 ms ± 35 | 541 ms ± 93 | 1.72 |
| fold | `fold text.txt` | 1.22 s ± 0.07 | 222 ms ± 13 | 5.51 |
| fold | `fold -s -w 40 text-64m.txt` | 426 ms ± 88 | 96.4 ms ± 7.0 | 4.42 |
| head | `head -n 1000000 text.txt` | 97.3 ms ± 9.1 | 24.3 ms ± 2.6 | 4.01 |
| head | `head -n -10 text.txt` | 217 ms ± 13 | 10.9 ms ± 1.3 | 19.88 |
| head | `head -c 256M rand-512m.bin > w/out` | 166 ms ± 12 | 89.3 ms ± 6.1 | 1.86 |
| join | `join j1.txt j2.txt` | 745 ms ± 57 | 299 ms ± 75 | 2.49 |
| join | `join -v1 j1.txt j2.txt` | 668 ms ± 112 | 243 ms ± 31 | 2.74 |
| nl | `nl text-64m.txt` | 422 ms ± 49 | 83.9 ms ± 6.6 | 5.03 |
| nl | `nl -ba text-64m.txt` | 405 ms ± 30 | 83.4 ms ± 6.9 | 4.86 |
| numfmt | `numfmt --to=si` (入力 `nums.txt`) | 563 ms ± 52 | 95.4 ms ± 8.5 | 5.91 |
| numfmt | `numfmt --from=si` (入力 `si.txt`) | 656 ms ± 32 | 98.5 ms ± 11.6 | 6.66 |
| numfmt | `numfmt --to=si` (入力 `dec.txt`) | 587 ms ± 71 | 152 ms ± 17 | 3.87 |
| od | `od rand-16m.bin` | 1.00 s ± 0.06 | 57.9 ms ± 6.4 | 17.32 |
| od | `od -A x -t x1z rand-16m.bin` | 1.77 s ± 0.16 | 62.4 ms ± 4.6 | 28.43 |
| paste | `paste text-64m.txt tsv.txt` | 797 ms ± 26 | 190 ms ± 7 | 4.19 |
| paste | `paste -s text-64m.txt` | 194 ms ± 13 | 29.2 ms ± 1.4 | 6.63 |
| paste | `paste short.txt short.txt` | 428 ms ± 30 | 98.1 ms ± 7.1 | 4.37 |
| paste | `paste blank.txt blank.txt` | 186 ms ± 25 | 114 ms ± 18 | 1.63 |
| pr | `pr text-64m.txt` | 623 ms ± 91 | 107 ms ± 9 | 5.81 |
| pr | `pr -3 text-64m.txt` | 510 ms ± 46 | 200 ms ± 25 | 2.56 |
| pr | `pr ja.txt` (C.UTF-8) | 603 ms ± 102 | 82.3 ms ± 7.8 | 7.32 |
| ptx | `ptx ptx.txt` | 311 ms ± 26 | 188 ms ± 20 | 1.65 |
| seq | `seq 1 50000000` | 954 ms ± 64 | 274 ms ± 11 | 3.48 |
| seq | `seq 0 0.1 1000000` | 2.23 s ± 0.19 | 57.1 ms ± 5.7 | 39.03 |
| shuf | `shuf --random-source=rand-16m.bin text-64m.txt` | 428 ms ± 67 | 141 ms ± 16 | 3.05 |
| shuf | `shuf --random-source=rand-256m.bin -i 1-10000000` | 1.64 s ± 0.21 | 267 ms ± 23 | 6.13 |
| sort | `sort sort.txt` | 1.13 s ± 0.05 | 246 ms ± 19 | 4.60 |
| sort | `sort sort.txt` (C.UTF-8) | 1.57 s ± 0.09 | 259 ms ± 12 | 6.05 |
| sort | `sort -n num.txt` | 676 ms ± 49 | 121 ms ± 9 | 5.56 |
| sort | `sort -n text-64m.txt` | 643 ms ± 36 | 164 ms ± 8 | 3.91 |
| sort | `sort -g dec.txt` | 2.58 s ± 0.19 | 147 ms ± 11 | 17.57 |
| sort | `sort log.txt` | 530 ms ± 33 | 138 ms ± 5 | 3.83 |
| sort | `sort -k2,2 -k4,4 -k3,3 log.txt` | 1.72 s ± 0.16 | 201 ms ± 8 | 8.52 |
| sort | `sort -c short-sorted.txt` | 107 ms ± 7 | 64.7 ms ± 7.5 | 1.65 |
| sort | `sort -V ver.txt` | 385 ms ± 30 | 172 ms ± 20 | 2.23 |
| sort | `sort -V log.txt` | 2.12 s ± 0.24 | 239 ms ± 12 | 8.87 |
| sort | `sort -m merge16/*` | 232 ms ± 9 | 119 ms ± 11 | 1.95 |
| sort | `sort -m merge300/*` | 472 ms ± 38 | 305 ms ± 23 | 1.55 |
| split | `split -l 100000 text.txt w/x` | 171 ms ± 13 | 108 ms ± 5 | 1.58 |
| split | `split -n l/10 text.txt w/x` | 105 ms ± 9 | 102 ms ± 8 | 1.03 |
| split | `split -n 1/1 rand-256m.bin > w/out` | 92.4 ms ± 4.2 | 88.4 ms ± 4.1 | 1.05 |
| tac | `tac text.txt` | 523 ms ± 49 | 210 ms ± 15 | 2.49 |
| tac | `tac -s "e " text-64m.txt` | 218 ms ± 15 | 57.7 ms ± 4.5 | 3.77 |
| tac | `tac short.txt` | 256 ms ± 39 | 62.2 ms ± 10.0 | 4.12 |
| tac | `tac blank.txt` | 142 ms ± 28 | 64.9 ms ± 8.2 | 2.20 |
| tail | `tail -n 1000000 text.txt` | 67.7 ms ± 4.3 | 11.4 ms ± 0.8 | 5.97 |
| tail | `cat text.txt \| tail -n 10` | 294 ms ± 35 | 105 ms ± 4 | 2.80 |
| tail | `tail -c +1 rand-256m.bin > w/out` | 164 ms ± 12 | 95.5 ms ± 9.3 | 1.71 |
| tee | `tee` (入力 `text.txt`) | 165 ms ± 12 | 10.5 ms ± 1.4 | 15.70 |
| tee | `tee w/o1` (入力 `text.txt`) | 329 ms ± 35 | 161 ms ± 11 | 2.04 |
| tee | `cat text.txt \| tee /dev/null \| cat > /dev/null` | 432 ms ± 41 | 8.44 ms ± 0.55 | 51.22 |
| tee | `tee < rand-512m.bin > /dev/null` | 83.7 ms ± 4.9 | 69.3 ms ± 3.7 | 1.21 |
| tee | `tee < rand-256m.bin > w/out` | 134 ms ± 12 | 88.7 ms ± 4.9 | 1.51 |
| tee | `cat rand-256m.bin \| tee > w/out` | 294 ms ± 19 | 117 ms ± 8 | 2.51 |
| tr | `tr a-z A-Z` (入力 `text.txt`) | 323 ms ± 22 | 125 ms ± 7 | 2.59 |
| tr | `tr a-z A-Z` (C.UTF-8、入力 `text.txt`) | 327 ms ± 33 | 123 ms ± 5 | 2.67 |
| tr | `tr -d aeiou` (入力 `text.txt`) | 1.36 s ± 0.08 | 118 ms ± 7 | 11.59 |
| tsort | `tsort dag.txt` | 2.32 s ± 0.05 | 218 ms ± 40 | 10.65 |
| unexpand | `unexpand tsv-exp.txt` | 720 ms ± 22 | 182 ms ± 10 | 3.95 |
| unexpand | `unexpand -a tsv-exp.txt` | 1.95 s ± 0.09 | 602 ms ± 36 | 3.23 |
| uniq | `uniq sorted.txt` | 290 ms ± 43 | 72.6 ms ± 10.2 | 4.00 |
| uniq | `uniq -c sorted.txt` | 369 ms ± 42 | 85.5 ms ± 13.5 | 4.31 |
| uniq | `uniq -i sorted.txt` (C.UTF-8) | 323 ms ± 50 | 89.9 ms ± 15.7 | 3.59 |
| uniq | `cut -d" " -f4 log.txt \| sort \| uniq -c` | 352 ms ± 32 | 99.3 ms ± 9.1 | 3.55 |
| wc | `wc text.txt` | 3.68 s ± 0.23 | 48.4 ms ± 4.8 | 76.02 |
| wc | `wc text.txt` (C.UTF-8) | 1.14 s ± 0.12 | 66.4 ms ± 12.1 | 17.18 |
| wc | `wc -l text.txt` | 48.4 ms ± 5.3 | 36.3 ms ± 2.8 | 1.34 |
| wc | `cat text.txt \| wc` | 4.28 s ± 0.58 | 114 ms ± 10 | 37.57 |
| wc | `wc -L text-64m.txt` | 1.07 s ± 0.19 | 36.2 ms ± 5.5 | 29.71 |
| wc | `wc -L text-64m.txt` (C.UTF-8) | 314 ms ± 31 | 44.0 ms ± 5.4 | 7.14 |
| wc | `wc -L ja.txt` | 167 ms ± 38 | 36.1 ms ± 5.7 | 4.62 |
| wc | `wc -L ja.txt` (C.UTF-8) | 921 ms ± 145 | 180 ms ± 27 | 5.10 |

### ファイル操作

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| chcon | `chcon -R u:r:t:s0 ctree` | 50.0 ms ± 4.6 | 49.8 ms ± 4.8 | 1.00 |
| chcon | `chcon u:r:t:s0 ctree/d000/f000` (-N) | 1.23 ms ± 0.14 | 1.18 ms ± 0.13 | 1.05 |
| chgrp | `chgrp -R 0 tree` | 35.1 ms ± 2.8 | 35.4 ms ± 3.1 | 0.99 |
| chmod | `chmod -R u+w tree` | 43.1 ms ± 6.1 | 42.9 ms ± 6.2 | 1.00 |
| chmod | `chmod 644 w/one` (-N) | 1.11 ms ± 0.24 | 1.12 ms ± 0.15 | 0.99 |
| chown | `chown -R 0:0 tree` | 37.2 ms ± 4.3 | 36.4 ms ± 3.5 | 1.02 |
| chown | `chown 0:0 w/one` (-N) | 1.19 ms ± 0.14 | 1.16 ms ± 0.14 | 1.03 |
| cp | `cp rand-256m.bin w/out` | 79.0 ms ± 6.1 | 77.0 ms ± 4.3 | 1.03 |
| cp | `cp -r tree w/tree` | 278 ms ± 33 | 185 ms ± 19 | 1.50 |
| cp | `cp -r tree w/tree` (tmpfs) | 194 ms ± 15 | 118 ms ± 13 | 1.65 |
| dd | `dd if=rand-512m.bin of=/dev/null bs=1M` | 73.4 ms ± 3.4 | 5.26 ms ± 0.75 | 13.96 |
| dd | `dd if=rand-512m.bin of=/dev/null` | 348 ms ± 39 | 5.08 ms ± 0.55 | 68.52 |
| dd | `dd if=text.txt bs=1M conv=ucase` | 336 ms ± 18 | 167 ms ± 9 | 2.01 |
| dd | `dd if=rand-512m.bin bs=1M \| cat > /dev/null` (読み手は GNU の cat) | 454 ms ± 25 | 79.1 ms ± 3.5 | 5.74 |
| dd | `dd if=holes.bin of=w/out bs=1M conv=sparse` (tmpfs) | 122 ms ± 5 | 116 ms ± 5 | 1.06 |
| dd | `dd bs=1M < rand-512m.bin \| cat > /dev/null` (読み手は GNU の cat) | 462 ms ± 22 | 376 ms ± 24 | 1.23 |
| dd | `dd of=w/out bs=1M < rand-256m.bin` | 91.4 ms ± 5.4 | 93.9 ms ± 6.7 | 0.97 |
| dd | `dd if=rand-256m.bin bs=1M > w/out` | 93.1 ms ± 7.6 | 94.9 ms ± 5.3 | 0.98 |
| df | `df` (-N) | 1.32 ms ± 0.18 | 1.34 ms ± 0.21 | 0.98 |
| df | `df -h /` (-N) | 1.28 ms ± 0.19 | 1.30 ms ± 0.22 | 0.99 |
| dir | `dir lsdir` | 27.0 ms ± 3.0 | 14.0 ms ± 2.0 | 1.93 |
| du | `du -s tree` | 25.5 ms ± 3.5 | 24.1 ms ± 3.2 | 1.06 |
| du | `du -a tree` | 105 ms ± 25 | 26.6 ms ± 3.9 | 3.93 |
| install | `install rand-256m.bin w/out` | 78.8 ms ± 6.7 | 79.2 ms ± 4.8 | 0.99 |
| install | `install -d w/a/b/c` (-N) | 1.62 ms ± 0.22 | 1.38 ms ± 0.19 | 1.17 |
| link | `link w/a w/b` (-N) | 1.21 ms ± 0.19 | 1.23 ms ± 0.18 | 0.99 |
| ln | `ln -t w/dst lnsrc/*` | 44.7 ms ± 4.9 | 45.7 ms ± 4.8 | 0.98 |
| ln | `ln -s -t w/dst lnsrc/*` | 48.7 ms ± 5.3 | 48.3 ms ± 5.1 | 1.01 |
| ln | `ln -s -t w/dst lnsrc/*` (tmpfs) | 16.1 ms ± 2.5 | 15.5 ms ± 1.6 | 1.04 |
| ls | `ls lsdir` | 22.6 ms ± 3.1 | 12.3 ms ± 1.7 | 1.83 |
| ls | `ls -l lsdir` | 103 ms ± 9 | 64.9 ms ± 6.0 | 1.59 |
| ls | `ls -lR tree` (C.UTF-8) | 59.9 ms ± 6.4 | 37.5 ms ± 2.7 | 1.60 |
| ls | `ls -v verdir` | 48.5 ms ± 4.2 | 33.8 ms ± 4.0 | 1.43 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` | 123 ms ± 4 | 117 ms ± 8 | 1.05 |
| mkdir | `mkdir -p $(seq -f w/d/%g 10000)` (tmpfs) | 42.9 ms ± 3.9 | 30.5 ms ± 3.1 | 1.41 |
| mkdir | `mkdir w/e` (-N) | 1.44 ms ± 0.19 | 1.29 ms ± 0.23 | 1.12 |
| mkfifo | `mkfifo w/f` (-N) | 1.32 ms ± 0.17 | 1.26 ms ± 0.25 | 1.04 |
| mknod | `mknod w/f p` (-N) | 1.36 ms ± 0.18 | 1.18 ms ± 0.16 | 1.15 |
| mktemp | `mktemp -p w` (-N) ※1 | 1.23 ms ± 0.17 | 1.22 ms ± 0.21 | 1.01 |
| mktemp | `mktemp -u -p w XXXXXXXXXX` (-N) ※1 | 1.10 ms ± 0.15 | 1.15 ms ± 0.16 | 0.96 |
| mv | `mv w/a w/b` (-N) | 1.36 ms ± 0.14 | 1.16 ms ± 0.14 | 1.17 |
| mv | `mv -t w/dst w/files/*` | 20.5 ms ± 2.7 | 19.9 ms ± 1.9 | 1.03 |
| pathchk | `pathchk /usr/bin/sort` (-N) | 1.20 ms ± 0.19 | 1.13 ms ± 0.18 | 1.06 |
| pathchk | `xargs -0 -a list0 pathchk -p` | 136 ms ± 7 | 123 ms ± 6 | 1.10 |
| readlink | `readlink -f /usr/bin/ls` (-N) | 1.09 ms ± 0.13 | 1.07 ms ± 0.13 | 1.02 |
| readlink | `xargs -0 -a list0 readlink -f` | 396 ms ± 19 | 232 ms ± 11 | 1.71 |
| realpath | `realpath .` (-N) | 1.19 ms ± 0.15 | 1.15 ms ± 0.19 | 1.04 |
| realpath | `xargs -0 -a list0 realpath -q` | 407 ms ± 16 | 224 ms ± 10 | 1.82 |
| rm | `rm -rf w/tree` | 242 ms ± 18 | 286 ms ± 23 | 0.85 |
| rm | `rm -rf w/tree` (tmpfs) | 50.7 ms ± 8.9 | 50.2 ms ± 4.3 | 1.01 |
| rm | `rm nonexistent` (-N) | 1.12 ms ± 0.13 | 1.14 ms ± 0.26 | 0.98 |
| rmdir | `rmdir w/d/*` | 832 ms ± 68 | 874 ms ± 61 | 0.95 |
| rmdir | `rmdir w/d/*` (tmpfs) | 31.2 ms ± 4.5 | 32.6 ms ± 5.9 | 0.96 |
| rmdir | `rmdir -p w/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x/x` | 4.20 ms ± 1.26 | 3.92 ms ± 1.02 | 1.07 |
| shred | `shred -n 1 w/rand-64m.bin` | 136 ms ± 15 | 51.4 ms ± 3.5 | 2.64 |
| shred | `shred -n 0 -z w/rand-64m.bin` | 99.8 ms ± 17.1 | 48.2 ms ± 2.1 | 2.07 |
| stat | `stat lnsrc/*` | 53.8 ms ± 6.3 | 22.7 ms ± 2.9 | 2.37 |
| stat | `stat -c %s lnsrc/*` | 9.27 ms ± 1.17 | 8.97 ms ± 1.23 | 1.03 |
| stat | `stat text.txt` (-N) | 1.43 ms ± 0.22 | 1.31 ms ± 0.18 | 1.09 |
| sync | `sync small3.txt` (-N) | 1.11 ms ± 0.15 | 1.09 ms ± 0.13 | 1.02 |
| touch | `touch w/a` (-N) | 1.27 ms ± 0.24 | 1.28 ms ± 0.18 | 0.99 |
| touch | `touch w/files/*` | 15.3 ms ± 2.4 | 16.5 ms ± 1.6 | 0.93 |
| truncate | `truncate -s 1M w/a` (-N) | 1.29 ms ± 0.19 | 1.21 ms ± 0.16 | 1.07 |
| unlink | `unlink w/a` (-N) | 1.20 ms ± 0.16 | 1.18 ms ± 0.16 | 1.01 |
| vdir | `vdir lsdir` | 107 ms ± 13 | 65.8 ms ± 4.5 | 1.63 |

### ハッシュ・符号化

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| b2sum | `b2sum rand-512m.bin` | 788 ms ± 146 | 632 ms ± 54 | 1.25 |
| b2sum | `b2sum files16k/*` | 166 ms ± 19 | 33.6 ms ± 2.2 | 4.93 |
| base32 | `base32 rand-256m.bin` | 570 ms ± 47 | 217 ms ± 10 | 2.62 |
| base32 | `base32 -d rand-256m.b32` | 982 ms ± 74 | 275 ms ± 19 | 3.58 |
| base64 | `base64 rand-256m.bin` | 508 ms ± 73 | 187 ms ± 15 | 2.72 |
| base64 | `base64 -d rand-256m.b64` | 1.26 s ± 0.14 | 229 ms ± 16 | 5.49 |
| base64 | `base64 small3.txt` (-N) | 1.19 ms ± 0.20 | 1.19 ms ± 0.17 | 1.00 |
| basenc | `basenc --base64url rand-64m.bin` | 210 ms ± 16 | 44.5 ms ± 2.8 | 4.71 |
| basenc | `basenc --base16 -d rand-64m.b16` | 856 ms ± 87 | 127 ms ± 17 | 6.72 |
| cksum | `cksum rand-512m.bin` | 98.9 ms ± 7.7 | 67.5 ms ± 6.7 | 1.47 |
| cksum | `cksum -a sha256 rand-512m.bin` | 437 ms ± 40 | 416 ms ± 24 | 1.05 |
| cksum | `cksum many/*` | 13.2 ms ± 2.0 | 8.97 ms ± 1.40 | 1.47 |
| cksum | `cat rand-512m.bin \| cksum` | 374 ms ± 27 | 208 ms ± 15 | 1.80 |
| md5sum | `md5sum rand-512m.bin` | 838 ms ± 46 | 829 ms ± 43 | 1.01 |
| md5sum | `md5sum many/*` | 19.4 ms ± 1.9 | 15.1 ms ± 2.0 | 1.28 |
| md5sum | `md5sum files16k/*` | 167 ms ± 16 | 38.0 ms ± 2.8 | 4.41 |
| sha1sum | `sha1sum rand-512m.bin` | 384 ms ± 64 | 387 ms ± 28 | 0.99 |
| sha224sum | `sha224sum rand-512m.bin` | 411 ms ± 23 | 420 ms ± 39 | 0.98 |
| sha256sum | `sha256sum rand-512m.bin` | 418 ms ± 33 | 417 ms ± 18 | 1.00 |
| sha256sum | `sha256sum many/*` | 20.2 ms ± 2.6 | 12.7 ms ± 2.2 | 1.59 |
| sha256sum | `sha256sum small3.txt` (-N) | 1.67 ms ± 0.21 | 1.30 ms ± 0.22 | 1.29 |
| sha256sum | `sha256sum files16k/*` | 118 ms ± 10 | 26.2 ms ± 1.6 | 4.52 |
| sha256sum | `sha256sum files16k/*` (`OMP_NUM_THREADS=1`) | 118 ms ± 12 | 107 ms ± 11 | 1.10 |
| sha384sum | `sha384sum rand-512m.bin` | 898 ms ± 99 | 832 ms ± 73 | 1.08 |
| sha512sum | `sha512sum rand-512m.bin` | 976 ms ± 125 | 876 ms ± 82 | 1.11 |
| sum | `sum rand-512m.bin` | 932 ms ± 59 | 412 ms ± 39 | 2.26 |
| sum | `sum -s rand-512m.bin` | 120 ms ± 21 | 55.1 ms ± 8.0 | 2.17 |

### 情報表示

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| arch | `arch` (-N) | 1.30 ms ± 0.19 | 1.31 ms ± 0.20 | 0.99 |
| date | `date -d "2024-01-01 12:00 +1 day"` (`TZ=Asia/Tokyo`、-N) | 1.19 ms ± 0.17 | 1.21 ms ± 0.17 | 0.98 |
| env | `env` (-N) | 1.14 ms ± 0.13 | 1.14 ms ± 0.18 | 1.00 |
| env | `env -i A=1 /usr/bin/true` (-N) | 1.91 ms ± 0.26 | 1.83 ms ± 0.19 | 1.05 |
| groups | `groups` (-N) | 1.27 ms ± 0.16 | 1.25 ms ± 0.19 | 1.02 |
| hostid | `hostid` (-N) | 1.27 ms ± 0.14 | 1.29 ms ± 0.16 | 0.99 |
| hostname | `hostname` (-N) | 1.22 ms ± 0.18 | 1.19 ms ± 0.16 | 1.02 |
| id | `id` (-N) | 1.41 ms ± 0.17 | 1.28 ms ± 0.17 | 1.10 |
| id | `id -Gn` (-N) | 1.36 ms ± 0.16 | 1.30 ms ± 0.18 | 1.04 |
| logname | `logname` (-N) | 1.20 ms ± 0.18 | 1.16 ms ± 0.17 | 1.03 |
| nproc | `nproc` (-N) | 1.31 ms ± 0.18 | 1.26 ms ± 0.15 | 1.04 |
| pinky | `pinky` (-N) | 1.18 ms ± 0.18 | 1.27 ms ± 0.16 | 0.93 |
| pinky | `pinky -l root` (-N) | 1.24 ms ± 0.17 | 1.28 ms ± 0.19 | 0.97 |
| printenv | `printenv HOME` (-N) | 1.17 ms ± 0.17 | 1.22 ms ± 0.19 | 0.96 |
| printenv | `printenv` (-N) | 1.21 ms ± 0.17 | 1.18 ms ± 0.14 | 1.03 |
| pwd | `pwd` (-N) | 1.13 ms ± 0.14 | 1.10 ms ± 0.13 | 1.03 |
| stty | `stty -F pty -a` (-N) | 1.31 ms ± 0.15 | 1.23 ms ± 0.14 | 1.06 |
| stty | `stty -F pty -g` (-N) | 1.25 ms ± 0.14 | 1.21 ms ± 0.15 | 1.03 |
| tty | `tty` (入力 `/dev/null`、-N) | 1.22 ms ± 0.77 | 1.19 ms ± 0.16 | 1.03 |
| uname | `uname -a` (-N) | 1.27 ms ± 0.17 | 1.25 ms ± 0.19 | 1.01 |
| uptime | `uptime` (-N) | 1.24 ms ± 0.17 | 1.32 ms ± 0.20 | 0.94 |
| uptime | `uptime wtmp.big` | 174 ms ± 33 | 17.7 ms ± 1.6 | 9.80 |
| users | `users` (-N) | 1.18 ms ± 0.26 | 1.20 ms ± 0.19 | 0.98 |
| users | `users wtmp.big` | 185 ms ± 24 | 18.9 ms ± 2.2 | 9.81 |
| who | `who -a` (-N) | 1.23 ms ± 0.18 | 1.27 ms ± 0.20 | 0.97 |
| who | `who wtmp.big` | 350 ms ± 41 | 97.3 ms ± 7.5 | 3.60 |
| whoami | `whoami` (-N) | 1.28 ms ± 0.21 | 1.25 ms ± 0.17 | 1.02 |

### その他

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| [ | `[ 1 -lt 2 ]` (-N) | 1.11 ms ± 0.14 | 1.11 ms ± 0.13 | 1.00 |
| basename | `basename /usr/bin/sort` (-N) | 1.17 ms ± 0.18 | 1.30 ms ± 0.22 | 0.90 |
| basename | `basename -a -s .txt $(seq -f /a/b/%g.txt 3000)` | 4.23 ms ± 0.47 | 4.07 ms ± 0.47 | 1.04 |
| chroot | `chroot / /usr/bin/true` (-N) | 2.06 ms ± 0.29 | 2.10 ms ± 0.29 | 0.98 |
| dirname | `dirname /usr/bin/sort` (-N) | 1.22 ms ± 0.16 | 1.20 ms ± 0.17 | 1.02 |
| echo | `echo hello world` (-N) | 1.16 ms ± 0.15 | 1.09 ms ± 0.14 | 1.07 |
| expr | `expr 1 + 2` (-N) | 1.26 ms ± 0.20 | 1.13 ms ± 0.12 | 1.12 |
| expr | `expr foo.tar.gz : ".*\.\(.*\)"` (-N) | 1.24 ms ± 0.16 | 1.27 ms ± 0.19 | 0.98 |
| false | `false` (-N) | 1.18 ms ± 0.19 | 1.10 ms ± 0.13 | 1.08 |
| kill | `kill -l` (-N) | 1.28 ms ± 0.20 | 1.25 ms ± 0.17 | 1.02 |
| kill | `kill -0 1` (-N) | 1.25 ms ± 0.37 | 1.23 ms ± 0.18 | 1.01 |
| nice | `nice -n 5 /usr/bin/true` (-N) | 2.20 ms ± 0.30 | 2.16 ms ± 0.28 | 1.02 |
| nohup | `nohup /usr/bin/true` (-N) | 2.21 ms ± 0.34 | 2.20 ms ± 0.27 | 1.01 |
| printf | `printf "%d %x %5.2f\n" 42 255 3.14159` (-N) | 1.07 ms ± 0.14 | 1.10 ms ± 0.13 | 0.98 |
| printf | `printf "%d\n" $(seq 100000)` | 36.0 ms ± 4.0 | 26.9 ms ± 2.7 | 1.34 |
| runcon | `runcon` (-N) | 1.37 ms ± 0.18 | 1.27 ms ± 0.14 | 1.08 |
| sleep | `sleep 0` (-N) | 1.31 ms ± 0.17 | 1.19 ms ± 0.20 | 1.10 |
| stdbuf | `stdbuf -oL /usr/bin/true` (-N) | 2.27 ms ± 0.43 | 2.23 ms ± 0.30 | 1.02 |
| test | `test -f text.txt` (-N) | 1.22 ms ± 0.16 | 1.20 ms ± 0.18 | 1.01 |
| timeout | `timeout 10 /usr/bin/true` (-N) | 2.46 ms ± 0.29 | 2.53 ms ± 0.25 | 0.97 |
| true | `true` (-N) | 1.07 ms ± 0.12 | 1.16 ms ± 0.14 | 0.92 |
| yes | `yes \| head -c 2G` (読み手は GNU の head) | 3.84 s ± 0.20 | 3.79 s ± 0.12 | 1.01 |
| yes | `yes \| head -c 2G` (読み手は fast-shell の head) | 751 ms ± 23 | 102 ms ± 9 | 7.33 |

### 集計

| 対象 | ケースの数 | 速度比の中央値 | 最小 | 最大 |
|---|---:|---:|---:|---:|
| 全体 | 236 | 1.56 | 0.85 | 76.02 |
| テキスト処理 | 94 | 3.89 | 1.02 | 76.02 |
| ファイル操作 | 65 | 1.05 | 0.85 | 68.52 |
| ハッシュ・符号化 | 27 | 1.47 | 0.98 | 6.72 |
| 情報表示 | 27 | 1.02 | 0.93 | 9.81 |
| その他 | 23 | 1.02 | 0.90 | 7.33 |
| 起動時間のケース (-N) | 67 | 1.02 | 0.90 | 1.29 |
| それ以外 | 169 | 2.49 | 0.85 | 76.02 |

コマンドの数: 108、ケースの数: 236

起動時間のケース (-N) は 67 件のうち 23 件が GNU より遅い。差 (fast-shell − GNU) の中央値は -0.02 ms (最小 -0.38 ms、最大 +0.13 ms)。

### GNU より遅いケース (速度比 < 1。起動時間のケースを除く)

丸める前の速度比で判定した (表示が 1.00 でも 1 未満のものを含む)。

| コマンド | ケース | GNU | fast-shell | 速度比 |
|---|---|---:|---:|---:|
| rm | `rm -rf w/tree` | 242 ms ± 18 | 286 ms ± 23 | 0.85 |
| touch | `touch w/files/*` | 15.3 ms ± 2.4 | 16.5 ms ± 1.6 | 0.93 |
| rmdir | `rmdir w/d/*` | 832 ms ± 68 | 874 ms ± 61 | 0.95 |
| rmdir | `rmdir w/d/*` (tmpfs) | 31.2 ms ± 4.5 | 32.6 ms ± 5.9 | 0.96 |
| dd | `dd of=w/out bs=1M < rand-256m.bin` | 91.4 ms ± 5.4 | 93.9 ms ± 6.7 | 0.97 |
| ln | `ln -t w/dst lnsrc/*` | 44.7 ms ± 4.9 | 45.7 ms ± 4.8 | 0.98 |
| sha224sum | `sha224sum rand-512m.bin` | 411 ms ± 23 | 420 ms ± 39 | 0.98 |
| dd | `dd if=rand-256m.bin bs=1M > w/out` | 93.1 ms ± 7.6 | 94.9 ms ± 5.3 | 0.98 |
| chgrp | `chgrp -R 0 tree` | 35.1 ms ± 2.8 | 35.4 ms ± 3.1 | 0.99 |
| sha1sum | `sha1sum rand-512m.bin` | 384 ms ± 64 | 387 ms ± 28 | 0.99 |
| install | `install rand-256m.bin w/out` | 78.8 ms ± 6.7 | 79.2 ms ± 4.8 | 0.99 |

## v0.1.0-alpha.3 からの変化

v0.1.0-alpha.3 の配布物と、交互に計測して比べた結果。全ケースの集計 (1 回目):

| 対象 | ケースの数 | GNU との速度比の中央値 (alpha.3 → 今回) | 幾何平均 (alpha.3 → 今回) | 時間の比 (alpha.3 / 今回) の中央値 | 同 幾何平均 |
|---|---:|---:|---:|---:|---:|
| 前回と同じケース | 210 | 1.40 → 1.42 | 2.01 → 2.02 | 1.00 | 1.01 |
| うち起動時間のケース (-N) | 67 | 1.00 → 1.00 | 1.02 → 1.02 | 1.00 | 1.00 |
| うちそれ以外 | 143 | 2.47 → 2.48 | 2.76 → 2.78 | 1.00 | 1.01 |
| 今回足したケース | 26 | 1.67 → 1.88 | 2.10 → 2.81 | 1.30 | 1.34 |
| 全体 | 236 | 1.43 → 1.52 | 2.02 → 2.09 | 1.00 | 1.04 |

ほとんどのケースの速さは変わっていない。今回足したケースは、変わったと分かっている使い方から選んだので、変化が大きい。

### 速くなったケース

時間は交互の計測の中央値 (3 回目に計測したものは 3 回目、ほかは 1 回目の値)。

| ケース | 時間 (GNU / alpha.3 / 今回) | 時間の比 (alpha.3 / 今回) | GNU との速度比 (alpha.3 → 今回) | 変更 |
|---|---:|---:|---:|---|
| `pr ja.txt` (C.UTF-8) | 612 / 580 / 77.2 ms | 7.47 (7.23〜8.05) | 1.06 → 7.93 | 0x80 以上のバイトの並びをまとめて出力する (#203) |
| `sort -V log.txt` | 1867 / 1748 / 246 ms | 7.16 (6.97〜7.59) | 1.07 → 7.59 | 共通する先頭を飛ばして比べる (#202) |
| `sort -V ver.txt` | 362 / 277 / 168 ms | 1.65 (1.55〜1.77) | 1.31 → 2.15 | 同上 |
| `ls -v verdir` | 52.1 / 44.7 / 33.6 ms | 1.32 (1.29〜1.38)・1.33 (1.27〜1.43) | 1.16 → 1.55 | 同上 |
| `wc -L text-64m.txt` (C.UTF-8) | 275 / 216 / 33.8 ms | 6.16 (5.94〜6.52) | 1.27 → 8.12 | 64 バイトずつビットマスクで数える (#203) |
| `wc -L text-64m.txt` | 914 / 190 / 32.2 ms | 5.80 (5.23〜6.07) | 4.81 → 28.40 | 同上 |
| `wc -L ja.txt` | 124 / 54.2 / 32.8 ms | 1.68 (1.41〜1.83) | 2.28 → 3.77 | 同上 |
| `cat text.txt \| tee /dev/null \| cat > /dev/null` | 461 / 45.3 / 12.8 ms | 3.52 (3.24〜3.71) | 10.17 → 35.93 | `tee` の処理の変更 (#201) とパイプの相手を短い間だけ眠らずに待つ (#204) |
| `cat text.txt \| cat > /dev/null` | 184 / 18.0 / 8.51 ms | 2.17 (2.01〜2.43) | 10.22 → 21.66 | 眠らずに待つ (#204) |
| `yes \| head -c 2G` (読み手は fast-shell の head) | 919 / 252 / 135 ms | 1.70 (1.60〜1.88)・1.86 (1.80〜2.01) | 3.65 → 6.78 | 同上 |
| `cat text.txt` | 192 / 61.6 / 43.0 ms | 1.34 (1.30〜1.40)・1.43 (1.36〜1.47) | 3.11 → 4.46 | 同上 |
| `head -n -10 text.txt` | 231 / 62.2 / 43.5 ms | 1.39 (1.32〜1.40)・1.43 (1.37〜1.48) | 3.71 → 5.31 | 同上 |
| `tee` (入力 `text.txt`) | 158 / 59.3 / 42.0 ms | 1.31 (1.25〜1.45)・1.40 (1.35〜1.45) | 2.67 → 3.77 | 同上 |
| `tail -n 1000000 text.txt` | 66.4 / 22.4 / 19.2 ms | 1.09 (0.98〜1.16)・1.19 (1.11〜1.23) | 2.96 → 3.46 | 同上 |
| `cut -d" " -f1 blanky.txt` | 337 / 337 / 109 ms | 3.10 (3.01〜3.29)・3.12 (3.01〜3.20) | 1.00 → 3.08 | 続く空行をまとめて出力する (#203) |
| `cut -f1 tsv.txt` | 473 / 135 / 101 ms | 1.31 (1.17〜1.54)・1.30 (1.24〜1.36) | 3.51 → 4.71 | 32 バイト以下の部分を固定長でコピーする (#203) |
| `cut -f2,5 tsv.txt` | 684 / 214 / 167 ms | 1.29 (1.13〜1.34)・1.39 (1.32〜1.42) | 3.19 → 4.09 | 同上 |
| `sort -m merge300/*` | 431 / 610 / 292 ms | 2.10 (2.05〜2.19) | 0.71 → 1.47 | 入力のバッファを小さくし、出力をまとめる (#202) |
| `sort -m merge16/*` | 238 / 134 / 114 ms | 1.18 (1.15〜1.19) | 1.77 → 2.08 | 同上 |
| `dd if=holes.bin of=w/out bs=1M conv=sparse` (tmpfs) | 124 / 247 / 123 ms | 2.06 (1.95〜2.13) | 0.50 → 1.01 | 0 かどうかをまとめて調べる (#204) |
| `cat rand-256m.bin \| cat > w/out` (先頭の `cat` は GNU) | 155 / 151 / 116 ms | 1.30 (1.25〜1.33) | 1.03 → 1.34 | `splice` をやめて read/write にした (#201) |
| `cat rand-256m.bin \| tee > w/out` (先頭の `cat` は GNU) | 287 / 147 / 114 ms | 1.29 (1.22〜1.33) | 1.95 → 2.52 | 同上 |

- パイプの転送 (#204) が速くなるのは、読み手が速く、別の CPU で動く場合だけ。読み手に時間がかかる `cat text.txt | wc -c`
  (読み手は GNU の `wc`) は、時間の比が 1.00 (0.91〜1.09)・1.00 (0.96〜1.05) で変わらない。
- `wc -L ja.txt` の `C.UTF-8` は 1.03 (0.99〜1.08)・1.03 (1.00〜1.14) で、差があるとは言えない。
- `sort -m merge300/*` と `dd conv=sparse` は、alpha.3 では GNU より遅かった (0.71・0.50)。

### 遅くなったケース

| ケース | 時間 (GNU / alpha.3 / 今回) | 時間の比 (alpha.3 / 今回) | GNU との速度比 (alpha.3 → 今回) | 使い方 |
|---|---:|---:|---:|---|
| `cat < rand-512m.bin > /dev/null` | 71.4 / 8.08 / 70.3 ms | 0.12 (0.11〜0.12)・0.11 (0.11〜0.12) | 8.83 → 1.02 | 通常ファイルから `/dev/null` |
| `tee < rand-512m.bin > /dev/null` | 86.5 / 8.21 / 70.6 ms | 0.12 (0.12〜0.13)・0.12 (0.11〜0.12) | 10.52 → 1.22 | 同上 |
| `dd bs=1M < rand-512m.bin \| cat > /dev/null` (読み手は GNU の cat) | 473 / 84.5 / 369 ms | 0.22 (0.22〜0.24)・0.23 (0.22〜0.24) | 5.60 → 1.28 | `dd` の標準入力 |
| `dd of=w/out bs=1M < rand-256m.bin` | 94.6 / 79.5 / 93.9 ms | 0.85 (0.80〜0.86)・0.84 (0.81〜0.86) | 1.19 → 1.01 | 通常ファイル同士 |
| `dd if=rand-256m.bin bs=1M > w/out` | 96.9 / 80.2 / 95.4 ms | 0.84 (0.76〜0.92)・0.85 (0.82〜0.88) | 1.21 → 1.02 | 同上 |
| `tail -c +1 rand-256m.bin > w/out` | 153 / 79.3 / 92.2 ms | 0.82 (0.72〜0.91)・0.85 (0.82〜0.89) | 1.93 → 1.66 | 同上 |
| `split -n 1/1 rand-256m.bin > w/out` | 91.4 / 78.6 / 90.3 ms | 0.89 (0.86〜0.97)・0.86 (0.84〜0.89) | 1.16 → 1.01 | 同上 |
| `head -c 256M rand-512m.bin > w/out` | 152 / 79.3 / 90.3 ms | 0.86 (0.81〜0.92)・0.87 (0.83〜0.91) | 1.92 → 1.68 | 同上 |
| `tee < rand-256m.bin > w/out` | 125 / 78.8 / 90.2 ms | 0.87 (0.82〜0.88)・0.88 (0.85〜0.89) | 1.59 → 1.39 | 同上 |

- **理由**: 標準入出力の通常ファイルの位置 (オフセット) は、他のプロセスと共有していることがある。alpha.3 までは、この場合にも
  位置をロックしないカーネル内コピー (`copy_file_range`・`sendfile`・`splice`) を使っていたので、同じファイルに同時に書いたデータが消えたり、
  同じ範囲を重ねて読んだりすることがあった (終了コードは 0 で、エラーも出ない)。#201 でこれを直し、データが欠けうる場合は GNU と同じ
  read/write にした (ルートの README の「カーネル内コピーと位置の共有」を参照)。
- 計測した範囲で遅くなったのは、標準入力か標準出力に通常ファイルをリダイレクトした場合だけ。`cat f`・`dd if=f of=t`・`tee t` のように名前で指定した
  ファイルどうし、名前で指定したファイルからパイプへの出力は変わらない (または速くなった)。`cat < f | ...`・`tee < f | ...` も、パイプへの
  `splice` のまま。
- 遅くなっても、GNU と同程度か速い (3 回目の計測の速度比は 1.01〜1.68)。

### 確かめ直して差が無かったケース

1 回目の計測で今回のほうが遅く出たケース (`uniq`・`uniq -c`・`wc` (C.UTF-8)・`cut -c5`・`numfmt`・`seq` の小数・`base64`・`ls`・`ls -l`・`dir`・`tee w/o1`・
`fmt`・`pr`・`rmdir`・`chcon`・`chown`・`chgrp`・`ln`) は、2・3 回目 (41 回ずつ) の計測ではどれも 0.95〜1.07 で、同じ実行ファイルの複製どうしの差 (0.95〜1.04)
と区別できなかった。#201 の理由で説明できないまま遅くなったケースは見つかっていない。`sha512sum` (0.95) と
`cksum many/*` (0.96) は測り直していないが、1 回目の区間が 1 をまたぐ。起動時間のケース (67 件) の時間の比は 0.98〜1.02。

## 前回の表との比較

前回と同じ 210 ケースの、hyperfine の速度比の比較。

| 対象 | ケースの数 | 中央値 (前回 → 今回) | 幾何平均 (前回 → 今回) | 1 未満のケース (前回 → 今回) |
|---|---:|---:|---:|---:|
| 全体 | 210 | 1.50 → 1.47 | 2.12 → 2.09 | 43 → 32 |
| 起動時間のケース (-N) | 67 | 1.01 → 1.02 | 1.02 → 1.02 | 29 → 23 |
| それ以外 | 143 | 2.63 → 2.59 | 2.99 → 2.92 | 14 → 9 |

中央値の僅かな低下は、fast-shell が遅くなったためではない。同じ日に交互に計測した alpha.3 との比較 (上の節) では、同じ 210 ケースの
中央値は 1.40 → 1.42 で下がっていない。今回は機械の調子が前回より良く、GNU・fast-shell とも時間が約 2 割短い (起動時間のケースを除く中央値)。ケースごとの
速度比が 1 割以上下がったものは 37 件あるが (`wc text.txt` 99.67 → 76.02、`cat text.txt | wc` 57.21 → 37.57、`tr a-z A-Z` 3.50 → 2.59 など)、alpha.3 との交互の計測で
遅くなったものは、その中に無い。Rust の版も前回 (1.97.0) と違うが、
同じソースを両方の版でビルドして 13 ケースを 31 回ずつ交互に計測した時間の比 (1.97.0 / 1.101.0) は 0.97〜1.06 と、
`wc text.txt` の 0.90 (0.80〜1.01) で、はっきりした差は無かった。前回と今回の速度比の差は、主に計測した日の違いとして見るのがよい。

## v0.1.0-alpha.2 より遅いケース

前回「alpha.2 より遅い」としたケースと、#201 で遅くなったケースを、alpha.2 の配布物と交互に計測した (3 回目)。

| ケース | 時間の比 (alpha.2 / 今回) | 交互: GNU との速度比 | 判断 |
|---|---:|---:|---|
| `yes \| head -c 2G` | 0.84 (0.80〜0.90) | 6.78 | 遅い (パイプの容量 (#186)。alpha.3 より縮まった) |
| `expand tsv.txt` | 0.91 (0.85〜0.94) | 3.80 | 数 % 〜 1 割遅い (alpha.3 と同じ速さ。原因は切り分けていない) |
| `cat < rand-512m.bin > /dev/null` | 0.11 (0.11〜0.12) | 1.02 | 遅い (#201) |
| `tee < rand-512m.bin > /dev/null` | 0.12 (0.12〜0.12) | 1.22 | 遅い (#201) |
| `dd bs=1M < rand-512m.bin \| cat > /dev/null` | 0.24 (0.23〜0.24) | 1.28 | 遅い (#201) |
| `dd of=w/out bs=1M < rand-256m.bin` | 0.85 (0.82〜0.87) | 1.01 | 遅い (#201) |
| `dd if=rand-256m.bin bs=1M > w/out` | 0.88 (0.86〜0.91) | 1.02 | 遅い (#201) |
| `tail -c +1 rand-256m.bin > w/out` | 0.86 (0.84〜0.89) | 1.66 | 遅い (#201) |
| `split -n 1/1 rand-256m.bin > w/out` | 0.87 (0.83〜0.88) | 1.01 | 遅い (#201) |
| `head -c 256M rand-512m.bin > w/out` | 0.88 (0.86〜0.89) | 1.68 | 遅い (#201) |
| `tee < rand-256m.bin > w/out` | 0.86 (0.83〜0.89) | 1.39 | 遅い (#201) |

- 前回「遅い」としたうち、次は alpha.2 と同じ速さに戻ったか、差が無かった: `tee < text.txt` 1.01 (0.99〜1.04)・`head -n -10 text.txt` 1.01 (0.99〜1.04)・`cat text.txt` 0.98 (0.95〜1.01)・`tail -n 1000000 text.txt` 1.03 (1.00〜1.05)・`dircolors -b big_ext.txt` 1.01 (0.96〜1.03)・`cut -c1-2 short.txt` 1.09 (0.95〜1.16)・`cut -c5 tsv.txt` 1.00 (0.95〜1.07)。
- alpha.2 と比べたのは 3 回目の 36 件だけなので、これ以外に alpha.2 より遅いケースが無いとは言えない。alpha.2 の配布物は Rust 1.100.1 でビルドされている。

## GNU より遅いケースの確かめ直し

起動時間のケースを除くと、hyperfine の表で速度比が 1 未満だったのは 11 件。これと、1 回目の交互の計測で GNU より遅く出たケース・前回
「GNU より数 % 遅い可能性がある」とした `ln -s` (ext4) を、41 回ずつ計測し直した (3 回目)。

| ケース | hyperfine | 交互: 1 回目 (中央値の比) | 交互: 3 回目 (組ごとの比) |
|---|---:|---:|---:|
| `rm -rf w/tree` | 0.85 | 1.02 | 0.99 (0.95〜1.03) |
| `touch w/files/*` | 0.93 | 0.96 | 1.00 (0.97〜1.06) |
| `rmdir w/d/*` | 0.95 | 0.94 | 0.98 (0.94〜1.02) |
| `rmdir w/d/*` (tmpfs) | 0.96 | 0.95 | 1.02 (0.93〜1.11) |
| `dd of=w/out bs=1M < rand-256m.bin` | 0.97 | 1.05 | 0.99 (0.98〜1.07) |
| `ln -t w/dst lnsrc/*` | 0.98 | 1.04 | 1.00 (0.91〜1.06) |
| `sha224sum rand-512m.bin` | 0.98 | 1.00 | 1.00 (0.97〜1.03) |
| `dd if=rand-256m.bin bs=1M > w/out` | 0.98 | 1.02 | 1.03 (1.00〜1.07) |
| `chgrp -R 0 tree` | 0.99 | 1.01 | 1.05 (0.98〜1.14) |
| `sha1sum rand-512m.bin` | 0.99 | 1.01 | 0.98 (0.96〜1.01) |
| `install rand-256m.bin w/out` | 0.99 | 1.02 | 1.01 (0.99〜1.05) |
| `split -n l/10 text.txt w/x` | 1.03 | 0.98 | 1.04 (1.01〜1.06) |
| `mv -t w/dst w/files/*` | 1.03 | 0.99 | 1.03 (0.94〜1.12) |
| `ln -s -t w/dst lnsrc/*` | 1.01 | 1.00 | 1.04 (0.98〜1.08) |
| `ln -s -t w/dst lnsrc/*` (tmpfs) | 1.04 | 0.96 | 1.00 (0.95〜1.03) |
| `chmod -R u+w tree` | 1.00 | 0.97 | 1.00 (0.95〜1.05) |
| `chcon -R u:r:t:s0 ctree` | 1.00 | 0.93 | 1.06 (1.01〜1.14) |
| `du -s tree` | 1.06 | 0.93 | 1.01 (0.96〜1.07) |
| `sha256sum rand-512m.bin` | 1.00 | 0.97 | 1.01 (0.97〜1.03) |
| `cat < rand-512m.bin > /dev/null` | 1.02 | 0.95 | 1.01 (0.97〜1.03) |

- どのケースも、3 回目の計測では GNU と同程度 (0.98〜1.06) で、GNU より遅いと言えるものは無かった。
- `rm -rf w/tree` (ext4) の 0.85 は、計測の順序の影響とみられる (「まとめ」の「ディスク (ext4) の上で大量に作る・消すケースの注意」を参照)。
- この表のケースのほかに、`wc -L` のタブだけの入力、`cut -s -d: -f2` の区切りの無い短い行と空行が交互に続く入力 (GNU の 0.8 倍)、`cut -c1,3,5-8` のように
  複数の範囲を選ぶ短い行 (0.76 倍) は、GNU より遅いことが分かっている (#203 の開発のときの計測。`bench/` のケースには含まれない)。

## まとめ

- **全体**: 108 コマンド・236 ケースで、速度比の中央値は 1.56。起動時間のケース (67 件) を除くと 2.49。カテゴリ別では、
  テキスト処理 3.89、ハッシュ・符号化 1.47、ファイル操作 1.05、情報表示 1.02、その他 1.02 (情報表示・その他は
  ほとんどが起動時間のケース)。テキスト処理に 1 未満のケースは無い。
  前回と同じ 210 ケースでは 1.47 (起動時間のケースを除くと 2.59)。
- **大きく速いもの**:
  - `wc` の既定 (`LC_ALL=C` 76 倍、`C.UTF-8` 17 倍、パイプの入力 38 倍): 単語数を SIMD で数える。GNU 9.4 は `LC_ALL=C` で
    文字ごとに `btowc` を呼ぶため、`C.UTF-8` より遅い。英文の `wc -L` は 30 倍 (`C.UTF-8` 7.1 倍)。
  - `dd if=... of=/dev/null` (14〜69 倍): `sendfile` で送り、データをユーザー空間に読まない。
  - `cat` (16 倍)・`tee` (16 倍): `splice` でカーネルの中でパイプに書く。読み手の時間がほとんどかからない hyperfine の
    パイプへの値で、`cat text.txt | wc -c` では 3.11 倍。`cat | cat`・`cat | tee | cat` を fast-shell どうしでつなぐと 22〜51 倍。
  - `seq` の小数 39 倍、`od` 17〜28 倍、`head -n -10` 20 倍、`sort -g` の小数 18 倍、`tr -d` 12 倍、`sort -V` のログ 8.9 倍、
    複数のキーの `sort` 8.5 倍、`pr` の日本語 7.3 倍。
- **v0.1.0-alpha.3 からの変化**: 日本語の `pr`・`sort -V`・`wc -L`・空行の多い `cut`・多数のファイルの `sort -m`・`dd conv=sparse`・パイプの転送が
  速くなった。標準入出力に通常ファイルをリダイレクトした `cat`・`tee`・`dd`・`head`・`tail`・`split` は、データが欠ける不具合を直すために
  遅くなり、速さは GNU と同程度〜約 1.7 倍になった (「v0.1.0-alpha.3 からの変化」を参照)。
- **並列の計算と CPU 時間**: `sort` と、合計 8 MiB 以上の複数のファイルの `sha256sum`・`md5sum`・`b2sum` などは、複数の
  CPU で並列に計算する。経過時間は短くなるが、CPU 時間の合計は 1 スレッドの場合より増える。同時に動く他の処理があれば、
  経過時間の差は表より小さくなる。
  - 並列の場合と 1 スレッドの場合 (`OMP_NUM_THREADS=1`、`sort` は `--parallel=1`) を、出力を `/dev/null` にして無作為な順に
    15 回ずつ計測した値 (経過時間は中央値、CPU 時間はユーザーとシステムの合計の平均。`bench/` に無い一時的なスクリプトで計測した):

    | ケース | 経過時間 (並列 / 1 スレッド) | CPU 時間 (並列 / 1 スレッド) |
    |---|---:|---:|
    | `sha256sum files16k/*` | 26 / 66 ms | 82 / 64 ms |
    | `md5sum files16k/*` | 39 / 120 ms | 133 / 119 ms |
    | `sort sort.txt` | 205 / 374 ms | 549 / 379 ms |
    | `sort log.txt` | 112 / 199 ms | 267 / 203 ms |

    ハッシュの小さいファイルでの増え方は条件で変わる (cksum の README を参照)。
  - GNU のハッシュのコマンドは 1 スレッドで計算するので、並列の分は 1 スレッドどうしの速さの差ではない
    (`sha256sum files16k/*` は `OMP_NUM_THREADS=1` では 1.10 倍)。GNU の `sort` は並列に計算する。
- **起動時間**: 差 (fast-shell − GNU) の中央値は -0.02 ms (最小 -0.38 ms、最大 +0.13 ms) で、GNU と同程度。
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
export BENCH_DATA=/path/to/data        # リポジトリの外。約 4.1 GiB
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
