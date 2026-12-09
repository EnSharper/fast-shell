# id

ユーザーとグループの情報 (実 ID・実効 ID・補助グループ) を表示する。GNU coreutils 9.4 の `id` と互換。

GNU と同じく、グループの一覧の表示 (GNU の `group-list.c`) を [groups](../groups/README.md) と共有する
(このクレートのライブラリの `id::run_groups` を groups のクレートが呼ぶ)。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-a` | 無視する (他の実装との互換のため) |
| `-Z`, `--context` | セキュリティコンテキストだけを表示する (SELinux が有効な Linux だけ) |
| `-g`, `--group` | 実効グループ ID だけを表示する |
| `-G`, `--groups` | すべてのグループ ID を表示する |
| `-n`, `--name` | `-u`・`-g`・`-G` で数字の代わりに名前を表示する |
| `-r`, `--real` | `-u`・`-g` で実効 ID の代わりに実 ID を表示する |
| `-u`, `--user` | 実効ユーザー ID だけを表示する |
| `-z`, `--zero` | 区切りを空白・改行ではなく NUL にする (既定の形式では使えない) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- 既定の形式は `uid=N(名前) gid=N(名前) [euid=N(名前)] [egid=N(名前)] groups=N(名前),...`。
  `euid=`・`egid=` は実 ID と実効 ID が違う場合 (setuid・setgid のプログラム等) だけ表示する。名前を
  引けない ID は数字だけを表示する。SELinux が有効で、ユーザーを指定せず `POSIXLY_CORRECT` も無ければ
  ` context=...` を付ける。
- `-G` は実 GID、(違えば) 実効 GID、補助グループの順で、実 GID・実効 GID と同じものを除いて表示する。
  ユーザーを指定しなければ補助グループは `getgroups` (実効 GID を先頭に置き、gnulib の `mgetgroups` と
  同じく先頭と同じもの・隣り合う重複を除く)、指定したら `getgrouplist` で調べる (重複は除かない)。
- ユーザーは複数指定できる。名前で引けなければ 10 進数の UID として引く (先頭の空白と `+` を許す。
  `+` で始まれば名前としては引かない)。見つからなければ `id: 'X': no such user` を表示して次に進み、
  終了コード 1。数字が `unsigned long` の幅であふれたら (64 ビットの Linux では `18446744073709551616`
  以上) `strerror (ERANGE)` (glibc では `: Numerical result out of range`、macOS では `: Result too large`) を付ける。空の指定 (`id ''`) は GNU と同じく直前の `errno` を
  付ける (最初は `: No such file or directory`、あふれた指定の後は同じ `ERANGE` の文言)。
- `-n` で名前を引けなければ `cannot find name for user ID N`・`cannot find name for group ID N` を表示して
  数字を出力し、終了コード 1。
- `-z -G` で複数のユーザーを指定したら、各ユーザーの記録を NUL 2 つで終える。
- オプションの組み合わせのエラー (GNU と同じ順に調べる。終了コード 1): `cannot print security context when
  user specified`、`cannot print "only" of more than one choice`、`cannot print only names or real IDs in
  default format`、`option --zero not permitted in default format`。
- SELinux が無効なシステムで `-Z` を指定すると、その時点で `--context (-Z) works only on an
  SELinux-enabled kernel` (終了コード 1)。
- 書き込みに失敗したら `id: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。エラーメッセージの
  表示の前の書き出しで失敗していた場合は、GNU の `close_stdout` と同じく理由を付けない。
- エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。`POSIXLY_CORRECT` なら最初のオペランド以降は
  すべてユーザーとして扱う。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- GNU は SELinux の判定のため `libselinux` (と `libpcre2-8`) を読み込む。fast-shell は libselinux の
  `is_selinux_enabled` と同じ判定 (下の「GNU との差異」) だけを自前で行い、コンテキストは
  `/proc/thread-self/attr/current` から読む (v0.1.0-alpha.2 までは代わりに Rust の `libgcc_s` を読み込んでいた。
  現在は `libgcc_s` も読み込まないので、読み込む共有ライブラリは GNU より 2 つ少ない。true の README を参照)。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `id` | 2.87 ms ± 2.11 (最小 0.99) | 2.93 ms ± 2.14 (最小 0.98) |
