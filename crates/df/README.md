# df

ファイルシステムの容量・使用量・空きを表示する。GNU coreutils 9.4 の `df` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| (なし) | マウントされたすべてのファイルシステム (ダミー・重複・容量 0 を除く) |
| `FILE...` | 各ファイルを含むファイルシステム (装置ファイルならそれをマウントしたファイルシステム) |
| `-a`, `--all` | ダミー・重複・アクセスできないファイルシステムも表示する |
| `-B`, `--block-size=SIZE` | 表示の単位 (`1K`・`M`・`KB`・`KiB`・`'1` 等。gnulib の `human_options`) |
| `-h`, `--human-readable` / `-H`, `--si` | 1024 / 1000 の累乗の単位を自動で選ぶ |
| `-i`, `--inodes` | i ノードの情報を表示する |
| `-k` | `--block-size=1K` と同じ (隠しオプションの `-m` は `1M`) |
| `-l`, `--local` | リモートのファイルシステムを除く |
| `--no-sync` / `--sync` | 使用量を調べる前に `sync ()` するか (既定はしない) |
| `--output[=FIELD_LIST]` | 列を指定する (`source`・`fstype`・`itotal`・`iused`・`iavail`・`ipcent`・`size`・`used`・`avail`・`pcent`・`file`・`target`) |
| `-P`, `--portability` | POSIX の形式 |
| `--total` | 合計の行を加える |
| `-t`, `--type=TYPE` (`-F`) / `-x`, `--exclude-type=TYPE` | 型で絞り込む・除く |
| `-T`, `--print-type` | 型の列を加える |
| `-v` | 無視する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

GNU の df.c と gnulib の `mountlist.c`・`human.c`・`fsusage.c`・`find-mount-point.c`・`mbsalign.c` の
処理を同じ順で再現している。

- **マウントの一覧**: Linux は `/proc/self/mountinfo` (開けなければ `/etc/mtab` を `getmntent` と同じ規則で
  読む)。`\040` 等の 8 進数のエスケープを戻し、装置番号 (`major:minor`) も読む。ダミー (`autofs`・`proc`・
  `sysfs`・`devpts`・bind でない `none` 等) とリモート (`:` を含む・`//` で始まる `cifs`・`afs` 等) の判定は
  gnulib の `ME_DUMMY`・`ME_REMOTE` と同じ。一覧が空・読めなければ
  `cannot read table of mounted file systems` (ファイルの引数があり `-a`・`-l`・`-t`・`-x` が無ければ
  `Warning: ` を付けて続ける)。
- **重複の除去** (`filter_mount_list`): マウント先を `stat` した装置番号ごとに 1 つ残す。`/` を含む装置名
  (実際の装置) を優先し、次にマウント先の短いもの (bind mount では `mntroot` の短いもの)、同じマウント先に
  別の装置が重ねてマウントされていれば後のものを残す。場所の異なるリモートの項目は (`--total` でなければ)
  残す。`-a` では除かず、上にマウントされて隠れたディレクトリの値を `-` にする。
- **引数のファイル**: マウントの一覧を読む前に開いて `fstat` する (自動マウントを起こすため。開けなければ
  `stat`)。正規化したパスに最も長く一致するマウント先を探し、その `stat` の装置番号が一致しなければ
  装置番号で探す (見つからなければ親ディレクトリをたどってマウント先を探す)。装置ファイルなら、正規化した
  装置名が一致するマウント (短いマウント先を優先。別の装置に覆われていれば
  `cannot access 'DEV': over-mounted by another device`) を表示する。
- **値**: 使用量は `statvfs64` (32 ビットの glibc でも 64 ビットの値)。不明な値 (全ビットが 1) は `-`、
  負の空き (`f_bavail` の最上位ビット) は `-` 付きで表示する。使用率は `used / (used + avail)` の切り上げ
  (計算できなければ `-`)。単位の変換は `human_readable` と同じで (`fsh_common::human`)、割り切れない場合は x86 の
  `long double` (80 ビット) で計算する (`fsh_common::f80`)。`1K-blocks` 等の見出しも GNU と同じく
  1000 と 1024 のうち割り切れる方の基数を選ぶ。
- **ブロックサイズ**: `-B`・`-h`・`-H`・`-k` の最後の指定、無ければ `-P` なら 1024
  (`POSIXLY_CORRECT` があれば 512)、無ければ `DF_BLOCK_SIZE`・`BLOCK_SIZE`・`BLOCKSIZE` の順。
  環境変数の値の誤りは無視する (不正な接尾辞の前までの値を使う。例えば `DF_BLOCK_SIZE=10X` は 10)。
- **表**: 列の幅は各セルの表示幅 (`mbswidth`。`fsh_common::width`) の最大。名前は左寄せ、数値は右寄せで、最後の列は右を
  埋めない。制御文字は `?` にする (端末への出力では UTF-8 として不正なバイトと表示できない文字も)。
  UTF-8 ロケールでは表示できない文字を U+FFFD にして幅で切り詰め、不正な UTF-8 を含むセルは揃えずに
  そのまま出す (gnulib の `ambsalign` が失敗した場合と同じ)。
- **誤り**: `option --output: field 'X' unknown`・`used more than once`・
  `options -i and --output are mutually exclusive` (-P・-T も)・`invalid -B argument 'X'` 等 (`xstrtol_fatal`)・
  `file system type 'X' both selected and excluded`・`no file systems processed`・`FILE: No such file or directory`
  を GNU と同じ文面・終了コードで出す。

## 高速化の方法

処理はマウントの一覧の読み込みと、マウントごとの `stat`・`statvfs` だけで、GNU と同じ回数のシステムコールを
呼ぶ。起動処理を減らすため `#![no_main]` で C の `main` を直接定義する (true の README を参照)。
GNU より減らした処理は次のとおり。

