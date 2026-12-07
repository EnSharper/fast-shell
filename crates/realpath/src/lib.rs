//! realpath と readlink が共有するパスの正規化 (gnulib の `canonicalize_filename_mode`) と、
//! realpath の `--relative-to` が使う相対パスの組み立て (GNU の `relpath`)。

pub mod canon;
pub mod relpath;
