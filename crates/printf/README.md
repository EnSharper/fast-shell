# printf

書式 (FORMAT) に従って引数を書式化し、標準出力に書き出す。GNU coreutils 9.4 の `printf` と互換。

## 使い方

```
printf FORMAT [ARGUMENT]...
printf OPTION        (--help / --version)
```

- getopt は使わない。`--help` / `--version` は引数がちょうど 1 つのときだけ解釈する (省略形の `--he` は書式)。
  先頭の `--` は 1 つだけ読み飛ばす。書式が無ければ `missing operand` で終了コード 1。
- 書式は引数を使い切るまで繰り返す (1 回の実行で引数を 1 つも使わなければそこで終わり、余った引数は
  `warning: ignoring excess arguments, starting with 'X'`。終了コードは変えない)。足りない引数は
  空文字列 (数値なら 0) として扱う。

### 変換指定

| 指定 | 内容 |
|---|---|
| `%d` `%i` | 符号付き整数 (`intmax_t`) |
| `%o` `%u` `%x` `%X` | 符号無し整数 (`uintmax_t`。`-1` は `18446744073709551615`) |
| `%f` `%F` `%e` `%E` `%g` `%G` `%a` `%A` | 浮動小数点数 (`long double`。後述) |
| `%c` | 引数の先頭の 1 バイト (空なら NUL) |
| `%s` | 文字列 (精度・幅はバイト単位) |
| `%b` | 引数のエスケープを解釈して出力 (8 進は `\0NNN` と `\NNN`。`\c` で以降の出力をすべてやめる) |
| `%q` | シェルの入力として使える形に引用 (gnulib の `shell_escape_quoting_style`) |
| `%%` | `%` |

- フラグ `-` `+` ` ` `#` `0` `'` `I`、幅、精度 (`.N`)、`*` による幅・精度 (引数から取る。負の幅は左寄せ、
  負の精度は指定なし) に対応する。長さ修飾子 (`h` `l` `L` `j` `z` `t`) は読み飛ばす。
- GNU と同じく、変換文字とフラグの組み合わせが不正なもの (`%#d`、`%0s`、`%.3c`、`%'x`、`%5b`、`%-q` 等)
  や未知の変換文字は `%#d: invalid conversion specification` で終了コード 1。
- `*` の値が `int` に収まらなければ `invalid field width: '…'` / `invalid precision: '…'` (負の精度は
  範囲外でも「指定なし」)。書式に書いた幅・精度が `INT_MAX` を超える場合と `*` の幅が `INT_MIN` の場合は、
  glibc と同じくその指定は何も出力せず、最後に `write error` で終了コード 1。1 つの変換の出力が
  `INT_MAX - 1` (2147483646) バイト以上になる場合 (`%2147483646s`、`%.2147483644f` 等) も、glibc の
  `EOVERFLOW` と同じくその変換だけを捨てて処理を続け、最後に `write error` で終了コード 1。
- `'` (桁区切り) と `I` (ロケールの数字) は C ロケールと同じく何もしない。

### 数値の引数

GNU の `vstrtoimax` / `vstrtoumax` / `vstrtold` と同じ規則で解釈する。

- 整数は `strtoimax (s, &end, 0)` と同じ (先頭の空白・符号、`0x` の 16 進、`0` の 8 進、glibc 2.38 以降と同じ
  `0b` の 2 進)。浮動小数点数は C ロケールの `strtold` と同じ (`1e3`、`0x1p-3`、`inf`、`nan(...)` 等)。
- `'c` / `"c` は文字コード。マルチバイト (UTF-8) のロケールで引用符の後ろに 2 バイト以上あれば 1 文字を
  glibc の `mbrtowc` と同じ規則の UTF-8 として読み (5・6 バイトの古い形式を含めて U+7FFFFFFF まで。
  最短でない符号化・サロゲートなど不正なら先頭のバイト)、C ロケールではバイトの値。後ろに余分な文字があると
  `warning: X: character(s) following character constant have been ignored` (終了コードは変えない。
  `POSIXLY_CORRECT` があれば出さない)。
