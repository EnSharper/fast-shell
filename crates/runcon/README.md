# runcon

別の SELinux のセキュリティコンテキストでコマンドを実行する。引数が無ければ自分のコンテキストを表示する。
GNU coreutils 9.4 の `runcon` と互換。

SELinux の処理 (libselinux の代わり) は [chcon](../chcon/README.md) のライブラリ (`chcon::selinux`) と共有する。

## 対応オプション

| オプション | 内容 |
|---|---|
| `CONTEXT COMMAND [ARG]...` | コンテキスト全体を指定してコマンドを実行する (オプションが無いときだけ、最初のオペランドが `CONTEXT`) |
| `-c`, `--compute` | 実行するファイルへの遷移のコンテキストを計算してから変える |
| `-u`, `--user=USER` / `-r`, `--role=ROLE` / `-t`, `--type=TYPE` / `-l`, `--range=RANGE` | 今のコンテキストの一部を変えてコマンドを実行する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

GNU と同じく最初のオペランドで解釈を止め、それ以降はすべてコマンドとその引数にする。

## 動作

GNU の `runcon.c` と libselinux 3.5 の手順をそのまま移している。エラーの終了コードはすべて 125。

1. オプションの解釈。同じ部分を 2 度指定すると、その時点で `multiple roles`・`multiple types`・`multiple users`・
   `multiple levelranges` (後ろの不正なオプションより先)。
2. オペランドが無ければ、自分のコンテキスト (`/proc/thread-self/attr/current`。無ければ `/proc/self/task/TID/attr/current`。
   NUL の手前まで) を表示する。読めなければ `failed to get current context: 理由` (SELinux も AppArmor なども無い
   カーネルでは `Invalid argument`)。オプションがあっても同じ。
3. オプションが無ければ最初のオペランドを `CONTEXT` とする。コマンドが無ければ `no command specified`
   (`Try 'runcon --help' ...` を付ける)。
4. SELinux が無効なら `runcon may be used only on a SELinux kernel` (判定は [chcon の README](../chcon/README.md) を参照)。
5. 以降は SELinux が有効なときだけ: `CONTEXT` を分け (`failed to create security context: 'X': 理由`)、
   オプションの指定では今のコンテキスト (`-c` なら selinuxfs の `create` で計算した遷移の後のコンテキスト) の
   user・type・range・role を置き換え (`failed to set new user: 'X': 理由` 等)、selinuxfs の `context` で確かめ
   (`invalid context: 'X': 理由`)、`/proc/thread-self/attr/exec` に書いて (`unable to set security context 'X': 理由`)、
   コマンドに置き換わる (`-c` では `PATH` を探さない `execv`、それ以外は `execvp`)。実行できなければ
   見つからない場合は 127、それ以外は 126 で終了する。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- libselinux (と libpcre2) をリンクしない。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM、SELinux は無効。`-N`、2000 回)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `runcon` (`failed to get current context`) | 1.0 ms ± 0.1 | 1.1 ms ± 0.1 |
| `runcon u:r:t true` (`may be used only on a SELinux kernel`) | 1.0 ms ± 0.1 | 1.1 ms ± 0.2 |

ばらつきの範囲内で同程度 (最小値はどちらも 0.9 ms)。

## GNU との差異

- **SELinux が有効な環境での動作は未確認**: 開発環境は SELinux が無効なため、コマンドの実行まで進む経路
  (コンテキストの計算・検査・設定と、126・127 の終了) は libselinux 3.5 のソースに従って実装しただけで、実際には
  確かめていない。`-c` のクラスの番号 (`process`) は selinuxfs の `class/process/index` だけから読む
  (libselinux はクラスの権限の一覧 `perms` も読み、読めなければ失敗する)。
- **空のコンテキスト**: `/proc/.../attr/current` が空のとき、libselinux は NULL を返して成功し、GNU はそれを表示しようとして
  異常終了する (SIGSEGV)。ここでは `failed to get current context: Invalid argument` (終了コード 125) にする。
- **macOS・Windows**: GNU を libselinux 無しでビルドした場合と同じく SELinux は無効で、引数が無ければ
  `failed to get current context: Operation not supported`、コマンドを指定すれば `runcon may be used only on a SELinux kernel`。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭と `may be used only on a SELinux kernel` の前の名前は常に `runcon`
  (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面の末尾とバージョンの表示は独自 (`runcon (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
