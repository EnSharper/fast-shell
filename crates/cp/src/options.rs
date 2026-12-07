//! コピーの設定 (GNU の copy.h の `struct cp_options` と列挙型)。
//!
//! cp・mv・install で共有する。各コマンドは [`CpOptions::default_for`] (GNU の
//! `cp_options_default`) から始めて、それぞれの既定値と指定を設定する。

use fsh_common::backup::BackupType;

/// 疎なファイルの作り方 (GNU の `enum Sparse_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SparseType {
    /// 穴を作らない (`--sparse=never`)。
    Never,
    /// 元が疎なら穴を作る (既定。`--sparse=auto`)。
    Auto,
    /// 十分に長いゼロの並びを穴にする (`--sparse=always`)。
    Always,
}

/// クローン (CoW) によるコピー (GNU の `enum Reflink_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReflinkType {
    /// 普通にコピーする。
    Never,
    /// クローンを試し、できなければ普通にコピーする (既定)。
    Auto,
    /// クローンできなければ失敗する。
    Always,
}

/// 既存のファイルの扱い (GNU の `enum Interactive`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interactive {
    /// 常に置き換える (mv の `-f`)。
    AlwaysYes,
    /// 置き換えずに失敗とする (`-n`)。
    AlwaysNo,
    /// 置き換えずに飛ばす (`--update=none`)。
    AlwaysSkip,
    /// 問い合わせる (`-i`)。
    AskUser,
    /// 指定なし。
    Unspecified,
}

/// シンボリックリンクの扱い (GNU の `enum Dereference_symlink`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dereference {
    /// 未定 (cp の引数の解析の途中だけ)。
    Undefined,
    /// リンク自体をコピーする (`-P`)。
    Never,
    /// コマンドラインのリンクだけ辿る (`-H`)。
    CommandLineArguments,
    /// 常に辿る (`-L`)。
    Always,
}

/// GNU の `struct cp_options`。各項目の意味は GNU の copy.h と同じ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CpOptions {
    pub backup_type: BackupType,
    /// 単純なバックアップの接尾辞 (gnulib の大域変数 `simple_backup_suffix`)。
    pub backup_suffix: Vec<u8>,
    pub dereference: Dereference,
    pub interactive: Interactive,
    pub sparse_mode: SparseType,
    /// `set_mode` のときに作る先に付けるモード。
    pub mode: u32,
    pub copy_as_regular: bool,
    pub unlink_dest_before_opening: bool,
    pub unlink_dest_after_failed_open: bool,
    pub hard_link: bool,
    pub move_mode: bool,
    pub no_copy: bool,
    pub install_mode: bool,
    pub chown_privileges: bool,
    pub owner_privileges: bool,
    pub one_file_system: bool,
    pub preserve_ownership: bool,
    pub preserve_mode: bool,
    pub preserve_timestamps: bool,
    pub explicit_no_preserve_mode: bool,
    /// `-Z` (SELinux には対応しないので常に偽)。
    pub set_security_context: bool,
    pub preserve_links: bool,
    pub data_copy_required: bool,
    pub require_preserve: bool,
    pub preserve_security_context: bool,
    pub require_preserve_context: bool,
    pub preserve_xattr: bool,
    pub require_preserve_xattr: bool,
    pub reduce_diagnostics: bool,
    pub recursive: bool,
    pub set_mode: bool,
    pub symbolic_link: bool,
    pub update: bool,
    pub verbose: bool,
    pub debug: bool,
    pub stdin_tty: bool,
    pub open_dangling_dest_symlink: bool,
    pub last_file: bool,
    /// 既に試した名前の変更の結果 (mv。`None` は未試行、`Some(0)` は成功、`Some(errno)` は失敗)。
    pub rename_errno: Option<i32>,
    pub reflink_mode: ReflinkType,
}

impl CpOptions {
    /// GNU の `cp_options_default`: すべて 0 (偽) にし、権限の判定と `rename_errno = -1` を設定する。
    pub fn default_for(privileged: bool) -> CpOptions {
        CpOptions {
            backup_type: BackupType::None,
            backup_suffix: b"~".to_vec(),
            // C の memset で 0 になる値に当たるもの (使う側が必ず設定する)
            dereference: Dereference::Undefined,
            interactive: Interactive::Unspecified,
            sparse_mode: SparseType::Auto,
            mode: 0,
            copy_as_regular: false,
            unlink_dest_before_opening: false,
            unlink_dest_after_failed_open: false,
            hard_link: false,
            move_mode: false,
            no_copy: false,
            install_mode: false,
            chown_privileges: privileged,
            owner_privileges: privileged,
            one_file_system: false,
            preserve_ownership: false,
            preserve_mode: false,
            preserve_timestamps: false,
            explicit_no_preserve_mode: false,
            set_security_context: false,
            preserve_links: false,
            data_copy_required: false,
            require_preserve: false,
            preserve_security_context: false,
            require_preserve_context: false,
            preserve_xattr: false,
            require_preserve_xattr: false,
            reduce_diagnostics: false,
            recursive: false,
            set_mode: false,
            symbolic_link: false,
            update: false,
            verbose: false,
            debug: false,
            stdin_tty: false,
            open_dangling_dest_symlink: false,
            last_file: false,
            rename_errno: None,
            reflink_mode: ReflinkType::Never,
        }
    }

    /// GNU の cp.c の `cp_option_init`。`posixly_correct` は環境変数 `POSIXLY_CORRECT` の有無。
    pub fn cp_default(posixly_correct: bool) -> CpOptions {
        CpOptions {
            copy_as_regular: true,
            dereference: Dereference::Undefined,
            interactive: Interactive::Unspecified,
            reflink_mode: ReflinkType::Auto,
            data_copy_required: true,
            sparse_mode: SparseType::Auto,
            open_dangling_dest_symlink: posixly_correct,
            ..CpOptions::default_for(crate::sys::privileged())
        }
    }
}
