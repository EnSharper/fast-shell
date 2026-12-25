# 導入手順 (ポータブル版)

fast-shell は GitHub Releases でポータブル版 (展開するだけで使えるアーカイブ) を配布しています。
インストーラはありません。

- **システムのコマンドは置き換えません。** 同梱の起動スクリプトで有効にしたシェルの中でだけ、
  fast-shell の `bin/` が `PATH` の先頭に追加されます (Python の venv の `activate` や Git Bash に近い使い方)。
  無効にするか、シェルを閉じれば元に戻ります。
- シェルや端末エミュレータは同梱していません。お使いのシェル (bash・zsh・fish・cmd・PowerShell) で使います。
- **現在は α 版です。** GNU coreutils 9.4 との既知の差異があります ([既知の差異](#既知の差異))。

## 配布物

[Releases](https://github.com/EnSharper/fast-shell/releases) から、お使いの環境のアーカイブをダウンロードします。

| OS | アーキテクチャ | アーカイブ | サポート |
|---|---|---|---|
| Linux | x86-64 | `fast-shell-<version>-x86_64-unknown-linux-gnu.tar.gz` | Tier 1 |
| Linux | x86 (32bit) | `fast-shell-<version>-i686-unknown-linux-gnu.tar.gz` | Tier 1 |
| Linux | ARM64 | `fast-shell-<version>-aarch64-unknown-linux-gnu.tar.gz` | Tier 2 (動作保証なし) |
| Windows | x86-64 | `fast-shell-<version>-x86_64-pc-windows-msvc.zip` | Tier 1 |
| Windows | x86 (32bit) | `fast-shell-<version>-i686-pc-windows-msvc.zip` | Tier 1 |
| Windows | ARM64 | `fast-shell-<version>-aarch64-pc-windows-msvc.zip` | Tier 2 (動作保証なし) |
| macOS | Apple Silicon | `fast-shell-<version>-aarch64-apple-darwin.tar.gz` | Tier 1 |

動作に必要なもの:

- Linux: glibc 2.34 以降 (Ubuntu 22.04・Debian 12・RHEL 9 以降など)。musl のディストリビューション (Alpine 等) では動きません。
  配布物は GCC 11 でリンクしています (GCC 12 以降でリンクすると glibc 2.35 以降が必要になります。ソースからビルドする場合は、
  ビルドした環境の glibc 以降で動きます)。
- macOS: macOS 11 以降。
- Windows: Windows 10 以降。Visual C++ ランタイムは静的にリンクしているため、別途のインストールは不要です。

展開すると `fast-shell-<version>-<target>/` というフォルダができます。

```
fast-shell-<version>-<target>/
  bin/             各コマンド (Windows は .exe。一覧は下記)
  libexec/fast-shell/
                   stdbuf が使う共有ライブラリ libstdbuf.so (macOS は .dylib。Windows 版には無い)
  activate         bash / zsh 用の起動スクリプト (Windows 版にも Git Bash 用に同梱)
  activate.fish    fish 用 (Linux・macOS 版のみ)
  fast-shell.cmd   コマンドプロンプト (cmd) 用 (Windows 版のみ)
  fast-shell.ps1   PowerShell 用 (Windows 版のみ)
  README.txt       この手順の要約
  LICENSE
```

収録しているコマンドの一覧はリポジトリのルートの [README](../README.md) の「実装済みのコマンド」を参照してください。
`true`・`false` などシェルの組み込みコマンドと同じ名前のものは、起動スクリプトで有効にしても
シェルの組み込みコマンドが優先されます (fast-shell 版は `env true` や `find -exec` などから実行したときに使われます)。

チェックサムは Release の `SHA256SUMS` にあります。

```bash
sha256sum -c SHA256SUMS --ignore-missing        # Linux
shasum -a 256 -c SHA256SUMS --ignore-missing    # macOS
```

```powershell
# Windows (PowerShell)。表示された値を SHA256SUMS の該当行と比べる
Get-FileHash .\fast-shell-<version>-x86_64-pc-windows-msvc.zip -Algorithm SHA256
```

フォルダはどこに置いてもかまいません (例: `~/opt/fast-shell-<version>-<target>`、`%USERPROFILE%\fast-shell`)。
ただし、`PATH` の区切りの文字 (Linux・macOS では `:`、Windows の cmd・PowerShell では `;`) をパスに含む場所では、
エラーになり有効になりません (`PATH` がその文字で分かれ、別のフォルダを指してしまうため)。
cmd で使う場合は、ほかにも避ける文字があります ([コマンドプロンプト (cmd)](#コマンドプロンプト-cmd) の注意点を参照)。
以下では展開したフォルダを `<dir>` と書きます。

## Linux

```bash
mkdir -p ~/opt
tar -xzf fast-shell-<version>-x86_64-unknown-linux-gnu.tar.gz -C ~/opt
source ~/opt/fast-shell-<version>-x86_64-unknown-linux-gnu/activate   # bash / zsh
cat --version    # cat (fast-shell) <version>
fast-shell-deactivate
```

fish では `source <dir>/activate.fish` を使います。

## macOS

ブラウザでダウンロードしたファイルには quarantine 属性が付き、そのままでは Gatekeeper に
実行を止められます (fast-shell のバイナリは署名・公証していません)。展開した後に属性を外してください。

```bash
mkdir -p ~/opt
tar -xzf fast-shell-<version>-aarch64-apple-darwin.tar.gz -C ~/opt
xattr -dr com.apple.quarantine ~/opt/fast-shell-<version>-aarch64-apple-darwin
source ~/opt/fast-shell-<version>-aarch64-apple-darwin/activate      # zsh (既定のシェル) / bash
```

`curl` 等でダウンロードした場合は属性が付かないため不要です。

## Windows

### 展開の前に: ブロックの解除・SmartScreen

インターネットから入手した ZIP を Explorer で展開すると、中のファイルにも「インターネットから
入手した」印 (Mark of the Web) が付き、実行時に SmartScreen の警告が出たり、PowerShell の
実行ポリシーで `fast-shell.ps1` が止められたりします。**展開する前に** 次のどちらかでブロックを解除してください。

- ZIP を右クリック →「プロパティ」→「全般」タブの「セキュリティ: 許可する」にチェック →「OK」
- PowerShell で `Unblock-File .\fast-shell-<version>-x86_64-pc-windows-msvc.zip`

展開した後なら `Get-ChildItem -Recurse <dir> | Unblock-File` でも解除できます。
解除せずに実行して SmartScreen の「Windows によって PC が保護されました」が出た場合は、
「詳細情報」→「実行」で実行できます (fast-shell のバイナリは署名していません)。

### コマンドプロンプト (cmd)

- **ダブルクリック**: `<dir>\fast-shell.cmd` をダブルクリックすると、fast-shell を有効にした cmd の
  ウィンドウが開きます。ウィンドウを閉じるか `exit` で終わります。
- **開いている cmd で有効にする**: `<dir>\fast-shell.cmd` を実行すると、その cmd で有効になります
  (バッチファイルの中からは `call "<dir>\fast-shell.cmd"`)。
- **無効にする**: `fast-shell-deactivate` (有効にしたときに doskey のマクロとして登録します。
  対話的に入力した場合だけ使えます) または `"<dir>\fast-shell.cmd" --deactivate`。

cmd の注意点:

- **cmd の組み込みコマンドは `PATH` より優先されます。** `echo`・`mkdir`・`type`・`copy`・`del`・`dir`・
  `set` などは、fast-shell に同名のコマンドが入っても cmd の組み込みコマンドが実行されます。
  fast-shell の方を使うには `mkdir.exe` のように拡張子を付けて実行します。
- `C:\Windows\System32` にある同名のコマンド (`sort.exe`・`find.exe`・`more.com`・`whoami.exe` 等) は、
  fast-shell の `bin` を `PATH` の先頭に置くため、有効にしている間は fast-shell の方が優先されます
  (`PATH` は子プロセスにも引き継がれます)。Windows 版のオプション (`whoami /user`・`/groups`・`/priv`・`/all`
  等) が要るときは `C:\Windows\System32\whoami.exe` のようにフルパスで実行してください。
- cmd の制約があるため、フォルダのパスに次の文字を含む場所には置かないでください。
  空白や `&`・`(`・`)`・`'` を含むパス (`C:\Program Files (x86)\...` 等) は使えます。
  - `!`・`=`・`^`: 有効にはなりますが、無効にしたときに `PATH` が正しく元に戻りません
    (有効な状態でもう一度有効にしたとき (同じフォルダ・別のフォルダのどちらでも) も同じです)。その場合はウィンドウを閉じてください。
  - `%`: 2 つの `%` に挟まれた部分が環境変数の名前と同じだと、その値に置き換わって起動できません。
- `PATH` が長すぎる (`bin` を加えて 8000 文字を超える) 場合は、cmd の 1 行の長さの上限 (8191 文字) のため、
  エラーになり有効になりません。有効にした後に `PATH` が長くなった場合は、無効にするときにエラーになります。
  どちらも `PATH` は変わりません。

### PowerShell (Windows PowerShell 5.1 / PowerShell 7)

先頭に `.` と空白を付けて (ドットソースで) 実行すると、今の PowerShell で有効になります。

```powershell
. <dir>\fast-shell.ps1
cat --version    # cat (fast-shell) <version>
fast-shell-deactivate
```

- PowerShell の組み込みのエイリアスは外部のコマンドより優先されるため、`fast-shell.ps1` は
  fast-shell のコマンドと同じ名前のエイリアス (`cat` → `Get-Content`、Windows PowerShell 5.1 では
  `sort` → `Sort-Object`・`tee` → `Tee-Object` など) と関数を、**そのセッションでだけ**取り除きます。
  取り除く名前は `bin` の中のファイルから決まります。`fast-shell-deactivate` で元に戻ります。
- ドットソースせずに実行した場合 (`<dir>\fast-shell.ps1`、Explorer の「PowerShell で実行」) は、
  fast-shell を有効にした PowerShell を新しく起動します。`exit` で元の PowerShell に戻ります。

#### 実行ポリシー

Windows の既定の実行ポリシーでは、スクリプト (`.ps1`) の実行が禁止 (クライアント版の Windows の
`Restricted`) されているか、インターネットから入手した署名の無いスクリプトが禁止 (`RemoteSigned`)
されています。`fast-shell.ps1` は署名していないため、次のどれかで許可してください。

- **ブロックを解除して `RemoteSigned` にする** (おすすめ): 上記の手順で ZIP のブロックを解除したうえで、
  自分のユーザーだけ実行ポリシーを変更します。
  ```powershell
  Set-ExecutionPolicy -Scope CurrentUser RemoteSigned
  ```
- **そのセッションだけ許可する** (設定を変えたくない場合):
  ```powershell
  Set-ExecutionPolicy -Scope Process Bypass
  . <dir>\fast-shell.ps1
  ```
- 実行ポリシーが組織のグループポリシーで固定されている場合は、cmd の `fast-shell.cmd` を使ってください。

### Git Bash

Windows 版にも `activate` を同梱しています。Git Bash で `source` すると、その Git Bash の中で
Git for Windows 付属のコマンド (`/usr/bin/cat` 等) より fast-shell のコマンドが優先されます。

```bash
source /c/Users/<user>/fast-shell/activate
fast-shell-deactivate
```

## 有効化・無効化の詳細

| シェル | 有効にする | 無効にする |
|---|---|---|
| bash / zsh | `source <dir>/activate` | `fast-shell-deactivate` または `deactivate` |
| fish | `source <dir>/activate.fish` | `fast-shell-deactivate` または `deactivate` |
| cmd | `<dir>\fast-shell.cmd` (ダブルクリックで新しいウィンドウ) | `fast-shell-deactivate` または `<dir>\fast-shell.cmd --deactivate` |
| PowerShell | `. <dir>\fast-shell.ps1` | `fast-shell-deactivate` または `deactivate` |

- 有効にすると、プロンプトの先頭に `(fast-shell) ` が付き、環境変数 `FAST_SHELL_HOME` に展開したフォルダの
  パスが入ります。プロンプトを変えたくない場合は、有効にする前に環境変数 `FAST_SHELL_DISABLE_PROMPT` を
  空でない値にしてください。プロンプトを毎回組み立て直すテーマ (oh-my-zsh 等) では表示されないことがあります。
- 有効にしたシェルから起動したシェル (子プロセス) にも `PATH` が引き継がれるため、そこでも fast-shell の
  コマンドが使われます (プロンプトの表示と `fast-shell-deactivate` は引き継がれません)。
- 二重に有効にしても `PATH` に重複して追加されません (別のバージョンのフォルダで有効にし直すと入れ替わります。
  有効にしたシェルから起動した子シェルで別のフォルダを有効にした場合も、引き継いだ方の `bin` は取り除かれます)。
- 無効にすると、`PATH` から fast-shell の `bin` だけを取り除きます (有効にした後に `PATH` に加えた変更は残ります)。
- **Python の venv と併用する場合**: venv も `deactivate` を定義するため、先に有効にした方の `deactivate` が残り、
  後から有効にした方は `deactivate` を上書きしません。fast-shell を無効にするには `fast-shell-deactivate` を
  使ってください。
  **無効にするときは、後から有効にした方を先に無効にしてください。** venv の `deactivate` は有効にした時点の
  `PATH` とプロンプトをそのまま戻すため、fast-shell → venv の順に有効にして fast-shell を先に無効にすると、
  venv を無効にしたときに fast-shell の `bin` とプロンプトの `(fast-shell) ` が戻ってしまいます
  (エラーにはならず、もう一度有効にして無効にすれば `PATH` は元に戻ります。プロンプトは、bash・zsh では元に戻り、
  fish では関数ファイルのもの (`~/.config/fish/functions/fish_prompt.fish` があればそれ、無ければ既定のもの)、
  PowerShell では既定の `PS <場所>> ` になります)。

## 削除

展開したフォルダごと削除してください。fast-shell はレジストリ・設定ファイル・環境変数を永続的には
変更しません (PowerShell の実行ポリシーを変更した場合は、必要なら `Set-ExecutionPolicy -Scope CurrentUser Undefined` で戻せます)。

## 既知の差異

α 版のため、GNU coreutils 9.4 と異なる点があります。詳細は各コマンドの README の「GNU との差異」を参照してください。

各コマンドの README へのリンクは、ルートの [README](../README.md) の「実装済みのコマンド」の一覧にあります。

主なもの:

- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了します
  (GNU は SIGPIPE で終了し、シェルからは終了コード 141 に見えます)。コマンドを実行するもの
  (`env`・`nice`・`nohup`・`timeout`・`stdbuf`・`chroot`・`runcon`) が実行したコマンドと、待っている間の
  `sleep` は、GNU と同じくシグナルで終了します。
- **出力中の入力ファイルの書き換え** (Linux の `cat`・`head`・`tail`・`tee`・`dd`・`split -n K/N`):
  通常ファイルをパイプへ出力するとき、
  カーネル内でのコピー (`splice`) を使うため、パイプにはファイルの内容そのものではなくページキャッシュへの
  参照が入ります。読み手が読む前に入力ファイルがその場で書き換えられると、書き換え後の内容が出力されます
  (GNU は読んだ時点の内容を出力します)。
- **ハッシュの計算の並列化** (`sha256sum`・`md5sum`・`b2sum` など): 複数のファイル (合計 8 MiB 以上) を渡すと、
  自動で複数の CPU コアを使います。時間は短くなりますが、CPU 時間の合計は増えます。環境変数 `OMP_NUM_THREADS=1` を
  指定すると 1 つのコアで計算します。計算中に他のプロセスがファイルを書き換える場合は、GNU と結果が変わることがあります。
- **パイプの容量** (Linux): 大きなデータをパイプでやり取りすると、パイプの容量を既定の 64 KiB から広げます (GNU は
  変更しません)。出力の内容は変わりません。大きなデータを流すパイプラインを同時に百本以上動かす場合の影響は、
  ルートの [README](../README.md) の「パイプの容量の変更 (Linux)」を参照してください。
- **ヘルプ・バージョン**: `--help`・`--version` の文面は独自です。メッセージの翻訳には対応していません。

## 開発者向け: ソースからのインストール

Rust (1.85 以降) があれば、ソースからビルドして `~/.cargo/bin` にインストールすることもできます。
このリポジトリは SHA-256 形式のため `cargo install --git` は使えません。`git clone` してから
`--path` で指定してください。`~/.cargo/bin` が `PATH` でシステムのコマンドより前にあると、
シェル全体でシステムの `cat` 等が置き換わる点に注意してください。

コマンドごとに `crates/<コマンド>` を指定してインストールします (例は `cat`・`head`・`tail`・`wc`)。

```bash
git clone -b v0.1.0-alpha.3 https://github.com/EnSharper/fast-shell && for c in cat head tail wc; do cargo install --locked --path fast-shell/crates/$c; done
```

`stdbuf` は、実行ファイルと同じフォルダか、その `../libexec/fast-shell/` に共有ライブラリ `libstdbuf.so`
(macOS は `libstdbuf.dylib`) が必要です。`cargo install` ではライブラリがインストールされないため、`stdbuf` を使う場合は配布版の
アーカイブを使ってください。
