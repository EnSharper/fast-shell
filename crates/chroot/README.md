# chroot

ルートディレクトリを NEWROOT に変えてコマンドを実行する。GNU coreutils 9.4 の `chroot` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--userspec=USER:GROUP` | 実行するユーザーとグループ (名前か数字の ID) |
| `--groups=G_LIST` | 補助グループ (`g1,g2,..,gN`。名前か数字の ID) |
| `--skip-chdir` | `/` に chdir しない (NEWROOT が元の `/` の場合だけ指定できる) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- GNU と同じく長いオプションだけを (`getopt_long` の `"+"` で) 解釈し、最初のオペランドで解析を止める
  (`chroot / ls --help` は ls のヘルプ)。省略形 (`--user=`・`--skip`) も受け付ける。
- NEWROOT が無ければ `missing operand` と `Try ...`。COMMAND が無ければ `"$SHELL" -i`
  (`SHELL` が無ければ `/bin/sh -i`) を実行する。

## 動作

GNU の `chroot.c` と同じ順に処理する。

1. NEWROOT が元の `/` と同じか (`realpath` の結果が `/` か) を調べる。違うのに `--skip-chdir` があれば
   `option --skip-chdir only permitted if NEWROOT is old '/'` と `Try ...` で終了する。bind mount した別の場所は
   `/` とみなさない。
2. NEWROOT が元の `/` でなければ、chroot の**前に**ユーザーとグループを引いておく (chroot の中に無い NSS の
   モジュールを読み込むため。ここでの失敗は無視する)。
3. `chroot (NEWROOT)` し、`--skip-chdir` が無ければ `chdir ("/")`。元の `/` への chroot も行う (root でなければ
   `Operation not permitted` で失敗する)。
4. chroot の**中で**ユーザーとグループを引き直す。
   - `--userspec` は gnulib の `parse_user_spec_warn` と同じ解釈 (末尾の `:` は除いてから解釈するので、`USER:` は
     `USER` と同じ。`:` が無く全体を解釈できなければ `.` を区切りとして解釈し直し、`warning: '.' should be ':'` を
     表示して続ける)。解釈できなければ `invalid user`・`invalid group`・`invalid spec` で終了する。
   - グループの指定が無ければ、UID の `passwd` の項目のログイングループを使う。引けなければ
     `no group specified for unknown uid: N` で終了する。手順 2 でグループを引けていれば、それを使う。
   - `--groups` の各要素は、数字なら数字の ID (同じ名前のグループがあればそちらを優先。`+` で始まれば名前を
     引かない)、それ以外は名前として引く。空の要素は飛ばす。手順 2 で引けていなければ、引けない要素を
     すべて `invalid group 'X'` と表示して終了する (1 つも無ければ `invalid group list 'X'`)。手順 2 で引けていれば、
     黙って手順 2 の結果を使う。
   - `--groups` が無く、ユーザーの名前が分かれば、補助グループを chroot の中で `getgrouplist` で引く (引けなければ
     手順 2 の結果)。ユーザーの名前は chroot の中の `getpwuid` で引き直し、中で引けなければ手順 2 (chroot の前) で
     引いた名前を持ち越して使う (UID が chroot の外の passwd にだけある場合。GNU との差異を参照)。
5. `--userspec` で UID を指定したか `--groups` を指定したら `setgroups` (空の `--groups=` なら補助グループを空にする)、
   続けて `setgid`・`setuid` の順に変え、`execvp` でコマンドに置き換わる。
- 終了コード: chroot 自体のエラーは 125、COMMAND を実行できなければ 126、見つからなければ 127、それ以外は COMMAND の
  終了コード。
- NEWROOT の名前は常に引用符で囲む (`quoteaf`)。COMMAND の名前は `quote` (UTF-8 のロケールでは ‘…’)。
- `--help`・`--version` の書き込みに失敗したら `chroot: write error: ...` で 125。標準エラーへの書き込みに失敗して
  いたら、終了コードを 125 にする (GNU の `close_stdout`。ただし警告の後に COMMAND を実行した場合は COMMAND の終了コード)。
- 起動時に閉じていた標準入出力 (`<&-` 等) は、GNU と同じく閉じたまま COMMAND に渡す。

## 高速化の方法

実行時間はほぼ起動時間なので、起動処理を減らしている。

- `#![no_main]` で Rust の標準の起動処理を省く (詳細は [true の README](../true/README.md) を参照)。
  標準の起動処理は SIGPIPE を無視に変え、それが `exec` したコマンドに引き継がれてしまう点でも、
  省く必要がある (`--help` 等を出力するときだけ SIGPIPE を無視する)。
- 子プロセスを作らずに `execvp` で COMMAND に置き換わる。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。root で実行。
`ROOT` は `/usr/bin/true` 等と必要なライブラリだけを置いた /tmp の最小の環境)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `chroot / /usr/bin/true` | 2.1 ms ± 1.2 | 2.7 ms ± 1.4 |
| `chroot --userspec=nobody --groups=nogroup,sudo / /usr/bin/true` | 2.6 ms ± 1.4 | 2.1 ms ± 0.7 |
| `chroot --userspec=inuser ROOT /bin/true` | 1.8 ms ± 0.2 | 2.0 ms ± 0.3 |
| `chroot --help` | 1.0 ms ± 0.1 | 1.0 ms ± 0.2 |

差はばらつきの範囲内 (`nohup`・`nice` と同じく、`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均では 0.2 ms ほど遅い)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows**: chroot に当たる機能が無いため対応しない (GNU にも Windows 版は無い)。引数の解析と検査
  (`--help`・`--version`・`missing operand`・不正なオプション) は他のプラットフォームと同じく行い、NEWROOT を
  指定すると `chroot: cannot change root directory to 'NEWROOT': Function not implemented` で終了コード 125。
  NEWROOT が元の `/` かは判定できないため、`--skip-chdir` は常に `option --skip-chdir only permitted if NEWROOT is old '/'`
  になる。
- **chroot の外にだけあるユーザーの補助グループ**: UID が chroot の外の passwd にだけあり、`--groups` が無い場合、
  fast-shell は chroot の前に引いたユーザー名で、chroot の中の補助グループを `getgrouplist` で引く。GNU 9.4 は
  chroot の前に引いた名前を `getpwuid` の静的な領域を指したまま持ち、chroot の中での `getpwuid` の失敗で
  nss_files がその領域を上書きするため、別のユーザー (中の passwd の最後の行など) の補助グループになることがある
  (例: `--userspec=65534 ROOT id` で GNU は `groups=65534,5000(zgrp)`、fast-shell は `groups=65534,3002(extra2)`)。
  GNU 側の不具合なので再現しない。
- **SIGPIPE**: `--help` 等の出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: GNU のメッセージは `argv[0]` をそのまま表示する。本実装は常に `chroot` と表示する。