- `/proc/self/mountinfo` を 16 KiB 単位でまとめて読む (`read_to_end` の大きさの推定の `statx`・`lseek` と、
  小さな読み込みの繰り返しを避ける)。
- 装置ファイルの引数では、GNU はマウントの項目ごとに装置名を `realpath` で正規化し直す (同じマウント先の
  項目があるとさらに繰り返す) が、結果を覚えて 1 つの名前につき 1 回にする。
- 装置番号の表は `BTreeMap` (乱数の種を取る `getrandom` を呼ばない)。

callgrind で数えた命令数は `df` で GNU の 650K に対して 560K、`df /dev/vdc` で 543K に対して 494K。

### 計測結果

hyperfine (`-N`、1500 回) による比較 (Linux x86-64、4 コアの VM。マウントは 26 個。他の作業と並行して
計測したため、ばらつきが大きい)。GNU は Ubuntu の `/usr/bin/df` (9.4。squashfs・devtmpfs をダミーとして
扱うパッチ付きで、表示する行が少ない) と、パッチの無い 9.4 をこの環境でビルドしたもの。

| コマンド | GNU (Ubuntu) 平均 / 中央値 | GNU (9.4) 平均 / 中央値 | fast-shell 平均 / 中央値 |
|---|---|---|---|
| `df` | 1.16 ms / 1.11 ms | 1.26 ms / 1.24 ms | 1.37 ms / 1.31 ms |
| `df -h` | 1.24 ms / 1.12 ms | 1.25 ms / 1.23 ms | 1.40 ms / 1.36 ms |
| `df --output` | 1.28 ms / 1.25 ms | 1.31 ms / 1.26 ms | 1.51 ms / 1.43 ms |
| `df -a` | 1.28 ms / 1.23 ms | 1.28 ms / 1.23 ms | 2.06 ms / 1.44 ms |
| `df /opt/claude-code` | 2.05 ms / 1.21 ms | 1.61 ms / 1.05 ms | 1.67 ms / 1.25 ms |
| `df /dev/vdc` (装置ファイル) | 2.07 ms / 1.16 ms | 1.74 ms / 1.17 ms | 2.00 ms / 1.38 ms |
| `df -T DIR DIR DIR` | 2.25 ms / 1.27 ms | 1.47 ms / 1.13 ms | 1.73 ms / 1.25 ms |

命令数は GNU より少ないが、実行時間は 0.1〜0.2 ms ほど遅い。処理の大半が起動 (動的リンク) と
システムコールで、Rust の実行ファイルが読み込んでいた `libgcc_s.so` のコンストラクタの `cpuid` (GNU は `libc.so` だけ。
true の README を参照) の差が残る。
上の値は v0.1.0-alpha.2 での計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Ubuntu の df との違い**: Ubuntu の coreutils (9.4-3ubuntu6 等) は `squashfs` と `devtmpfs` をダミーとして
  扱うパッチ (`treat-devtmpfs-and-squashfs-as-dummy-filesystems.patch`) を当てており、`-a` 無しでは表示しない。
  本実装は GNU 9.4 (gnulib) のとおりダミーとして扱わない (snap のある環境では行が増える)。
- **ロケール**: 桁区切り (`-B "'1"` 等の `human_group_digits`) と小数点は C・C.UTF-8 ロケール (桁区切りが
  無く小数点は `.`) と同じとして扱う。`en_US.UTF-8` 等では GNU は `1,234` のように区切る。見出しは翻訳しない。
- **long double**: 割り切れないブロックサイズの計算は、全ターゲットで x86 の 80 ビットの `long double` と
  同じ結果にする。x86-64・i686 以外の GNU (aarch64 Linux の 128 ビット、macOS の `double`) とは、端数の
  扱いがまれに異なり得る。
- **文字の幅**: UTF-8 ロケールの文字の幅と表示できるか (`wcwidth`・`iswprint`) は `unicode-width` と
  `fsh_common::mbchar::is_print` で近似する (glibc の表とは、未割り当ての文字などで異なり得る)。
- **`errno` の名残**: マウントの一覧が空のときの `cannot read table of mounted file systems: ...` の理由は、
  引数を開けなかったときの誤りと `/proc/self/mountinfo` を開けなかったときの誤りだけを再現する
  (GNU はそれ以前の任意の関数が残した `errno` を表示する)。
- **macOS**: マウントの一覧は gnulib と同じく `getmntinfo (MNT_NOWAIT)` (装置番号は不明として扱い、必要に
  なったときにマウント先を `stat` する)。使用量は `statfs` (`f_bsize` を単位とする)。
- **Windows**: GNU は Windows (MinGW) 向けの df を提供しないため、次のように近似する。
  - マウントの一覧は論理ドライブ (`GetLogicalDriveStringsW`)。`Filesystem` は `C:`、`Mounted on` は `C:\`、
    型は `GetVolumeInformationW` のファイルシステム名 (`NTFS` 等。取得できなければ `-`)、装置番号は
    ボリュームのシリアル番号。`GetDriveTypeW` が `DRIVE_REMOTE` ならリモート (`-l` で除く)。ダミーは無い。
  - 使用量は `GetDiskFreeSpaceExW` のバイト数 (全体・空き・呼び出したユーザーが使える空き)。i ノードは
    不明として `-` を表示する。媒体の無いドライブはアクセスできない項目として扱い、`-a` のときだけ `-` で
    表示する (エラーのダイアログは出さない)。
  - ファイルの引数はボリュームのシリアル番号で対応するドライブを探す (見つからなければ
    `GetVolumePathNameW` の根)。装置ファイルの引数は無い。`--sync` は何もしない。
  - 誤りのメッセージの理由は Windows のエラーの文。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`df (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
