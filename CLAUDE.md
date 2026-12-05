# CLAUDE.md

Linux の標準シェルコマンドを Rust で高速に再実装するプロジェクト。詳細は README.md を参照。

- ユーザーへの返答は**必ず日本語**で行うこと。
  - ユーザーが読む文 (返事・途中報告・まとめ・質問) はすべて日本語で書く。短い途中報告も例外ではない。
  - コード・コマンド・ファイルパス・識別子・ログやエラーの原文は英語のままでよい。
  - 直前のツール出力・サブエージェントの報告・CI ログ・GitHub の通知が英語でも、ユーザー向けの文は日本語を維持する。
  - `.claude/settings.json` で `language` を `japanese` にし、Stop フックと PreToolUse フック (`wrap_up`) で `.claude/hooks/japanese-guard.py` を実行し、英語主体の応答を差し戻している。これらの設定は削除・変更しないこと。

## Git ルール (必ず守ること)

- コミッターは以下で行う:
  ```bash
  git config user.name daiki-kobayashi
  git config user.email daikikobayashi1910@gmail.com
  git config commit.gpgsign false
  ```
- コミットメッセージ・PR 本文に Claude Code の署名 (`Co-Authored-By: Claude ...`、`Generated with Claude Code`、`created by ...` 等) は**付けない**。
  - `.claude/settings.json` の `attribution` 設定で Claude Code の自動署名を無効化している。この設定は削除・変更しないこと。
- 開発ブランチは `feature/<機能名>` (機能ごとに命名。例: `feature/wc`, `feature/initial-setup`)。
- このリモートリポジトリは **SHA-256 オブジェクト形式**。新規にローカルリポジトリを作る場合は `git init --object-format=sha256` を使う (`git clone` なら自動で合う)。GitHub Actions では `actions/checkout` が使えないため、ci.yml の手動 checkout ステップを使う。
- テストデータは `fixtures/` ディレクトリに置く (`.gitattributes` で改行変換を無効化している)。

## 作業の進め方 (オーケストレーション)

コマンド・機能の実装 (コード・テスト・差分検証・ベンチマーク) は、メインのエージェントが自分で行わずサブエージェントに任せる。メインのエージェントは進捗とレビューを管理する。ドキュメントや設定だけの軽微な変更、マージ時のコンフリクト解消は、メインのエージェントが直接行ってよい。

- **メインのエージェントの役割**: worktree の作成、指示書の作成、サブエージェントの起動と進捗の確認、成果物の確認 (差分・テスト・CI・差分検証・ベンチマーク結果)、PR の作成・更新とマージ、ユーザーへの報告。
- **実装サブエージェント**: コマンド・機能ごとに起動する。モデルは既定でメインのエージェントと同じにし、effort はユーザーの指定が無ければ指定しない。
  - メインのエージェントが `git worktree add -b feature/<機能名> ../wt/<機能名> origin/main` のように作業ブランチの worktree をリポジトリの外に作り、そこだけで作業させる。
  - 実装・テスト・GNU との差分検証 (高速化を謳う変更では hyperfine による GNU 版との比較も) を行い、コーディング規約の PR 前チェック (fmt・clippy・test) を通してからコミット・push する。PR の作成とマージはさせない。
- **指示書**: 実装サブエージェントは会話の文脈を持たないため、目的・作業場所 (worktree とブランチ)・参照すべきファイル (CLAUDE.md、GNU のソース等)・要件・完了条件を明記する。報告には、変更概要・テスト結果・GNU との差分検証の結果・hyperfine の結果 (PR 本文に転記する)・判断に迷った点や未解決事項を含めさせる。
- **並行作業**: 互いに独立した作業は worktree を分けて並行させる。
  - 複数の作業が同じ共通処理 (`fsh-common`) を必要とする場合は、先に共通処理だけを別の PR でマージし、その後の `origin/main` から worktree を作って (既存の worktree なら `origin/main` に rebase して) から並行させる。
  - ベンチマークは CPU を奪い合うため同時に実行させない。`flock /tmp/fast-shell-bench.lock hyperfine ...` のように共通のロックファイルで排他する。
- **メインのチェックアウト**: `/home/user/fast-shell` などメインのチェックアウトは `main` のまま保ち、ブランチを切り替えない (並行して動くサブエージェントが参照するファイルが変わってしまうため)。作業はすべて worktree で行う。

## 作業完了時のフロー

1. 実装サブエージェントが `feature/<機能名>` を push したら、メインのエージェントが報告を確認し、`main` 向けの PR を作成する。
2. 実装とは別のサブエージェント (Opus 5.5 / effort: medium) に PR の差分をレビューさせる。
3. CI がすべて成功していることを確認する (Tier 2 のテスト失敗は許容)。失敗した場合は、変更の担当者に修正させる。
4. 指摘が無く CI も成功していれば PR をマージする。指摘があれば変更の担当者に修正させて push し、再度レビューさせる (指摘が無くなるまで繰り返す)。
5. マージ後、`git worktree remove` で worktree を削除し、ローカルブランチも削除する。

手順 3・4 の修正の依頼について:

- 変更の担当者は通常は実装サブエージェント。メインのエージェントが直接行った軽微な変更なら、メインのエージェントが修正する。
- 稼働中 (続けて指示できる) の実装サブエージェントがあれば、それに続けて指示する。無ければ新たに起動し、レビュー指摘の全文または CI の失敗ログ・worktree・PR を指示書に含める。

## 対応プラットフォーム

- Tier 1 (動作保証): Linux x86-64 / i686、Windows x86-64 / i686 (MSVC)、macOS Apple Silicon (aarch64)
- Tier 2 (対応予定・動作保証なし。ビルドの成功は CI で必須、テスト失敗は許容): Linux aarch64、Windows aarch64
- 詳細なターゲット一覧は README.md の「対応プラットフォーム」を参照。

## コーディング規約

- 各コマンドは `crates/<command>/` に独立したクレートとして追加し、共通処理は `crates/fsh-common` に置く。
- 新しいクレートの Cargo.toml には `license.workspace = true`、`authors.workspace = true`、`publish.workspace = true` を指定する (ライセンスは MIT、作者は DaikiKobayashi。crates.io へは公開しない)。
- crates.io に公開する場合は、配布物に著作権表示が含まれるよう各クレートのディレクトリに `LICENSE` を同梱してから `publish` を有効にする。
- Unix 専用 API (`std::os::unix`, `libc` 等) を使う場合は `#[cfg(unix)]` / `#[cfg(windows)]` で分岐し、全ターゲットでビルドが通るようにする。
- 32bit ターゲットがあるため、ファイルサイズやオフセットは `usize` ではなく `u64` で扱う。
- 出力は `fsh_common::OUT_BUF_SIZE` の `BufWriter` 経由で行い、EPIPE は静かに終了する。
- PR 前に `cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` を通す。
- プラットフォーム依存のコードを変更した場合は `cargo check --workspace --target <target>` で各ターゲットのビルドを確認する (`rustup target add <target>` が必要)。
- 高速化を謳う変更は hyperfine による GNU 版との比較結果を PR に記載する。