| `id -Gn` | 2.13 ms ± 1.87 (最小 0.89) | 1.64 ms ± 1.23 (最小 0.94) |
| `id -Gn ubuntu` (補助グループ 9 個) | 1.96 ms ± 2.02 (最小 0.94) | 1.76 ms ± 1.41 (最小 1.00) |
| `id -u` | 1.16 ms ± 0.19 (最小 0.93) | 1.21 ms ± 0.27 (最小 0.91) |

差はばらつきの範囲内 (他の作業と並行して計測したため、ばらつきが大きい)。時間の大半は動的リンクと
NSS の読み込みで、処理そのものは GNU と同じ回数の検索になる。

## GNU との差異

- **`getpwnam_r` 等**: GNU は `getpwnam`・`getpwuid`・`getgrgid` を使う。結果は同じ (エラー番号は戻り値で
  受け取る)。名前で指定したユーザーは 1 回だけ引く (GNU は `parse_user_spec` と `id.c` で 2 回引く)。
- **SELinux**: libselinux を使わない。libselinux 3.5 の `is_selinux_enabled` と同じく、`/sys/fs/selinux`
  か `/selinux` のうち最初に見つかった selinuxfs (`statfs` の `f_type`。どちらでもなければ、`/proc/filesystems`
  に selinuxfs があるときだけ `/proc/mounts` から探す) が、読み取り専用 (`statvfs` の `ST_RDONLY`) でなく、
  `/etc/selinux/config` があるときだけ有効とする (`fsh_common::selinux::is_selinux_enabled`)。コンテキストは
  `/proc/thread-self/attr/current` (無ければ `/proc/self/attr/current`) を読み、libselinux の
  `getcon` と違って mcstrans (`setrans.conf`) による MLS/MCS の表記の変換はしない。SMACK には対応しない
  (Ubuntu などの GNU と同じく `-Z` のメッセージは SELinux だけを挙げる)。SELinux が有効なシステムでは
  確かめていない。
- **空のユーザーの指定**: GNU は直前の `errno` を付ける。最初の指定では libselinux の初期化が残した
  `errno` (SELinux が無効な Linux では最後の `access ("/etc/selinux/config")` の `ENOENT`) になる。
  fast-shell は、それまでの指定がすべて空なら、Linux で SELinux が無効と判定したとき (上の判定と同じ)
  `ENOENT`、それ以外は付けない。前の指定の後は、その指定が残した `errno` (数字のあふれの `ERANGE`
  など。それ以外は 0) を付ける。GNU で観察した結果に合わせた近似で、翻訳のカタログがあるロケール
  (`LANG=ja_JP.UTF-8` 等。カタログの読み込みでも `errno` が変わり得る) では確かめていない。
- **macOS**: `getgrouplist` (`int` の配列を取る) と `getgroups` を使う。挙動は GNU を macOS でビルドした
  場合と同じ (確かめたのはビルドだけ)。
- **Windows**: POSIX のユーザー ID・グループ ID が無いため、プロセスのアクセストークンで近似する。
  - UID はトークンのユーザーの SID の RID (最後のサブオーソリティ)、GID はプライマリグループの RID、
    補助グループはトークンのグループ (ログオン SID を除く) の RID。実 ID と実効 ID は常に同じ。
  - 名前は `LookupAccountSidW` の名前 (ドメインは付けない)。名前を引けるのはトークンに含まれる SID だけ。
    RID はドメインをまたいで重なることがあり (`Everyone` (S-1-1-0) と他の `...-0` 等)、その場合は
    最初に見つかったものの名前になる。
  - ユーザーの指定は、実行中のユーザーの名前 (ASCII の大文字と小文字を区別しない) とその UID だけを
    受け付ける。それ以外は `no such user`。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず静かに終了する (終了コードは他の
  エラーの有無による)。
- **出力のバッファ**: 出力はエラーメッセージの表示の前と終了時にだけ書き出す (GNU は 4 KiB ごとにも
  書き出す)。標準出力と標準エラーが同じファイルで、出力が 4 KiB を超える場合だけ順序が変わり得る。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `id:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`id (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
