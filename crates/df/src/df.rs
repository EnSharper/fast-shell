//! 表の作成 (GNU coreutils 9.4 の df.c の `get_header`・`get_dev`・`filter_mount_list` 等)。

use std::collections::BTreeMap;

use fsh_common::io_error_message;
use fsh_common::quote::{shell_quote, Style};

use crate::args::{Field, HeaderMode, Options};
use crate::mounts::{MountEntry, DEV_BOGUS, DEV_UNKNOWN};
use crate::sys::{self, FsUsage, Stat};
use fsh_common::human::{self, AUTOSCALE, B, BASE_1024, GROUP_DIGITS, SI, SUPPRESS_POINT_ZERO};
use fsh_common::width::{self, Align};

/// 列の値の種類 (`field_type_t`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldType {
    Block,
    Inode,
    Other,
}

/// 表の列 (`struct field_data_t`)。
struct Column {
    field: Field,
    caption: &'static str,
    field_type: FieldType,
    width: usize,
    align: Align,
}

impl Column {
    fn new(field: Field, caption: &'static str) -> Self {
        let (field_type, width, align) = match field {
            Field::Source => (FieldType::Other, 14, Align::Left),
            Field::Fstype => (FieldType::Other, 4, Align::Left),
            Field::Size | Field::Used | Field::Avail => (FieldType::Block, 5, Align::Right),
            Field::Pcent => (FieldType::Block, 4, Align::Right),
            Field::Itotal | Field::Iused | Field::Iavail => (FieldType::Inode, 5, Align::Right),
            Field::Ipcent => (FieldType::Inode, 4, Align::Right),
            Field::Target | Field::File => (FieldType::Other, 0, Align::Left),
        };
        Column {
            field,
            caption,
            field_type,
            width,
            align,
        }
    }
}

/// 列の値 (`struct field_values_t`)。
#[derive(Clone, Copy, Debug, Default)]
struct FieldValues {
    input_units: u64,
    output_units: u64,
    total: u64,
    available: u64,
    negate_available: bool,
    available_to_root: u64,
    used: u64,
    negate_used: bool,
}

/// 装置番号ごとの項目 (`struct devlist` と `devlist_table`)。
///
/// 項目は数十個なので、乱数の種を取る (`getrandom`) `HashMap` でなく `BTreeMap` を使う。
struct DevList {
    /// (マウントの項目の位置, 装置番号)。作った順。
    entries: Vec<(usize, u64)>,
    /// 装置番号から、その番号で最後に作った `entries` の位置 (`seen_last`)。
    by_dev: BTreeMap<u64, usize>,
}

impl DevList {
    fn for_dev(&self, dev: u64) -> Option<usize> {
        self.by_dev.get(&dev).copied()
    }
}

/// 値が分かっているか (`known_value`)。
fn known_value(n: u64) -> bool {
    n < u64::MAX - 1
}

/// 名前の末尾が UUID らしいか (`has_uuid_suffix`)。
fn has_uuid_suffix(s: &[u8]) -> bool {
    s.len() > 36
        && s[s.len() - 36..]
            .iter()
            .all(|&c| c == b'-' || c.is_ascii_hexdigit())
}

/// `add_uint_with_neg_flag`。
fn add_uint_with_neg_flag(dest: &mut u64, dest_neg: &mut bool, mut src: u64, src_neg: bool) {
    if *dest_neg == src_neg {
        *dest = dest.wrapping_add(src);
        return;
    }
    if *dest_neg {
        *dest = dest.wrapping_neg();
    }
    if src_neg {
        src = src.wrapping_neg();
    }
    if src < *dest {
        *dest -= src;
    } else {
        *dest = src - *dest;
        *dest_neg = src_neg;
    }
    if *dest_neg {
        *dest = dest.wrapping_neg();
    }
}

/// df の状態。
pub struct Df<'a> {
    o: &'a Options,
    utf8: bool,
    tty: bool,
    columns: Vec<Column>,
    table: Vec<Vec<Vec<u8>>>,
    pub mount_list: Vec<MountEntry>,
    devlist: Option<DevList>,
    show_listed: bool,
    /// ファイルシステムを 1 つ以上処理したか (`file_systems_processed`)。
    pub processed: bool,
    /// 終了コード。
    pub exit_status: i32,
    grand: FsUsage,
    /// 装置の名前の `canonicalize_file_name` の結果 (GNU は項目ごとに何度も呼ぶ)。
    canon_cache: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
}

