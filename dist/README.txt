fast-shell @VERSION@ (@TARGET@)
================================================================

GNU coreutils 互換のコマンドを Rust で高速に再実装したもののポータブル版です。
これは α 版です。GNU との既知の差異があります (下記)。

インストールは不要です。システムのコマンドは置き換えず、起動スクリプトで有効にした
シェルの中でだけ、bin/ のコマンドが PATH の先頭に来ます。

詳しい導入手順:
  https://github.com/EnSharper/fast-shell/blob/v@VERSION@/docs/install.md


有効にする
----------------------------------------------------------------

  bash / zsh (Linux・macOS・Git Bash):
      source <このフォルダ>/activate

  fish:
      source <このフォルダ>/activate.fish

  Windows コマンドプロンプト (cmd):
      fast-shell.cmd をダブルクリックすると、有効にした cmd のウィンドウが開きます。
      開いている cmd から <このフォルダ>\fast-shell.cmd を実行すると、その cmd で有効になります。

  Windows PowerShell 5.1 / PowerShell 7:
      . <このフォルダ>\fast-shell.ps1      (先頭の "." と空白が必要。今の PowerShell で有効になる)
      実行ポリシーで止められる場合は導入手順を参照してください。

有効になると、プロンプトの先頭に "(fast-shell) " が付きます。
"cat --version" の出力が "cat (fast-shell) @VERSION@" なら fast-shell のコマンドが使われています。


無効にする
----------------------------------------------------------------

  bash / zsh / fish / PowerShell:  fast-shell-deactivate   (または deactivate)
  cmd:                             fast-shell-deactivate   (または <このフォルダ>\fast-shell.cmd --deactivate)

シェル (ウィンドウ) を閉じても元に戻ります。削除するときはこのフォルダごと消してください。


注意
----------------------------------------------------------------

- macOS: ダウンロードしたファイルは Gatekeeper に止められるため、展開後に次を実行してください。
      xattr -dr com.apple.quarantine <このフォルダ>
- Windows: 展開する前に ZIP のプロパティで「許可する」(ブロックの解除) にしてください。
  cmd の組み込みコマンド (echo, mkdir, type など) は PATH より優先されます。
- Linux aarch64・Windows aarch64 向けは Tier 2 (動作保証なし) です。
- GNU との既知の差異 (各コマンドの README を参照):
  - 出力先のパイプが閉じられた場合、SIGPIPE で終了せず終了コード 0 で静かに終了します
    (コマンドを実行するもの (env・nice・nohup・timeout・stdbuf・chroot・runcon) が実行したコマンドと、
    待っている間の sleep は、GNU と同じくシグナルで終了します)。
  - Linux で通常ファイルをパイプへ出力する場合 (cat・head・tail・tee・dd・split -n K/N)、読み手が
    読む前に入力ファイルがその場で書き換えられると、書き換え後の内容が出力されることがあります。
  - ハッシュの計算 (sha256sum・md5sum・b2sum など) は、複数のファイル (合計 8 MiB 以上) を渡すと、
    自動で複数の CPU コアを使います。環境変数 OMP_NUM_THREADS=1 を指定すると 1 つのコアで計算します。

ライセンス: MIT (LICENSE を参照)
ただし dircolors に埋め込まれた既定のデータベース (dircolors -p の出力) は GNU coreutils 9.4 の
dircolors.hin から取り込んだもので、FSF all-permissive の許諾 (その先頭の著作権表示と許諾文) が
適用されます。