- 数値でなければ `'X': expected a numeric value`、途中までなら `'X': value not completely converted`、
  範囲外なら `'X': Numerical result out of range` (値は上限・下限、浮動小数点数は `inf` や 0) を表示し、
  処理を続けて終了コード 1 にする。

### エスケープ (書式の中)

`\"` `\\` `\a` `\b` `\c` (以降の出力をすべてやめ、終了コード 0) `\e` `\f` `\n` `\r` `\t` `\v`、
`\NNN` (8 進 1〜3 桁。256 以上は下位 8 ビット)、`\xHH` (16 進 1〜2 桁。無ければ
`missing hexadecimal number in escape` で終了コード 1)、`\uHHHH` / `\UHHHHHHHH` (ちょうど 4 / 8 桁)。
それ以外 (`\q`、末尾の `\`) はそのまま出力する。

- `\u` / `\U` のサロゲート (U+D800〜U+DFFF) は `invalid universal character name \ud800` で終了コード 1。
- UTF-8 のロケールでは UTF-8 で出力し、U+10FFFF を超える値は `\UXXXXXXXX` (大文字の 16 進) のまま出力する。
- C ロケールでは GNU (glibc の `iconv` で ASCII に変換) と同じく、U+0000〜U+007F だけをそのバイトで出力し、
  タグ文字 (U+E0000〜U+E007F) は何も出力せず、それ以外は `\uXXXX` / `\UXXXXXXXX` のまま出力する。

### `%q`

gnulib の `quotearg_buffer_restyled` の `shell_escape_quoting_style` を移植した (`src/shquote.rs`)。
特殊文字を含めば `'…'` で囲み、制御文字・印字できない文字は `$'\n'` / `$'\303'` の形にし、`'` だけが
問題なら `"…"` で囲む。`'` を含むときに gnulib が書き直す際の癖 (先頭に `''` が付く場合がある) も
同じにしている。UTF-8 のロケールで印字可能かどうかは、glibc 2.39 の C.UTF-8 の `iswprint` から生成した
表 (`src/printable.rs`) で判定する (未割り当てのコードポイントは印字できない文字として `$'\ooo'` になる)。

### 浮動小数点数 (80 ビット long double の再現)

GNU printf は値を `long double` で読み、`%Lf` 等で表示する。x86-64 Linux の `long double` は 80 ビットの
拡張倍精度で、Rust には該当する型が無いため、seq・numfmt・sort と共通のソフトウェアの実装
(`fsh_common::f80`・`fsh_common::f80::printf`・`fsh_common::bignum`) で `strtold` と書式化を行う。値を正確に 10 進展開して最近接偶数で
丸めるので、x86-64 Linux の GNU と同じ出力になる (`%a` も `0x8p-3` の形)。巨大な精度・幅
(`%.100000000f`) は 0 や空白の並びをメモリに置かずに少しずつ書き出す。
10 進数の読み取りは、ほとんどの値で 128 ビットの整数の計算だけで済み、メモリを確保しない。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- Unix では C の `main` が受け取った `argv` を複製せずに参照する (`src/args.rs`。大量の引数で
  `OsString` への複製と割り当てを省く)。
- 書式は 1 回だけ解析し、引数ごとの繰り返しでは解析済みの列を実行する (GNU は毎回読み直す)。
- 整数・文字列は glibc の `vfprintf` を経ずに直接バッファに書き、64 KiB
  (`fsh_common::OUT_BUF_SIZE`) ごとに `write` する。
- `%q` は特殊な文字を含まない引数をそのまま出力する。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の作業と並行して
計測したため、ばらつきが大きい)。大量の引数は、`seq 100000` の各行を引数に並べて `execv` する小さな
C のプログラム (`execargs`) から起動した (シェルの起動と展開の時間を含めないため。引数を渡すだけで
約 17 ms かかる (`/bin/true` で計測))。