impl<'a> Df<'a> {
    pub fn new(o: &'a Options, columns: Vec<(Field, &'static str)>, utf8: bool) -> Self {
        Df {
            o,
            utf8,
            tty: sys::stdout_is_tty(),
            columns: columns
                .into_iter()
                .map(|(f, c)| Column::new(f, c))
                .collect(),
            table: Vec::new(),
            mount_list: Vec::new(),
            devlist: None,
            show_listed: false,
            processed: false,
            exit_status: 0,
            grand: FsUsage {
                blocksize: 1,
                ..FsUsage::default()
            },
            canon_cache: BTreeMap::new(),
        }
    }

    fn error(&mut self, msg: &str) {
        fsh_common::report_error("df", msg);
        self.exit_status = 1;
    }

    fn quotef(&self, s: &[u8]) -> String {
        shell_quote(s, Style::IfNeeded, self.utf8)
    }

    fn field_used(&self, f: Field) -> bool {
        self.columns.iter().any(|c| c.field == f)
    }

    /// 表示できない文字を `?` にする (`replace_problematic_chars`)。
    fn replace_problematic_chars(&self, cell: &mut Vec<u8>) {
        if !self.tty {
            // replace_control_chars
            for c in cell.iter_mut() {
                if *c < 0x20 || *c == 0x7f {
                    *c = b'?';
                }
            }
            return;
        }
        // replace_invalid_chars
        let mut out = Vec::with_capacity(cell.len());
        let mut rest: &[u8] = cell;
        while !rest.is_empty() {
            let (ok, n) = if self.utf8 {
                match decode_char(rest) {
                    Some((ch, n)) => (
                        !(ch.is_control() || ch == '\u{2028}' || ch == '\u{2029}'),
                        n,
                    ),
                    None => (false, 1),
                }
            } else {
                // glibc の C ロケールの mbrtowc は 0x80 以上のバイトもそのまま変換する
                let c = rest[0];
                (!(c < 0x20 || c == 0x7f), 1)
            };
            if ok {
                out.extend_from_slice(&rest[..n]);
            } else {
                out.push(b'?');
            }
            rest = &rest[n..];
        }
        *cell = out;
    }

    /// セルを表に加え、列の幅を広げる。
    fn push_cell(&mut self, col: usize, mut cell: Vec<u8>) {
        self.replace_problematic_chars(&mut cell);
        let w = width::mbswidth(&cell, self.utf8).max(0) as usize;
        let c = &mut self.columns[col];
        c.width = c.width.max(w);
        if let Some(row) = self.table.last_mut() {
            row.push(cell);
        }
    }

    /// 見出しの行 (`get_header`)。
    pub fn header(&mut self) {
        self.table.push(Vec::with_capacity(self.columns.len()));
        for col in 0..self.columns.len() {
            let c = &self.columns[col];
            let mode = self.o.header_mode;
            let cell = if c.field == Field::Size
                && (mode == HeaderMode::Default
                    || (mode == HeaderMode::Output && self.o.human_opts & AUTOSCALE == 0))
            {
                let mut opts = SUPPRESS_POINT_ZERO
                    | AUTOSCALE
                    | SI
                    | (self.o.human_opts & (GROUP_DIGITS | BASE_1024 | B));
                // 割り切れる方の基数を選ぶ
                let mut q1000 = self.o.block_size;
                let mut q1024 = self.o.block_size;
                let (mut by1000, mut by1024);
                loop {
                    by1000 = q1000 % 1000 == 0;
                    q1000 /= 1000;
                    by1024 = q1024 % 1024 == 0;
                    q1024 /= 1024;
                    if !(by1000 && by1024) {
                        break;
                    }
                }
                if !by1000 && by1024 {
                    opts |= BASE_1024;
                }
                if !by1024 && by1000 {
                    opts &= !BASE_1024;
                }
                if opts & BASE_1024 == 0 {
                    opts |= B;
                }
                let num = human::human_readable(self.o.block_size, opts, 1, 1);
                format!("{num}-blocks").into_bytes()
            } else if mode == HeaderMode::Posix && c.field == Field::Size {
                format!("{}-{}", self.o.block_size, c.caption).into_bytes()
            } else {
                c.caption.as_bytes().to_vec()
            };
            self.push_cell(col, cell);
        }
    }

    /// 重複する項目を除く (`filter_mount_list`)。`devices_only` (`-a`) なら装置番号の表だけを作る。
    pub fn filter_mount_list(&mut self, devices_only: bool) {
        let mut dl = DevList {
            entries: Vec::new(),
            by_dev: BTreeMap::new(),
        };
        for i in 0..self.mount_list.len() {
            let me = &self.mount_list[i];
            let skip = (me.remote && self.o.show_local)
                || (me.dummy && !self.o.show_all && !self.show_listed)
                || !selected_fstype(self.o, Some(&me.fstype))
                || excluded_fstype(self.o, Some(&me.fstype));
            let st = if skip {
                None
            } else {
                sys::stat(&me.mountdir).ok()
            };
            let mut discard = false;
            let dev = match st {
                None => me.dev,
                Some(st) => {
                    if let Some(seen) = dl.for_dev(st.dev) {
                        let seen_me = &self.mount_list[dl.entries[seen].0];
                        let target_nearer_root = seen_me.mountdir.len() > me.mountdir.len();
                        let source_below_root = match (&seen_me.mntroot, &me.mntroot) {
                            (Some(a), Some(b)) => a.len() < b.len(),
                            _ => false,
                        };
                        if !self.o.total
                            && me.remote
                            && seen_me.remote
                            && seen_me.devname != me.devname
                        {
                            // 場所の異なるリモートの項目は残す
                        } else if (me.devname.contains(&b'/') && !seen_me.devname.contains(&b'/'))
                            || (target_nearer_root && !source_below_root)
                            || (seen_me.devname != me.devname && me.mountdir == seen_me.mountdir)
                        {
                            // 前の項目を捨てて、この項目に置き換える
                            dl.entries[seen].0 = i;
                            discard = true;
                        } else {
                            discard = true;
                        }
                    }
                    st.dev
                }
            };
            if !discard {
                dl.entries.push((i, dev));
                dl.by_dev.insert(dev, dl.entries.len() - 1);
            }
        }
        if devices_only {
            self.devlist = Some(dl);
        } else {
            let list = std::mem::take(&mut self.mount_list);
            let mut slots: Vec<Option<MountEntry>> = list.into_iter().map(Some).collect();
            self.mount_list = dl
                .entries
                .iter()
                .filter_map(|&(i, _)| slots[i].take())
                .collect();
        }
    }

    /// 装置番号 `dev` の項目 (`me_for_dev`)。
    fn me_for_dev(&self, dev: u64) -> Option<&MountEntry> {
        let dl = self.devlist.as_ref()?;
        let i = dl.for_dev(dev)?;
        Some(&self.mount_list[dl.entries[i].0])
    }

    /// 表の 1 行 (`get_dev`)。
    #[expect(clippy::too_many_arguments, reason = "GNU の get_dev と同じ引数")]
    fn get_dev(
        &mut self,
        device: Option<&[u8]>,
        mount_point: Option<&[u8]>,
        file: Option<&[u8]>,
        stat_file: Option<&[u8]>,
        fstype: Option<&[u8]>,
        me_dummy: bool,
        me_remote: bool,
        force_fsu: Option<FsUsage>,
        process_all: bool,
    ) {
        let o = self.o;
        if me_remote && o.show_local {
            return;
        }
        if me_dummy && !o.show_all && !self.show_listed {
            return;
        }
        if !selected_fstype(o, fstype) || excluded_fstype(o, fstype) {
            return;
        }
        if force_fsu.is_none() && mount_point.is_some_and(|m| !sys::is_absolute(m)) {
            return;
        }
        let stat_file = stat_file.or(mount_point).or(device).unwrap_or_default();
        let mut fstype = fstype;
        let unknown = FsUsage {
            blocksize: u64::MAX,
            blocks: u64::MAX,
            bfree: u64::MAX,
            bavail: u64::MAX,
            bavail_top_bit_set: false,
            files: u64::MAX,
            ffree: u64::MAX,
        };
        let fsu = match force_fsu {
            Some(f) => f,
            None => match sys::fs_usage(stat_file) {
                Ok(f) => {
                    let mut f = f;
                    if process_all && o.show_all {
                        // 上にマウントされたディレクトリの値を出さない
                        if let Ok(sb) = sys::stat(stat_file) {
                            if let Some(dev_me) = self.me_for_dev(sb.dev) {
                                if Some(dev_me.devname.as_slice()) != device
                                    && (!dev_me.remote || !me_remote)
                                {
                                    fstype = Some(b"-");
                                    f = unknown;
                                }
                            }
                        }
                    }
                    f
                }
                Err(e) => {
                    if process_all && sys::is_inaccessible(&e) {
                        if !o.show_all {
                            return;
                        }
                        fstype = Some(b"-");
                        unknown
                    } else {
                        let msg = format!("{}: {}", self.quotef(stat_file), io_error_message(&e));
                        self.error(&msg);
                        return;
                    }
                }
            },
        };

        if fsu.blocks == 0 && !o.show_all && !self.show_listed {
            return;
        }
        if force_fsu.is_none() {
            self.processed = true;
        }
        self.table.push(Vec::with_capacity(self.columns.len()));

        let device = device.unwrap_or(b"-");
        let file = file.unwrap_or(b"-");
        let mut dev_name = device.to_vec();
        if process_all && has_uuid_suffix(&dev_name) {
            if let Some(resolved) = sys::canonicalize(&dev_name) {
                dev_name = resolved;
            }
        }
        let fstype = fstype.unwrap_or(b"-");

        let (bv, iv) = field_values(&fsu, o.block_size);
        if o.total && force_fsu.is_none() {
            self.add_to_grand_total(&bv, &iv);
        }

        for col in 0..self.columns.len() {
            let c = &self.columns[col];
            let v = match c.field_type {
                FieldType::Block => bv,
                FieldType::Inode => iv,
                FieldType::Other => FieldValues::default(),
            };
            let cell: Vec<u8> = match c.field {
                Field::Source => dev_name.clone(),
                Field::Fstype => fstype.to_vec(),
                Field::Size | Field::Itotal => {
                    df_readable(false, v.total, o.human_opts, v.input_units, v.output_units)
                }
                Field::Used | Field::Iused => df_readable(
                    v.negate_used,
                    v.used,
                    o.human_opts,
                    v.input_units,
                    v.output_units,
                ),
                Field::Avail | Field::Iavail => df_readable(
                    v.negate_available,
                    v.available,
                    o.human_opts,
                    v.input_units,
                    v.output_units,
                ),
                Field::Pcent | Field::Ipcent => percent(&v),
                Field::File => file.to_vec(),
                Field::Target => mount_point.unwrap_or_default().to_vec(),
            };
            self.push_cell(col, cell);
        }
    }

    /// 合計に加える (`add_to_grand_total`)。
    fn add_to_grand_total(&mut self, bv: &FieldValues, iv: &FieldValues) {
        let g = &mut self.grand;
        if known_value(iv.total) {
            g.files = g.files.wrapping_add(iv.total);
        }
        if known_value(iv.available) {
            g.ffree = g.ffree.wrapping_add(iv.available);
        }
        if known_value(bv.total) {
            g.blocks = g.blocks.wrapping_add(bv.input_units.wrapping_mul(bv.total));
        }
        if known_value(bv.available_to_root) {
            g.bfree = g
                .bfree
                .wrapping_add(bv.input_units.wrapping_mul(bv.available_to_root));
        }
        if known_value(bv.available) {
            add_uint_with_neg_flag(
                &mut g.bavail,
                &mut g.bavail_top_bit_set,
                bv.input_units.wrapping_mul(bv.available),
                bv.negate_available,
            );
        }
    }

    /// 合計の行。
    pub fn total_row(&mut self) {
        let target: &[u8] = if self.field_used(Field::Source) {
            b"-"
        } else {
            b"total"
        };
        let grand = self.grand;
        self.get_dev(
            Some(b"total"),
            Some(target),
            None,
            None,
            None,
            false,
            false,
            Some(grand),
            false,
        );
    }

    /// 装置の名前の絶対パスの正規形 (正規化できないか絶対パスでなければ `None`)。
    fn canonical_devname(&mut self, devname: &[u8]) -> Option<Vec<u8>> {
        if let Some(c) = self.canon_cache.get(devname) {
            return c.clone();
        }
        let c = sys::canonicalize(devname).filter(|c| sys::is_absolute(c));
        self.canon_cache.insert(devname.to_vec(), c.clone());
        c
    }

    /// `mount` の最後の項目の装置名 (`last_device_for_mount`)。
    fn last_device_for_mount(&mut self, mount: &[u8]) -> Option<Vec<u8>> {
        let le = self
            .mount_list
            .iter()
            .rev()
            .find(|me| me.mountdir == mount)?;
        let devname = le.devname.clone();
        Some(self.canonical_devname(&devname).unwrap_or(devname))
    }

    /// 装置ファイルの引数 (`get_device`)。マウントされていれば表示して真を返す。
    fn get_device(&mut self, device: &[u8]) -> bool {
        let file = device;
        let resolved = sys::canonicalize(device).filter(|r| sys::is_absolute(r));
        let device = resolved.as_deref().unwrap_or(device);
        let mut best_match: Option<usize> = None;
        let mut best_match_accessible = false;
        let mut eclipsed_device = false;
        let mut best_match_len = usize::MAX;
        for i in 0..self.mount_list.len() {
            let me_devname = self.mount_list[i].devname.clone();
            let devname = self.canonical_devname(&me_devname).unwrap_or(me_devname);
            if device != devname {
                continue;
            }
            let mountdir = self.mount_list[i].mountdir.clone();
            let last_device = self.last_device_for_mount(&mountdir);
            eclipsed_device = last_device.as_deref().is_some_and(|l| l != devname);
            let me = &self.mount_list[i];
            let len = me.mountdir.len();
            if !eclipsed_device && (!best_match_accessible || len < best_match_len) {
                let mut this_accessible = false;
                if sys::stat(&me.mountdir).is_ok() {
                    best_match_accessible = true;
                    this_accessible = true;
                }
                if this_accessible || (!best_match_accessible && len < best_match_len) {
                    best_match = Some(i);
                    if len == 1 {
                        break;
                    }
                    best_match_len = len;
                }
            }
        }
        if let Some(i) = best_match {
            let me = self.mount_list[i].clone();
            self.get_dev(
                Some(&me.devname),
                Some(&me.mountdir),
                Some(file),
                None,
                Some(&me.fstype),
                me.dummy,
                me.remote,
                None,
                false,
            );
            true
        } else if eclipsed_device {
            let msg = format!(
                "cannot access {}: over-mounted by another device",
                shell_quote(file, Style::Always, self.utf8)
            );
            self.error(&msg);
            true
        } else {
            false
        }
    }

    /// ファイル・ディレクトリの引数 (`get_point`)。
    fn get_point(&mut self, point: &[u8], statp: &Stat) {
        let mut best_match: Option<usize> = None;
        if let Some(resolved) = sys::canonicalize(point).filter(|r| r.first() == Some(&b'/')) {
            let resolved_len = resolved.len();
            let mut best_match_len = 0;
            for (i, me) in self.mount_list.iter().enumerate() {
                let best_dummy = best_match.is_some_and(|b| self.mount_list[b].dummy);
                if me.fstype != b"lofs" && (best_match.is_none() || best_dummy || !me.dummy) {
                    let len = me.mountdir.len();
                    if best_match_len <= len
                        && len <= resolved_len
                        && (len == 1
                            || ((len == resolved_len || resolved[len] == b'/')
                                && me.mountdir[..] == resolved[..len]))
                    {
                        best_match = Some(i);
                        best_match_len = len;
                    }
                }
            }
        }
        if let Some(b) = best_match {
            match sys::stat(&self.mount_list[b].mountdir) {
                Ok(st) if st.dev == statp.dev => {}
                _ => best_match = None,
            }
        }

        if best_match.is_none() {
            for i in 0..self.mount_list.len() {
                if self.mount_list[i].dev == DEV_UNKNOWN {
                    match sys::stat(&self.mount_list[i].mountdir) {
                        Ok(st) => self.mount_list[i].dev = st.dev,
                        Err(e) => {
                            // I/O エラーだけを報告する (隠れたマウント先は報告しない)
                            if sys::is_eio(&e) {
                                let msg = format!(
                                    "{}: {}",
                                    self.quotef(&self.mount_list[i].mountdir),
                                    io_error_message(&e)
                                );
                                self.error(&msg);
                            }
                            self.mount_list[i].dev = DEV_BOGUS;
                        }
                    }
                }
                let me = &self.mount_list[i];
                let best_dummy = best_match.is_some_and(|b| self.mount_list[b].dummy);
                if statp.dev == me.dev
                    && me.fstype != b"lofs"
                    && (best_match.is_none() || best_dummy || !me.dummy)
                {
                    // 正しくない mtab の項目を飛ばす
                    match sys::stat(&me.mountdir) {
                        Ok(st) if st.dev == me.dev => best_match = Some(i),
                        _ => self.mount_list[i].dev = DEV_BOGUS,
                    }
                }
            }
        }

        if let Some(b) = best_match {
            let me = self.mount_list[b].clone();
            self.get_dev(
                Some(&me.devname),
                Some(&me.mountdir),
                Some(point),
                Some(point),
                Some(&me.fstype),
                me.dummy,
                me.remote,
                None,
                false,
            );
        } else {
            // マウントの項目が見つからなければ、マウント先を探して分かる範囲で表示する
            let utf8 = self.utf8;
            let mut msgs = Vec::new();
            let mp = sys::find_mount_point(point, statp, utf8, &mut |m| msgs.push(m));
            for m in msgs {
                fsh_common::report_error("df", m);
            }
            if let Some(mp) = mp {
                self.get_dev(
                    None,
                    Some(&mp),
                    Some(point),
                    None,
                    None,
                    false,
                    false,
                    None,
                    false,
                );
            }
        }
    }

    /// 引数の 1 つ (`get_entry`)。
    pub fn get_entry(&mut self, name: &[u8], statp: &Stat) {
        if statp.is_device && self.get_device(name) {
            return;
        }
        self.get_point(name, statp);
    }

    /// すべてのマウント (`get_all_entries`)。
    pub fn get_all_entries(&mut self) {
        self.filter_mount_list(self.o.show_all);
        for i in 0..self.mount_list.len() {
            let me = self.mount_list[i].clone();
            self.get_dev(
                Some(&me.devname),
                Some(&me.mountdir),
                None,
                None,
                Some(&me.fstype),
                me.dummy,
                me.remote,
                None,
                true,
            );
        }
    }

    /// 引数を処理する前の印 (`show_listed_fs = true`)。
    pub fn set_show_listed(&mut self) {
        self.show_listed = true;
    }

    /// 表を書き出す (`print_table`)。
    pub fn print_table(&self, out: &mut Vec<u8>) {
        let last = self.columns.len().saturating_sub(1);
        for row in &self.table {
            for (col, cell) in row.iter().enumerate() {
                if col != 0 {
                    out.push(b' ');
                }
                let c = &self.columns[col];
                let flags = if col == last { width::NO_RIGHT_PAD } else { 0 };
                // 揃えられなければ (不正な UTF-8) そのまま出す (GNU と同じ)
                if width::ambsalign(out, cell, c.width, c.align, flags, self.utf8).is_none() {
                    out.extend_from_slice(cell);
                }
            }
            out.push(b'\n');
        }
    }
}

