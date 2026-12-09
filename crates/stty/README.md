# stty

端末の設定 (termios) を表示・変更する。GNU coreutils 9.4 の `stty` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-a`, `--all` | すべての設定を人が読む形式で表示する |
| `-g`, `--save` | すべての設定を `stty` で読み戻せる形式 (`500:5:bf:...`) で表示する (`iflag:oflag:cflag:lflag` に続けて `c_cc` を `NCCS` 個。Linux は 32 個、macOS は 20 個) |
| `-F DEVICE`, `--file=DEVICE` | 標準入力の代わりに `DEVICE` を開いて使う |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

設定の引数は GNU と同じものすべてに対応する (Linux の場合)。

- 制御文字: `intr`・`quit`・`erase`・`kill`・`eof`・`eol`・`eol2`・`swtch`・`start`・`stop`・`susp`・
  `rprnt`・`werase`・`lnext`・`discard` (`flush`)・`min`・`time`。値は 1 文字そのもの、`^c` (`^?` は DEL)、
  `^-`・`undef` (無効にする)、整数 (`0x37`・`0177`・`127`。`b`・`B` の倍率の接尾辞も GNU と同じく受け付ける)。
- 速度: 数字だけ (`9600` 等。入力と出力の両方)、`ispeed N`・`ospeed N`、`speed` (表示)。
- `rows N`・`cols N`・`columns N`・`size` (表示)・`line N`・`[-]drain`。
- 各フラグとその `-` 付き (`parenb`・`icrnl`・`opost`・`echo`・`nl1`・`tab3` 等)。
- 組み合わせの設定: `sane`・`raw`・`cooked`・`cbreak`・`evenp`・`oddp`・`parity`・`nl`・`ek`・`litout`・`pass8`・
  `decctlq`・`tabs`・`lcase`・`LCASE`・`crt`・`dec` (と、それぞれの `-` 付き)。
- `-g` の出力 (Linux なら `iflag:oflag:cflag:lflag:cc0:...:cc31`) を引数に渡すと、その設定に戻す。

挙動は GNU と同じ。

- 引数なしなら速度・行規則と、`sane` と異なる設定だけを表示する。`-a` はすべてを表示する。
  表示は端末の列数 (標準出力が端末ならその列数、そうでなければ環境変数 `COLUMNS` (1〜`INT_MAX`)、
  どちらも無ければ 80) で折り返す。
- 設定を変える場合は、端末を開く前に引数をすべて検査し (`invalid argument`・`missing argument to`・
  `invalid integer argument` 等。終了コード 1)、`tcsetattr` の後に設定を読み戻して比べる。
  一部でも反映されていなければ `unable to perform all requested operations` (終了コード 1)。
  隠しオプション `---debug` を付けると、そのときに `struct termios` をバイトごとに比べて表示する。
- 標準入力が端末でなければ `stty: 'standard input': Inappropriate ioctl for device` (終了コード 1)。
  文言は GNU と同じく `tcgetattr` の errno の OS の文言 (macOS で `/dev/null` 等なら ENODEV の
  `Operation not supported by device`)。
- オプションの解釈も GNU と同じ。解釈できない引数があるとその引数を残して getopt をやり直すため、
  設定の後ろの `-a` 等も解釈する (`stty intr -a` は `when specifying an output style, modes may not be set`)。
  `--` で getopt は終わり、`--` より前に設定が無ければ表示になる (`stty -- raw` は表示)。
  `drain`・`-drain` は設定として数えない (`stty -drain -a` は表示)。`POSIXLY_CORRECT` の影響は受けない。
- `line N` が `cc_t` に収まらない場合は `invalid line discipline` の警告を (GNU と同じく引数の検査と適用で
  2 回) 表示して続ける。

## 起動時間について

実行時間はほぼ起動時間だけなので、起動処理を減らしている。

- `#![no_main]` で Rust の標準の起動処理を省く (詳細は [true の README](../true/README.md) を参照)。
- 出力はメモリにためて最後に 1 回で書く。