| コマンド | GNU | fast-shell |
|---|---|---|
| `printf 'hello %s\n' world` | 1.2 ms ± 0.3 | 1.3 ms ± 0.5 |
| `printf 'hello %s\n' world` (`LC_ALL=C.UTF-8`) | 1.4 ms ± 0.4 | 1.4 ms ± 0.2 |
| `printf '%d %x %5.2f\n' 42 255 3.14159` | 1.2 ms ± 0.5 | 1.3 ms ± 0.2 |
| `printf '%q\n' 'a b'` | 1.2 ms ± 0.2 | 1.3 ms ± 0.2 |
| `printf '%s\n' $(seq 100000)` | 27.2 ms ± 4.6 | 19.5 ms ± 3.4 |
| `printf '%s %s\n' $(seq 100000)` | 25.7 ms ± 3.0 | 16.5 ms ± 1.2 |
| `printf '%d\n' $(seq 100000)` | 31.7 ms ± 5.1 | 21.6 ms ± 3.1 |
| `printf '%05x\|%-8o\n' $(seq 100000)` | 29.9 ms ± 4.7 | 19.8 ms ± 3.1 |
| `printf '%.3f\n' $(seq 100000)` | 49.7 ms ± 8.1 | 26.7 ms ± 3.6 |
| `printf '%q\n' $(seq 100000)` | 19.8 ms ± 2.6 | 18.3 ms ± 2.0 |
| `printf '[%b]\n' $(seq 100000)` | 17.5 ms ± 2.6 | 18.5 ms ± 5.5 |
| `printf %.100000000f 1` (`/dev/null` へ) | 725 ms | 3.5 ms |

小さな呼び出しの差はばらつきの範囲内 (`true`・`echo` と同じく、`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均では
やや遅い。GNU は `LC_ALL=C.UTF-8` ではロケールのファイルを読む分だけ遅くなる)。Windows ではコマンドラインの
長さが 32767 文字に制限されるため、大量の引数の計測は Linux だけで行った。
上の値は v0.1.0-alpha.2 での計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **ロケール**: 文字コードの判定は `fsh_common::locale` (環境変数 `LC_ALL` → `LC_CTYPE` → `LANG` の名前) で行い、
  インストールされていない UTF-8 ロケール名も UTF-8 として扱う (GNU は `setlocale` に失敗して C になる)。
  数値の解析と出力は常に C ロケール (小数点は `.`、`%'d` の桁区切りは無し) で行う。GNU は出力に
  `LC_NUMERIC` のロケールの小数点・桁区切りを使う (C・C.UTF-8 では同じ結果)。UTF-8 以外のマルチバイトの
  ロケール (EUC-JP 等) や、C 以外の非 UTF-8 ロケールでの `\u` の変換 (GNU は `iconv` でそのロケールの
  文字コードに変換する) には対応しない (C ロケールと同じく ASCII 以外は `\uXXXX` のまま出力する)。
- **`%q` の印字可能の判定**: glibc 2.39 の C.UTF-8 の表を使うため、別の版の glibc (Unicode の版が違う) で
  ビルドした GNU とは、新しく割り当てられた文字の扱いが異なる場合がある。
- **浮動小数点数**: すべてのプラットフォームで x86-64 Linux の 80 ビット `long double` と同じ結果にする。
  `long double` が 128 ビットの aarch64 Linux や 64 ビット (`double`) の Windows・macOS の GNU printf とは、
  精度の高い桁 (`%.20f 0.1` 等)、`%a` の形、範囲外になる値 (`1e400` 等) が異なる。
  また、1 万桁を超える数字で書いた非正規化数 (`1e-4932` 程度より小さい値) では、glibc の `strtold` が
  最後の桁を誤って丸めたり範囲外の警告を出さなかったりすることがあるが、本実装は正確に丸める。
- **Windows**: 引数は UTF-8 に変換して扱い (不正な UTF-16 は U+FFFD)、出力もそのバイト列を書く
  (コンソールのコードページへの変換はしない)。標準エラーのメッセージに含まれる UTF-8 として不正なバイト
  (C ロケールの `'é` の警告に出る `é` の 2 バイト目など) は U+FFFD に置き換えて書く
  (`fsh_common::report_error_bytes` の共通の挙動。Unix ではそのバイトをそのまま書く)。
- **ヘルプ・バージョン**: 文面は独自 (`printf (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