/// UTF-8 の先頭の 1 文字 (不正・途中で切れていれば `None`)。
fn decode_char(s: &[u8]) -> Option<(char, usize)> {
    let len = match s[0] {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let t = std::str::from_utf8(s.get(..len)?).ok()?;
    t.chars().next().map(|c| (c, len))
}

/// `-t` で選んだ型か (`selected_fstype`)。
fn selected_fstype(o: &Options, fstype: Option<&[u8]>) -> bool {
    match fstype {
        Some(t) if !o.select.is_empty() => o.select.iter().any(|s| s == t),
        _ => true,
    }
}

/// `-x` で除いた型か (`excluded_fstype`)。
fn excluded_fstype(o: &Options, fstype: Option<&[u8]>) -> bool {
    match fstype {
        Some(t) => o.exclude.iter().any(|s| s == t),
        None => false,
    }
}

/// ブロックと i ノードの値 (`get_field_values`)。
fn field_values(fsu: &FsUsage, output_block_size: u64) -> (FieldValues, FieldValues) {
    let mut iv = FieldValues {
        input_units: 1,
        output_units: 1,
        total: fsu.files,
        available: fsu.ffree,
        available_to_root: fsu.ffree,
        negate_available: false,
        used: u64::MAX,
        negate_used: false,
    };
    if known_value(iv.total) && known_value(iv.available_to_root) {
        iv.used = iv.total.wrapping_sub(iv.available_to_root);
        iv.negate_used = iv.total < iv.available_to_root;
    }
    let mut bv = FieldValues {
        input_units: fsu.blocksize,
        output_units: output_block_size,
        total: fsu.blocks,
        available: fsu.bavail,
        available_to_root: fsu.bfree,
        negate_available: fsu.bavail_top_bit_set && known_value(fsu.bavail),
        used: u64::MAX,
        negate_used: false,
    };
    if known_value(bv.total) && known_value(bv.available_to_root) {
        bv.used = bv.total.wrapping_sub(bv.available_to_root);
        bv.negate_used = bv.total < bv.available_to_root;
    }
    (bv, iv)
}

/// `df_readable`: 負の値 (2 の補数) と不明な値 (`-`) を扱う `human_readable`。
fn df_readable(negative: bool, n: u64, opts: u32, input_units: u64, output_units: u64) -> Vec<u8> {
    if !known_value(n) && !negative {
        return b"-".to_vec();
    }
    let v = if negative { n.wrapping_neg() } else { n };
    let s = human::human_readable(v, opts, input_units, output_units);
    let mut out = Vec::with_capacity(s.len() + 1);
    if negative {
        out.push(b'-');
    }
    out.extend_from_slice(s.as_bytes());
    out
}

/// 使用率の列 (切り上げ。計算できなければ `-`)。
fn percent(v: &FieldValues) -> Vec<u8> {
    let mut pct: f64 = -1.0;
    if !known_value(v.used) || !known_value(v.available) {
    } else if !v.negate_used
        && v.used <= u64::MAX / 100
        && v.used.wrapping_add(v.available) != 0
        && (v.used.wrapping_add(v.available) < v.used) == v.negate_available
    {
        let u100 = v.used * 100;
        let nonroot_total = v.used.wrapping_add(v.available);
        pct = (u100 / nonroot_total + u64::from(u100 % nonroot_total != 0)) as f64;
    } else {
        // 整数で簡単に計算できなければ浮動小数点で計算する (GNU と同じ)
        let u = if v.negate_used {
            -(v.used.wrapping_neg() as f64)
        } else {
            v.used as f64
        };
        let a = if v.negate_available {
            -(v.available.wrapping_neg() as f64)
        } else {
            v.available as f64
        };
        let nonroot_total = u + a;
        if nonroot_total != 0.0 {
            pct = u * 100.0 / nonroot_total;
            // `long int lipct = pct` (x86-64 では範囲外と NaN は LONG_MIN)
            let lo = i64::MIN as f64;
            let lipct = if (lo..-lo).contains(&pct) {
                pct as i64
            } else {
                i64::MIN
            };
            let ipct = lipct as f64;
            if ipct - 1.0 < pct && pct <= ipct + 1.0 {
                pct = ipct + if ipct < pct { 1.0 } else { 0.0 };
            }
        }
    }
    if 0.0 <= pct {
        format!("{pct:.0}%").into_bytes()
    } else {
        b"-".to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percents() {
        let v = |used, available| FieldValues {
            used,
            available,
            ..FieldValues::default()
        };
        assert_eq!(percent(&v(0, 0)), b"-");
        assert_eq!(percent(&v(0, 10)), b"0%");
        assert_eq!(percent(&v(1, 199)), b"1%");
        assert_eq!(percent(&v(416192, 29188)), b"94%");
        assert_eq!(percent(&v(u64::MAX, 1)), b"-");
        // 負の空き
        let mut x = v(100, 50u64.wrapping_neg());
        x.negate_available = true;
        assert_eq!(percent(&x), b"200%");
    }

    #[test]
    fn readable() {
        assert_eq!(df_readable(false, u64::MAX, 0, 1, 1), b"-");
        assert_eq!(df_readable(true, 5u64.wrapping_neg(), 0, 1024, 1024), b"-5");
        assert_eq!(df_readable(false, 3, 0, 4096, 1024), b"12");
    }

    #[test]
    fn uuid_suffix() {
        assert!(has_uuid_suffix(
            b"/dev/disk/by-uuid/828fc648-9f30-43d8-a0b1-f7196a2edb66"
        ));
        assert!(!has_uuid_suffix(b"828fc648-9f30-43d8-a0b1-f7196a2edb66"));
        assert!(!has_uuid_suffix(b"/dev/sda1"));
    }

    #[test]
    fn neg_flag_add() {
        let (mut d, mut n) = (10u64, false);
        add_uint_with_neg_flag(&mut d, &mut n, 3u64.wrapping_neg(), true);
        assert_eq!((d, n), (7, false));
        add_uint_with_neg_flag(&mut d, &mut n, 20u64.wrapping_neg(), true);
        assert_eq!((d, n), (13u64.wrapping_neg(), true));
    }
}