### 計測結果

hyperfine (`-N`、2000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。`P` は試験用に作った擬似端末)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `stty -F P` | 981.7 µs ± 111.3 | 1033.6 µs ± 119.0 |
| `stty -F P -a` | 1006.8 µs ± 119.8 | 1058.9 µs ± 138.0 |
| `stty -F P -g` | 974.6 µs ± 131.0 | 1016.5 µs ± 106.5 |
| `stty -F P sane` | 942.8 µs ± 104.5 | 1045.0 µs ± 100.9 |
| `stty -F P intr ^C erase ^? 38400` | 945.3 µs ± 99.8 | 1068.4 µs ± 139.2 |

差はばらつきの範囲内だが、平均では 0.05〜0.1 ms ほど遅い。システムコールは GNU と同じ
(`open`・`fcntl`・`TCGETS`・`TCSETSW`) で、差は `libgcc_s.so` のコンストラクタの `cpuid` と起動時の `poll`・`sigaction`
による (true の README を参照)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **macOS**: termios の違いは GNU と同じく扱う (GNU を macOS でビルドした場合と同じ表)。
  `cmspar`・`iuclc`・`olcuc`・`xcase`・`lcase`・`LCASE`・`line` は無く、制御文字の `dsusp`・`status` があり、
  `swtch` は `susp` と同じ位置 (表示では省く) になる。`extproc` は `TIOCEXT` の ioctl で設定する。
  速度は 230400 まで。無効な制御文字は 0xff (`_POSIX_VDISABLE`)。macOS は入力と出力の速度を別に設定できるので、
  `asymmetric ... speeds not supported` にはならない。macOS の実機では検証していない
  (ビルドだけを確認している)。
- **Windows**: termios が無いため端末の設定は扱えない。引数の解釈と検査 (端末を開く前の検査) は Linux と
  同じ表で行い、その後の端末の操作 (`tcgetattr`) は常に
  `stty: 'standard input': Inappropriate ioctl for device` (`-F` なら `stty: <ファイル>: ...`) で失敗する
  (終了コード 1)。`-F` のファイルを開けない場合のメッセージは Windows のエラーの文言になる。
- **glibc の版による違い (Linux)**: 速度の扱いは glibc の `cfsetispeed` 等に従うため、同じ glibc でビルドした
  GNU と同じ動きになる。glibc 2.42 以降は入力と出力に別の速度を設定できる (`ispeed 9600 ospeed 4800` が
  `asymmetric ... speeds not supported` にならない) ほか、`tcgetattr` が入力速度を c_cflag の `CIBAUD` のビットにも
  入れるため、`-g` の c_cflag の値が変わる (例: `bf` → `f00bf`)。GNU も同じ。
- **Windows の `unsigned long`**: Windows の `unsigned long` は 32 ビットなので、`line N` の上限 (`ULONG_MAX`) と
  `-g` の形式の各値の解釈 (`strtoul`) は 32 ビットの幅で行う (32 ビットの Linux と同じ)。
- **`-F`**: GNU はファイルを標準入力 (fd 0) に開き直して使うが、ここでは開いたファイルの fd をそのまま使う
  (端末への操作は同じ)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず静かに終了する。
- **プログラム名**: エラーメッセージの先頭は常に `stty:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`stty (fast-shell) <バージョン>`。ヘルプの末尾の案内)。
  メッセージ (`standard input` を含む) の翻訳には対応しない。
- **`errno` の文言**: 端末やファイルの操作のエラーは OS の文言をそのまま出す (GNU と同じ)。ただし
  `invalid integer argument` に付く `Value too large for defined data type`・
  `Numerical result out of range` は glibc の文言に固定している (macOS の GNU は OS の文言になる)。
  Windows の端末の操作のエラーは ENOTTY の glibc の文言 (`Inappropriate ioctl for device`) に固定している。
