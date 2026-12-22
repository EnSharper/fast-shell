//! 日時の文字列の解釈 (gnulib の `parse-datetime.y` の移植。`date -d`・`date -f`・`touch -d` の
//! 文法)。
//!
//! 字句解析 (`yylex`)・単語の表・意味動作・`parse_datetime_body` は GNU のコードをそのまま移植し、
//! 構文解析は Bison が `parse-datetime.y` から生成した LALR(1) の表 (gnulib の
//! `parse-datetime.c`。31 個の shift/reduce 衝突の解決を含む) と同じ表で駆動する。`--debug` の
//! 出力 (`date: parsed date part: ...` 等) も GNU と同じ文面で標準エラーに書く。
//!
//! シングルスレッド専用 (TZ 環境変数を書き換え、`--debug` の出力は標準エラーに直接書く)。
//! gnulib の `--debug` の接頭辞は `date: ` 固定だが、ここでは呼び出し側がプログラム名を渡す。
//!
//! 地方時の変換は [`super::tm`] (gnulib の `time_rz.c`) を使い、`TZ="..."` で始まる文字列では
//! そのタイムゾーンで解釈する。

use std::borrow::Cow;
use std::cell::Cell;

use super::tm::{getenv_tz, localtime_rz, mktime_z, Tm, Tz, Zone};
use super::Timespec;
use crate::ctype::is_space;
use crate::strftime;

/// 整数と、その文字列の桁数 (`textint`)。
#[derive(Clone, Copy, Debug, Default)]
struct TextInt {
    /// 負なら 1、それ以外は 0。`bool` にすると詰め物のバイトができ、構文解析での [`Val`] の複製が
    /// 重なり合う読み書きになって遅い (ストアフォワーディングの失敗)。
    negative: i64,
    value: i64,
    digits: i64,
}

/// 相対的な時間 (`relative_time`)。
#[derive(Clone, Copy, Debug, Default)]
struct RelTime {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minutes: i64,
    seconds: i64,
    ns: i32,
}

/// 意味値 (Bison の `YYSTYPE`。共用体の代わりに全部のフィールドを持つ)。
#[derive(Clone, Copy, Debug, Default)]
struct Val {
    intval: i64,
    textint: TextInt,
    timespec: Timespec,
    rel: RelTime,
}

// 字句の番号 (Bison の `yytokentype`)
const T_AGO: i32 = 258;
const T_DST: i32 = 259;
const T_YEAR_UNIT: i32 = 260;
const T_MONTH_UNIT: i32 = 261;
const T_HOUR_UNIT: i32 = 262;
const T_MINUTE_UNIT: i32 = 263;
const T_SEC_UNIT: i32 = 264;
const T_DAY_UNIT: i32 = 265;
const T_DAY_SHIFT: i32 = 266;
const T_DAY: i32 = 267;
const T_DAYZONE: i32 = 268;
const T_LOCAL_ZONE: i32 = 269;
const T_MERIDIAN: i32 = 270;
const T_MONTH: i32 = 271;
const T_ORDINAL: i32 = 272;
const T_ZONE: i32 = 273;
const T_SNUMBER: i32 = 274;
const T_UNUMBER: i32 = 275;
const T_SDECIMAL_NUMBER: i32 = 276;
const T_UDECIMAL_NUMBER: i32 = 277;

const MER_AM: i32 = 0;
const MER_PM: i32 = 1;
const MER24: i32 = 2;

const BILLION: i64 = 1_000_000_000;

/// `time_t` に収まるか (`time_overflow` の否定。i686 の Linux は 32 ビット)。
fn time_fits(v: i64) -> bool {
    (super::TIME_T_MIN..=super::TIME_T_MAX).contains(&v)
}

const fn hour(x: i32) -> i32 {
    60 * 60 * x
}

/// 単語の表の 1 項目 (`table`)。
struct Entry {
    name: &'static [u8],
    ty: i32,
    value: i32,
}

const fn e(name: &'static [u8], ty: i32, value: i32) -> Entry {
    Entry { name, ty, value }
}

static MERIDIAN_TABLE: [Entry; 4] = [
    e(b"AM", T_MERIDIAN, MER_AM),
    e(b"A.M.", T_MERIDIAN, MER_AM),
    e(b"PM", T_MERIDIAN, MER_PM),
    e(b"P.M.", T_MERIDIAN, MER_PM),
];

static MONTH_AND_DAY_TABLE: [Entry; 24] = [
    e(b"JANUARY", T_MONTH, 1),
    e(b"FEBRUARY", T_MONTH, 2),
    e(b"MARCH", T_MONTH, 3),
    e(b"APRIL", T_MONTH, 4),
    e(b"MAY", T_MONTH, 5),
    e(b"JUNE", T_MONTH, 6),
    e(b"JULY", T_MONTH, 7),
    e(b"AUGUST", T_MONTH, 8),
    e(b"SEPTEMBER", T_MONTH, 9),
    e(b"SEPT", T_MONTH, 9),
    e(b"OCTOBER", T_MONTH, 10),
    e(b"NOVEMBER", T_MONTH, 11),
    e(b"DECEMBER", T_MONTH, 12),
    e(b"SUNDAY", T_DAY, 0),
    e(b"MONDAY", T_DAY, 1),
    e(b"TUESDAY", T_DAY, 2),
    e(b"TUES", T_DAY, 2),
    e(b"WEDNESDAY", T_DAY, 3),
    e(b"WEDNES", T_DAY, 3),
    e(b"THURSDAY", T_DAY, 4),
    e(b"THUR", T_DAY, 4),
    e(b"THURS", T_DAY, 4),
    e(b"FRIDAY", T_DAY, 5),
    e(b"SATURDAY", T_DAY, 6),
];

static TIME_UNITS_TABLE: [Entry; 10] = [
    e(b"YEAR", T_YEAR_UNIT, 1),
    e(b"MONTH", T_MONTH_UNIT, 1),
    e(b"FORTNIGHT", T_DAY_UNIT, 14),
    e(b"WEEK", T_DAY_UNIT, 7),
    e(b"DAY", T_DAY_UNIT, 1),
    e(b"HOUR", T_HOUR_UNIT, 1),
    e(b"MINUTE", T_MINUTE_UNIT, 1),
    e(b"MIN", T_MINUTE_UNIT, 1),
    e(b"SECOND", T_SEC_UNIT, 1),
    e(b"SEC", T_SEC_UNIT, 1),
];

static RELATIVE_TIME_TABLE: [Entry; 20] = [
    e(b"TOMORROW", T_DAY_SHIFT, 1),
    e(b"YESTERDAY", T_DAY_SHIFT, -1),
    e(b"TODAY", T_DAY_SHIFT, 0),
    e(b"NOW", T_DAY_SHIFT, 0),
    e(b"LAST", T_ORDINAL, -1),
    e(b"THIS", T_ORDINAL, 0),
    e(b"NEXT", T_ORDINAL, 1),
    e(b"FIRST", T_ORDINAL, 1),
    e(b"THIRD", T_ORDINAL, 3),
    e(b"FOURTH", T_ORDINAL, 4),
    e(b"FIFTH", T_ORDINAL, 5),
    e(b"SIXTH", T_ORDINAL, 6),
    e(b"SEVENTH", T_ORDINAL, 7),
    e(b"EIGHTH", T_ORDINAL, 8),
    e(b"NINTH", T_ORDINAL, 9),
    e(b"TENTH", T_ORDINAL, 10),
    e(b"ELEVENTH", T_ORDINAL, 11),
    e(b"TWELFTH", T_ORDINAL, 12),
    e(b"AGO", T_AGO, -1),
    e(b"HENCE", T_AGO, 1),
];

static UNIVERSAL_TIME_ZONE_TABLE: [Entry; 3] = [
    e(b"GMT", T_ZONE, hour(0)),
    e(b"UT", T_ZONE, hour(0)),
    e(b"UTC", T_ZONE, hour(0)),
];

static TIME_ZONE_TABLE: [Entry; 47] = [
    e(b"WET", T_ZONE, hour(0)),
    e(b"WEST", T_DAYZONE, hour(0)),
    e(b"BST", T_DAYZONE, hour(0)),
    e(b"ART", T_ZONE, -hour(3)),
    e(b"BRT", T_ZONE, -hour(3)),
    e(b"BRST", T_DAYZONE, -hour(3)),
    e(b"NST", T_ZONE, -(hour(3) + 30 * 60)),
    e(b"NDT", T_DAYZONE, -(hour(3) + 30 * 60)),
    e(b"AST", T_ZONE, -hour(4)),
    e(b"ADT", T_DAYZONE, -hour(4)),
    e(b"CLT", T_ZONE, -hour(4)),
    e(b"CLST", T_DAYZONE, -hour(4)),
    e(b"EST", T_ZONE, -hour(5)),
    e(b"EDT", T_DAYZONE, -hour(5)),
    e(b"CST", T_ZONE, -hour(6)),
    e(b"CDT", T_DAYZONE, -hour(6)),
    e(b"MST", T_ZONE, -hour(7)),
    e(b"MDT", T_DAYZONE, -hour(7)),
    e(b"PST", T_ZONE, -hour(8)),
    e(b"PDT", T_DAYZONE, -hour(8)),
    e(b"AKST", T_ZONE, -hour(9)),
    e(b"AKDT", T_DAYZONE, -hour(9)),
    e(b"HST", T_ZONE, -hour(10)),
    e(b"HAST", T_ZONE, -hour(10)),
    e(b"HADT", T_DAYZONE, -hour(10)),
    e(b"SST", T_ZONE, -hour(12)),
    e(b"WAT", T_ZONE, hour(1)),
    e(b"CET", T_ZONE, hour(1)),
    e(b"CEST", T_DAYZONE, hour(1)),
    e(b"MET", T_ZONE, hour(1)),
    e(b"MEZ", T_ZONE, hour(1)),
    e(b"MEST", T_DAYZONE, hour(1)),
    e(b"MESZ", T_DAYZONE, hour(1)),
    e(b"EET", T_ZONE, hour(2)),
    e(b"EEST", T_DAYZONE, hour(2)),
    e(b"CAT", T_ZONE, hour(2)),
    e(b"SAST", T_ZONE, hour(2)),
    e(b"EAT", T_ZONE, hour(3)),
    e(b"MSK", T_ZONE, hour(3)),
    e(b"MSD", T_DAYZONE, hour(3)),
    e(b"IST", T_ZONE, hour(5) + 30 * 60),
    e(b"SGT", T_ZONE, hour(8)),
    e(b"KST", T_ZONE, hour(9)),
    e(b"JST", T_ZONE, hour(9)),
    e(b"GST", T_ZONE, hour(10)),
    e(b"NZST", T_ZONE, hour(12)),
    e(b"NZDT", T_DAYZONE, hour(12)),
];

static MILITARY_TABLE: [Entry; 26] = [
    e(b"A", T_ZONE, hour(1)),
    e(b"B", T_ZONE, hour(2)),
    e(b"C", T_ZONE, hour(3)),
    e(b"D", T_ZONE, hour(4)),
    e(b"E", T_ZONE, hour(5)),
    e(b"F", T_ZONE, hour(6)),
    e(b"G", T_ZONE, hour(7)),
    e(b"H", T_ZONE, hour(8)),
    e(b"I", T_ZONE, hour(9)),
    e(b"J", b'J' as i32, 0),
    e(b"K", T_ZONE, hour(10)),
    e(b"L", T_ZONE, hour(11)),
    e(b"M", T_ZONE, hour(12)),
    e(b"N", T_ZONE, -hour(1)),
    e(b"O", T_ZONE, -hour(2)),
    e(b"P", T_ZONE, -hour(3)),
    e(b"Q", T_ZONE, -hour(4)),
    e(b"R", T_ZONE, -hour(5)),
    e(b"S", T_ZONE, -hour(6)),
    e(b"T", b'T' as i32, 0),
    e(b"U", T_ZONE, -hour(8)),
    e(b"V", T_ZONE, -hour(9)),
    e(b"W", T_ZONE, -hour(10)),
    e(b"X", T_ZONE, -hour(11)),
    e(b"Y", T_ZONE, -hour(12)),
    e(b"Z", T_ZONE, hour(0)),
];

// Bison が生成した表 (gnulib 9.4 の parse-datetime.c)
const YYFINAL: i32 = 12;
const YYLAST: i32 = 114;
const YYNTOKENS: i32 = 29;
const YYPACT_NINF: i8 = -91;
/// 状態のスタックの上限 (`YYMAXDEPTH`)。
const YYMAXDEPTH: usize = 20;

const PACT: [i8; 115] = [
    -14, 7, 39, -91, 37, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91,
    14, -91, 64, 47, 67, 6, 82, -4, 74, 75, -91, 76, -91, -91, -91, -91, -91, -91, -91, -91, -91,
    69, -91, 93, -91, -91, -91, -91, -91, -91, 79, 72, -91, -91, -91, -91, -91, -91, -91, -91, 26,
    -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, -91, 62, 11, 80, 81, -91,
    -91, -91, -91, -91, 83, -91, -91, 84, 85, -91, -91, -91, -91, -91, 45, 86, -12, -91, -91, -91,
    -91, 87, 18, -91, -91, 88, 89, 78, -91, 59, -91, -91, 18, 91,
];
const DEFACT: [i8; 115] = [
    5, 0, 0, 2, 3, 86, 88, 85, 87, 4, 83, 84, 1, 57, 60, 66, 69, 74, 63, 82, 38, 36, 29, 0, 0, 31,
    0, 89, 0, 0, 10, 32, 6, 7, 17, 8, 22, 9, 11, 13, 12, 50, 14, 53, 75, 54, 15, 16, 39, 30, 0, 46,
    55, 58, 64, 67, 70, 61, 40, 37, 91, 33, 76, 77, 79, 80, 81, 78, 56, 59, 65, 68, 71, 62, 41, 19,
    48, 91, 0, 0, 23, 90, 72, 73, 34, 0, 52, 45, 0, 0, 35, 44, 49, 51, 28, 26, 42, 0, 18, 47, 92,
    20, 91, 0, 24, 27, 0, 0, 26, 43, 26, 21, 25, 0, 26,
];
const PGOTO: [i8; 26] = [
    -91, -91, -91, -91, -91, -91, -91, -91, 17, -28, -27, -91, -91, -91, -91, -91, -91, -91, 38,
    -91, -91, -91, -90, -91, -91, 46,
];
const DEFGOTO: [i8; 26] = [
    0, 2, 3, 4, 32, 33, 34, 35, 36, 104, 105, 37, 38, 39, 40, 41, 42, 43, 44, 45, 9, 10, 11, 46,
    47, 94,
];
const TABLE: [i8; 115] = [
    80, 68, 69, 70, 71, 72, 73, 102, 74, 1, 59, 75, 76, 108, 107, 77, 62, 63, 64, 65, 66, 67, 78,
    114, 79, 60, 5, 6, 7, 8, 93, 62, 63, 64, 65, 66, 67, 89, 6, 12, 8, 48, 13, 14, 15, 16, 17, 18,
    19, 20, 21, 22, 89, 23, 24, 25, 26, 27, 28, 29, 101, 30, 31, 61, 102, 81, 50, 51, 49, 84, 80,
    103, 52, 53, 54, 55, 56, 57, 102, 58, 112, 91, 92, 82, 83, 113, 112, 62, 63, 64, 65, 66, 67,
    111, 85, 26, 86, 102, 87, 88, 95, 96, 98, 97, 99, 100, 90, 0, 109, 110, 102, 0, 0, 89, 106,
];
const CHECK: [i8; 115] = [
    27, 5, 6, 7, 8, 9, 10, 19, 12, 23, 4, 15, 16, 103, 26, 19, 5, 6, 7, 8, 9, 10, 26, 113, 28, 19,
    19, 20, 21, 22, 19, 5, 6, 7, 8, 9, 10, 26, 20, 0, 22, 27, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14,
    26, 16, 17, 18, 19, 20, 21, 22, 15, 24, 25, 25, 19, 27, 19, 20, 4, 31, 97, 26, 5, 6, 7, 8, 9,
    10, 19, 12, 108, 19, 20, 9, 9, 26, 114, 5, 6, 7, 8, 9, 10, 15, 25, 19, 3, 19, 19, 27, 20, 20,
    85, 20, 20, 20, 60, -1, 20, 20, 19, -1, -1, 26, 28,
];
const R1: [i8; 93] = [
    0, 29, 30, 30, 31, 32, 32, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 34, 35, 36, 36, 36, 36, 37,
    37, 37, 38, 38, 39, 40, 40, 41, 41, 41, 41, 41, 41, 41, 42, 42, 42, 42, 43, 43, 43, 43, 43, 43,
    43, 43, 43, 44, 45, 45, 45, 46, 46, 46, 46, 46, 46, 46, 46, 46, 46, 46, 46, 46, 46, 46, 46, 46,
    46, 46, 46, 46, 47, 47, 47, 47, 47, 47, 48, 49, 49, 50, 50, 51, 51, 52, 53, 54, 54,
];
const R2: [i8; 93] = [
    0, 2, 1, 1, 2, 0, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 3, 2, 4, 6, 1, 2, 4, 6, 0, 1, 2, 1, 2, 1,
    1, 2, 2, 3, 1, 2, 1, 2, 2, 2, 3, 5, 3, 3, 2, 4, 2, 3, 1, 3, 2, 1, 1, 2, 2, 1, 2, 2, 1, 2, 2, 1,
    2, 2, 1, 2, 2, 1, 2, 2, 2, 2, 1, 1, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 2, 0, 2,
];

/// 地方のタイムゾーンの略称の表の 1 項目 (`local_time_zone_table`)。
#[derive(Clone, Debug)]
struct LocalZone {
    name: Zone,
    isdst: i32,
}

/// 字句の単語 (`yylex` の `buff`。GNU と同じく [`Word::MAX`] バイトを超える分は捨てる)。
#[derive(Default)]
struct Word {
    buf: [u8; Word::MAX],
    len: usize,
}

impl Word {
    const MAX: usize = 19;

    fn push(&mut self, c: u8) {
        if let Some(b) = self.buf.get_mut(self.len) {
            *b = c;
            self.len += 1;
        }
    }

    fn get(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    fn remove_periods(&mut self) {
        let old = std::mem::take(self);
        old.get()
            .iter()
            .filter(|&&b| b != b'.')
            .for_each(|&b| self.push(b));
    }
}

/// `table` から `word` を探し、(字句, 値) を返す。
fn lookup(table: &[Entry], word: &[u8]) -> Option<(i32, i32)> {
    // 最初の 1 文字で候補を絞る (表の項目ごとに memcmp を呼ばない)
    let first = word.first()?;
    table
        .iter()
        .find(|t| t.name.first() == Some(first) && t.name == word)
        .map(|t| (t.ty, t.value))
}

/// 解析の状態 (`parser_control`)。
struct Pc<'a> {
    input: &'a [u8],
    /// `input` の読む位置 (末尾の NUL を読んだ後は `input.len() + 1`)。
    pos: usize,
    day_ordinal: i64,
    day_number: i32,
    local_isdst: i32,
    time_zone: i32,
    meridian: i32,
    year: TextInt,
    month: i64,
    day: i64,
    hour: i64,
    minutes: i64,
    seconds: Timespec,
    rel: RelTime,
    timespec_seen: bool,
    rels_seen: bool,
    dates_seen: i64,
    days_seen: i64,
    j_zones_seen: i64,
    local_zones_seen: i64,
    dsts_seen: i64,
    times_seen: i64,
    zones_seen: i64,
    year_seen: bool,
    debug: bool,
    /// `--debug` の出力の接頭辞 (プログラム名)。
    prog: &'a str,
    debug_dates_seen: bool,
    debug_days_seen: bool,
    debug_local_zones_seen: bool,
    debug_times_seen: bool,
    debug_zones_seen: bool,
    debug_year_seen: bool,
    debug_ordinal_day_seen: bool,
    /// 今の略称と、夏時間かどうかの異なる略称 (あれば)。
    local_time_zone_table: [Option<LocalZone>; 2],
}

/// `dbg_printf`: `prog: ` を付けて標準エラーに書く (gnulib は `date: ` 固定)。
fn dbg(prog: &str, msg: &[u8]) {
    let mut line = Vec::with_capacity(prog.len() + 2 + msg.len());
    line.extend_from_slice(prog.as_bytes());
    line.extend_from_slice(b": ");
    line.extend_from_slice(msg);
    crate::closeout::write_stderr(&line);
}

/// `time_zone_str`: `+09`・`-03:30`・`+05:45:30`。
fn time_zone_str(time_zone: i32) -> String {
    let sign = if time_zone < 0 { '-' } else { '+' };
    let h = (time_zone / 3600).unsigned_abs();
    let mut s = format!("{sign}{h:02}");
    let off = (time_zone % 3600).unsigned_abs();
    if off != 0 {
        let (mm, ss) = (off / 60, off % 60);
        s.push_str(&format!(":{mm:02}"));
        if ss != 0 {
            s.push_str(&format!(":{ss:02}"));
        }
    }
    s
}

/// `tm_year_str`: 年 - 1900 を年の文字列にする。
fn tm_year_str(tm_year: i32) -> String {
    let a = (tm_year / 100 + 19).unsigned_abs();
    let b = (tm_year % 100).unsigned_abs();
    if -1900 <= tm_year {
        format!("{a:02}{b:02}")
    } else {
        format!("-{a:02}{b:02}")
    }
}

impl Pc<'_> {
    /// `str_days`: `last wed`・`this tues`・`thu` など。
    fn str_days(&self) -> String {
        const ORDINALS: [&str; 14] = [
            "last",
            "this",
            "next/first",
            "(SECOND)",
            "third",
            "fourth",
            "fifth",
            "sixth",
            "seventh",
            "eight",
            "ninth",
            "tenth",
            "eleventh",
            "twelfth",
        ];
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        let mut s = String::new();
        if self.debug_ordinal_day_seen {
            if (-1..=12).contains(&self.day_ordinal) {
                s.push_str(ORDINALS[(self.day_ordinal + 1) as usize]);
            } else {
                s.push_str(&self.day_ordinal.to_string());
            }
        }
        if (0..=6).contains(&self.day_number) {
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(DAYS[self.day_number as usize]);
        }
        s
    }

    /// `debug_print_current_time`。
    fn debug_print_current_time(&mut self, item: &str) {
        if !self.debug {
            return;
        }
        let mut s = format!("parsed {item} part: ");
        let mut space = false;
        if self.dates_seen != 0 && !self.debug_dates_seen {
            s.push_str(&format!(
                "(Y-M-D) {:04}-{:02}-{:02}",
                self.year.value, self.month, self.day
            ));
            self.debug_dates_seen = true;
            space = true;
        }
        if self.year_seen != self.debug_year_seen {
            if space {
                s.push(' ');
            }
            s.push_str(&format!("year: {:04}", self.year.value));
            self.debug_year_seen = self.year_seen;
            space = true;
        }
        if self.times_seen != 0 && !self.debug_times_seen {
            if space {
                s.push(' ');
            }
            s.push_str(&format!(
                "{:02}:{:02}:{:02}",
                self.hour, self.minutes, self.seconds.sec
            ));
            if self.seconds.nsec != 0 {
                s.push_str(&format!(".{:09}", self.seconds.nsec));
            }
            if self.meridian == MER_PM {
                s.push_str("pm");
            }
            self.debug_times_seen = true;
            space = true;
        }
        if self.days_seen != 0 && !self.debug_days_seen {
            if space {
                s.push(' ');
            }
            s.push_str(&format!(
                "{} (day ordinal={} number={})",
                self.str_days(),
                self.day_ordinal,
                self.day_number
            ));
            self.debug_days_seen = true;
            space = true;
        }
        if self.local_zones_seen != 0 && !self.debug_local_zones_seen {
            if space {
                s.push(' ');
            }
            s.push_str(&format!(
                "isdst={}{}",
                self.local_isdst,
                if self.dsts_seen != 0 { " DST" } else { "" }
            ));
            self.debug_local_zones_seen = true;
            space = true;
        }
        if self.zones_seen != 0 && !self.debug_zones_seen {
            if space {
                s.push(' ');
            }
            s.push_str(&format!("UTC{}", time_zone_str(self.time_zone)));
            self.debug_zones_seen = true;
            space = true;
        }
        if self.timespec_seen {
            if space {
                s.push(' ');
            }
            s.push_str(&format!("number of seconds: {}", self.seconds.sec));
        }
        s.push('\n');
        dbg(self.prog, s.as_bytes());
    }

    /// `debug_print_relative_time`。
    fn debug_print_relative_time(&self, item: &str) {
        if !self.debug {
            return;
        }
        let mut s = format!("parsed {item} part: ");
        let r = &self.rel;
        if r.year == 0
            && r.month == 0
            && r.day == 0
            && r.hour == 0
            && r.minutes == 0
            && r.seconds == 0
            && r.ns == 0
        {
            s.push_str("today/this/now\n");
            dbg(self.prog, s.as_bytes());
            return;
        }
        let mut space = false;
        for (val, name) in [
            (r.year, "year(s)"),
            (r.month, "month(s)"),
            (r.day, "day(s)"),
            (r.hour, "hour(s)"),
            (r.minutes, "minutes"),
            (r.seconds, "seconds"),
            (i64::from(r.ns), "nanoseconds"),
        ] {
            if val != 0 {
                if space {
                    s.push(' ');
                }
                s.push_str(&format!("{val:+} {name}"));
                space = true;
            }
        }
        s.push('\n');
        dbg(self.prog, s.as_bytes());
    }

    /// `digits_to_date_time`。
    fn digits_to_date_time(&mut self, text_int: TextInt) {
        if self.dates_seen != 0
            && self.year.digits == 0
            && !self.rels_seen
            && (self.times_seen != 0 || 2 < text_int.digits)
        {
            self.year_seen = true;
            self.year = text_int;
        } else if 4 < text_int.digits {
            self.dates_seen += 1;
            self.day = text_int.value % 100;
            self.month = (text_int.value / 100) % 100;
            self.year.value = text_int.value / 10000;
            self.year.digits = text_int.digits - 4;
        } else {
            self.times_seen += 1;
            if text_int.digits <= 2 {
                self.hour = text_int.value;
                self.minutes = 0;
            } else {
                self.hour = text_int.value / 100;
                self.minutes = text_int.value % 100;
            }
            self.seconds = Timespec::default();
            self.meridian = MER24;
        }
    }

    /// `apply_relative_time`。桁あふれすれば偽。
    fn apply_relative_time(&mut self, rel: RelTime, factor: i32) -> bool {
        let r = &mut self.rel;
        let ok = if factor < 0 {
            let a = r.ns.checked_sub(rel.ns);
            let b = r.seconds.checked_sub(rel.seconds);
            let c = r.minutes.checked_sub(rel.minutes);
            let d = r.hour.checked_sub(rel.hour);
            let e = r.day.checked_sub(rel.day);
            let f = r.month.checked_sub(rel.month);
            let g = r.year.checked_sub(rel.year);
            match (a, b, c, d, e, f, g) {
                (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f), Some(g)) => {
                    *r = RelTime {
                        year: g,
                        month: f,
                        day: e,
                        hour: d,
                        minutes: c,
                        seconds: b,
                        ns: a,
                    };
                    true
                }
                _ => false,
            }
        } else {
            let a = r.ns.checked_add(rel.ns);
            let b = r.seconds.checked_add(rel.seconds);
            let c = r.minutes.checked_add(rel.minutes);
            let d = r.hour.checked_add(rel.hour);
            let e = r.day.checked_add(rel.day);
            let f = r.month.checked_add(rel.month);
            let g = r.year.checked_add(rel.year);
            match (a, b, c, d, e, f, g) {
                (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f), Some(g)) => {
                    *r = RelTime {
                        year: g,
                        month: f,
                        day: e,
                        hour: d,
                        minutes: c,
                        seconds: b,
                        ns: a,
                    };
                    true
                }
                _ => false,
            }
        };
        if ok {
            self.rels_seen = true;
        }
        ok
    }

    /// `set_hhmmss`。
    fn set_hhmmss(&mut self, hour: i64, minutes: i64, sec: i64, nsec: i32) {
        self.hour = hour;
        self.minutes = minutes;
        self.seconds = Timespec { sec, nsec };
    }

    /// `time_zone_hhmm`: `+HH`・`+HHMM`・`+HH:MM` を秒にする。
    fn time_zone_hhmm(&mut self, mut s: TextInt, mm: i64) -> bool {
        if s.digits <= 2 && mm < 0 {
            s.value *= 100;
        }
        let n_minutes = if mm < 0 {
            Some((s.value / 100) * 60 + s.value % 100)
        } else {
            s.value.checked_mul(60).and_then(|n| {
                if s.negative != 0 {
                    n.checked_sub(mm)
                } else {
                    n.checked_add(mm)
                }
            })
        };
        match n_minutes {
            Some(n) if (-24 * 60..=24 * 60).contains(&n) => {
                self.time_zone = (n * 60) as i32;
                true
            }
            _ => false,
        }
    }

    /// `lookup_zone`。
    fn lookup_zone(&self, name: &[u8]) -> Option<(i32, i32)> {
        if let Some(r) = lookup(&UNIVERSAL_TIME_ZONE_TABLE, name) {
            return Some(r);
        }
        if let Some(t) = self
            .local_time_zone_table
            .iter()
            .flatten()
            .find(|t| *t.name == *name)
        {
            return Some((T_LOCAL_ZONE, t.isdst));
        }
        lookup(&TIME_ZONE_TABLE, name)
    }

    /// `lookup_word`: 単語 (大文字にする) を表から探し、(字句, 値) を返す。
    fn lookup_word(&self, buff: &mut Word) -> Option<(i32, i32)> {
        buff.buf[..buff.len].make_ascii_uppercase();
        let word = buff.get();
        if let Some(r) = lookup(&MERIDIAN_TABLE, word) {
            return Some(r);
        }
        let wordlen = word.len();
        let abbrev = wordlen == 3 || (wordlen == 4 && word[3] == b'.');
        for t in &MONTH_AND_DAY_TABLE {
            let hit = if abbrev {
                t.name[..3] == word[..3]
            } else {
                t.name == word
            };
            if hit {
                return Some((t.ty, t.value));
            }
        }
        if let Some(r) = self.lookup_zone(word) {
            return Some(r);
        }
        if word == b"DST" {
            return Some((T_DST, 0));
        }
        if let Some(r) = lookup(&TIME_UNITS_TABLE, word) {
            return Some(r);
        }
        // 複数形の `S` を除いて単位の表をもう一度探す
        if word.last() == Some(&b'S') {
            if let Some(r) = lookup(&TIME_UNITS_TABLE, &word[..wordlen - 1]) {
                return Some(r);
            }
        }
        if let Some(r) = lookup(&RELATIVE_TIME_TABLE, word) {
            return Some(r);
        }
        // 軍用のタイムゾーン
        if wordlen == 1 {
            if let Some(t) = MILITARY_TABLE.iter().find(|t| t.name[0] == word[0]) {
                return Some((t.ty, t.value));
            }
        }
        // ピリオドを除いてタイムゾーンの表をもう一度探す
        if word.contains(&b'.') {
            buff.remove_periods();
            if let Some(r) = self.lookup_zone(buff.get()) {
                return Some(r);
            }
        }
        None
    }

    fn at(&self, k: usize) -> u8 {
        self.input.get(k).copied().unwrap_or(0)
    }

    /// `yylex`: 次の字句を返す。
    fn yylex(&mut self, lval: &mut Val) -> i32 {
        loop {
            while is_space(self.at(self.pos)) {
                self.pos += 1;
            }
            let mut c = self.at(self.pos);
            if c.is_ascii_digit() || c == b'-' || c == b'+' {
                let mut p = self.pos;
                let sign: i32;
                if c == b'-' || c == b'+' {
                    sign = if c == b'-' { -1 } else { 1 };
                    loop {
                        p += 1;
                        self.pos = p;
                        c = self.at(p);
                        if !is_space(c) {
                            break;
                        }
                    }
                    if !c.is_ascii_digit() {
                        // 符号を読み飛ばす
                        continue;
                    }
                } else {
                    sign = 0;
                }
                let mut value: i64 = 0;
                loop {
                    let d = i64::from(c - b'0');
                    let next = value.checked_mul(10).and_then(|v| {
                        if sign < 0 {
                            v.checked_sub(d)
                        } else {
                            v.checked_add(d)
                        }
                    });
                    // GNU は time_t で数えるので、time_t に収まらない数は字句の誤り
                    match next.filter(|&v| time_fits(v)) {
                        Some(v) => value = v,
                        None => return b'?' as i32,
                    }
                    p += 1;
                    c = self.at(p);
                    if !c.is_ascii_digit() {
                        break;
                    }
                }
                if (c == b'.' || c == b',') && self.at(p + 1).is_ascii_digit() {
                    let mut s = value;
                    // 小数部はナノ秒の精度まで
                    p += 1;
                    let mut ns = i32::from(self.at(p) - b'0');
                    p += 1;
                    for _ in 2..=9 {
                        ns *= 10;
                        if self.at(p).is_ascii_digit() {
                            ns += i32::from(self.at(p) - b'0');
                            p += 1;
                        }
                    }
                    // 余分な桁は負の無限大の方向に切り捨てる
                    if sign < 0 {
                        while self.at(p).is_ascii_digit() {
                            if self.at(p) != b'0' {
                                ns += 1;
                                break;
                            }
                            p += 1;
                        }
                    }
                    while self.at(p).is_ascii_digit() {
                        p += 1;
                    }
                    if sign < 0 && ns != 0 {
                        match s.checked_sub(1).filter(|&v| time_fits(v)) {
                            Some(v) => s = v,
                            None => return b'?' as i32,
                        }
                        ns = BILLION as i32 - ns;
                    }
                    lval.timespec = Timespec { sec: s, nsec: ns };
                    self.pos = p;
                    return if sign != 0 {
                        T_SDECIMAL_NUMBER
                    } else {
                        T_UDECIMAL_NUMBER
                    };
                }
                lval.textint = TextInt {
                    negative: i64::from(sign < 0),
                    value,
                    digits: (p - self.pos) as i64,
                };
                self.pos = p;
                return if sign != 0 { T_SNUMBER } else { T_UNUMBER };
            }

            if c.is_ascii_alphabetic() {
                let mut buff = Word::default();
                loop {
                    buff.push(c);
                    self.pos += 1;
                    c = self.at(self.pos);
                    if !(c.is_ascii_alphabetic() || c == b'.') {
                        break;
                    }
                }
                return match self.lookup_word(&mut buff) {
                    Some((ty, value)) => {
                        lval.intval = i64::from(value);
                        ty
                    }
                    None => {
                        if self.debug {
                            // GNU と同じく、大文字にしてピリオドを除いた単語を表示する
                            let mut msg = b"error: unknown word '".to_vec();
                            msg.extend_from_slice(buff.get());
                            msg.extend_from_slice(b"'\n");
                            dbg(self.prog, &msg);
                        }
                        b'?' as i32
                    }
                };
            }

            if c != b'(' {
                self.pos += 1;
                return i32::from(c);
            }
            // 括弧で囲んだ部分 (入れ子も) は読み飛ばす
            let mut count: i64 = 0;
            loop {
                c = self.at(self.pos);
                self.pos += 1;
                if c == 0 {
                    return 0;
                }
                if c == b'(' {
                    count += 1;
                } else if c == b')' {
                    count -= 1;
                }
                if count == 0 {
                    break;
                }
            }
        }
    }
}

/// 字句の番号を記号の番号にする (`YYTRANSLATE`)。
fn translate(tok: i32) -> i32 {
    match tok {
        0 => 0,
        256 => 1,
        258..=277 => tok - 255,
        64 => 23, // '@'
        74 => 24, // 'J'
        84 => 25, // 'T'
        58 => 26, // ':'
        44 => 27, // ','
        47 => 28, // '/'
        _ => 2,
    }
}

thread_local! {
    /// 構文解析のスタックの領域 (状態と意味値)。
    static STACKS: Cell<(Vec<i32>, Vec<Val>)> = const { Cell::new((Vec::new(), Vec::new())) };
}

impl Pc<'_> {
    /// `yyparse`: 表で駆動する LALR(1) の構文解析。受理すれば真。
    fn yyparse(&mut self) -> bool {
        // スタックの領域は呼び出しの間で使い回す (`date -f` で行ごとに確保しない)
        let (mut ss, mut vs) = STACKS.take();
        ss.clear();
        vs.clear();
        ss.reserve(YYMAXDEPTH);
        vs.reserve(YYMAXDEPTH);
        let ok = self.yyparse_with(&mut ss, &mut vs);
        STACKS.set((ss, vs));
        ok
    }

    fn yyparse_with(&mut self, ss: &mut Vec<i32>, vs: &mut Vec<Val>) -> bool {
        vs.push(Val::default());
        let mut state: i32 = 0;
        // 先読みの字句 (`None` は YYEMPTY)
        let mut yychar: Option<i32> = None;
        let mut lval = Val::default();
        loop {
            ss.push(state);
            // YYMAXDEPTH を超えるとメモリ不足 (YYNOMEM) で失敗する
            if ss.len() >= YYMAXDEPTH {
                return false;
            }
            if state == YYFINAL {
                return true;
            }
            let pact = PACT[state as usize];
            let mut rule = None;
            if pact != YYPACT_NINF {
                let ch = match yychar {
                    Some(c) => c,
                    None => {
                        let c = self.yylex(&mut lval);
                        yychar = Some(c);
                        c
                    }
                };
                let token = if ch <= 0 {
                    yychar = Some(0);
                    0
                } else {
                    translate(ch)
                };
                let n = i32::from(pact) + token;
                if (0..=YYLAST).contains(&n) && i32::from(CHECK[n as usize]) == token {
                    let t = i32::from(TABLE[n as usize]);
                    if t <= 0 {
                        rule = Some(-t);
                    } else {
                        // 先読みを shift する
                        vs.push(lval);
                        yychar = None;
                        state = t;
                        continue;
                    }
                }
            }
            let rule = match rule {
                Some(r) => r,
                None => {
                    let d = i32::from(DEFACT[state as usize]);
                    if d == 0 {
                        // 構文エラー (error 規則が無いので回復せずに失敗する)
                        return false;
                    }
                    d
                }
            };
            let len = R2[rule as usize] as usize;
            let base = vs.len() - len;
            let val = match self.reduce(rule, &vs[base..]) {
                Some(v) => v,
                None => return false,
            };
            vs.truncate(base);
            ss.truncate(ss.len() - len);
            vs.push(val);
            // 戻った状態 (スタックの先頭) と左辺から次の状態を求める
            let top = *ss.last().unwrap_or(&0);
            let lhs = (i32::from(R1[rule as usize]) - YYNTOKENS) as usize;
            let i = i32::from(PGOTO[lhs]) + top;
            state = if (0..=YYLAST).contains(&i) && i32::from(CHECK[i as usize]) == top {
                i32::from(TABLE[i as usize])
            } else {
                i32::from(DEFGOTO[lhs])
            };
        }
    }
}

/// `RELATIVE_TIME_0`。
const REL0: RelTime = RelTime {
    year: 0,
    month: 0,
    day: 0,
    hour: 0,
    minutes: 0,
    seconds: 0,
    ns: 0,
};

impl Pc<'_> {
    /// 規則 `rule` で還元する (意味動作)。`v` は右辺の値 (`$1` が `v[0]`)。
    /// `YYABORT` なら `None`。
    fn reduce(&mut self, rule: i32, v: &[Val]) -> Option<Val> {
        let mut val = v.first().copied().unwrap_or_default();
        let rel = |f: &dyn Fn(&mut RelTime)| {
            let mut r = REL0;
            f(&mut r);
            r
        };
        match rule {
            4 => {
                self.seconds = v[1].timespec;
                self.timespec_seen = true;
                self.debug_print_current_time("number of seconds");
            }
            7 => {
                self.times_seen += 1;
                self.dates_seen += 1;
                self.debug_print_current_time("datetime");
            }
            8 => {
                self.times_seen += 1;
                self.debug_print_current_time("time");
            }
            9 => {
                self.local_zones_seen += 1;
                self.debug_print_current_time("local_zone");
            }
            10 => {
                self.j_zones_seen += 1;
                self.debug_print_current_time("J");
            }
            11 => {
                self.zones_seen += 1;
                self.debug_print_current_time("zone");
            }
            12 => {
                self.dates_seen += 1;
                self.debug_print_current_time("date");
            }
            13 => {
                self.days_seen += 1;
                self.debug_print_current_time("day");
            }
            14 => self.debug_print_relative_time("relative"),
            15 => self.debug_print_current_time("number"),
            16 => self.debug_print_relative_time("hybrid"),
            19 => {
                self.set_hhmmss(v[0].textint.value, 0, 0, 0);
                self.meridian = v[1].intval as i32;
            }
            20 => {
                self.set_hhmmss(v[0].textint.value, v[2].textint.value, 0, 0);
                self.meridian = v[3].intval as i32;
            }
            21 => {
                self.set_hhmmss(
                    v[0].textint.value,
                    v[2].textint.value,
                    v[4].timespec.sec,
                    v[4].timespec.nsec,
                );
                self.meridian = v[5].intval as i32;
            }
            23 => {
                self.set_hhmmss(v[0].textint.value, 0, 0, 0);
                self.meridian = MER24;
            }
            24 => {
                self.set_hhmmss(v[0].textint.value, v[2].textint.value, 0, 0);
                self.meridian = MER24;
            }
            25 => {
                self.set_hhmmss(
                    v[0].textint.value,
                    v[2].textint.value,
                    v[4].timespec.sec,
                    v[4].timespec.nsec,
                );
                self.meridian = MER24;
            }
            28 => {
                self.zones_seen += 1;
                if !self.time_zone_hhmm(v[0].textint, v[1].intval) {
                    return None;
                }
            }
            29 => self.local_isdst = v[0].intval as i32,
            30 => {
                self.local_isdst = 1;
                self.dsts_seen += 1;
            }
            31 => self.time_zone = v[0].intval as i32,
            32 => self.time_zone = -hour(7),
            33 | 34 => {
                self.time_zone = if rule == 33 {
                    v[0].intval as i32
                } else {
                    -hour(7)
                };
                if !self.apply_relative_time(v[1].rel, 1) {
                    return None;
                }
                self.debug_print_relative_time("relative");
            }
            35 => {
                if !self.time_zone_hhmm(v[1].textint, v[2].intval) {
                    return None;
                }
                self.time_zone = self.time_zone.checked_add(v[0].intval as i32)?;
            }
            36 => self.time_zone = v[0].intval as i32 + 60 * 60,
            37 => self.time_zone = v[0].intval as i32 + 60 * 60,
            38 | 39 => {
                self.day_ordinal = 0;
                self.day_number = v[0].intval as i32;
            }
            40 => {
                self.day_ordinal = v[0].intval;
                self.day_number = v[1].intval as i32;
                self.debug_ordinal_day_seen = true;
            }
            41 => {
                self.day_ordinal = v[0].textint.value;
                self.day_number = v[1].intval as i32;
                self.debug_ordinal_day_seen = true;
            }
            42 => {
                self.month = v[0].textint.value;
                self.day = v[2].textint.value;
            }
            43 => {
                // 先頭が 4 桁以上なら YYYY/MM/DD、それ以外は MM/DD/YY
                if 4 <= v[0].textint.digits {
                    if self.debug {
                        dbg(
                            self.prog,
                            format!(
                                "warning: value {} has {} digits. Assuming YYYY/MM/DD\n",
                                v[0].textint.value, v[0].textint.digits
                            )
                            .as_bytes(),
                        );
                    }
                    self.year = v[0].textint;
                    self.month = v[2].textint.value;
                    self.day = v[4].textint.value;
                } else {
                    if self.debug {
                        dbg(
                            self.prog,
                            format!(
                                "warning: value {} has less than 4 digits. Assuming MM/DD/YY[YY]\n",
                                v[0].textint.value
                            )
                            .as_bytes(),
                        );
                    }
                    self.month = v[0].textint.value;
                    self.day = v[2].textint.value;
                    self.year = v[4].textint;
                }
            }
            44 => {
                // 17-JUN-1992
                self.day = v[0].textint.value;
                self.month = v[1].intval;
                self.year.value = 0i64.checked_sub(v[2].textint.value)?;
                self.year.digits = v[2].textint.digits;
            }
            45 => {
                // JUN-17-1992
                self.month = v[0].intval;
                self.day = 0i64.checked_sub(v[1].textint.value)?;
                self.year.value = 0i64.checked_sub(v[2].textint.value)?;
                self.year.digits = v[2].textint.digits;
            }
            46 => {
                self.month = v[0].intval;
                self.day = v[1].textint.value;
            }
            47 => {
                self.month = v[0].intval;
                self.day = v[1].textint.value;
                self.year = v[3].textint;
            }
            48 => {
                self.day = v[0].textint.value;
                self.month = v[1].intval;
            }
            49 => {
                self.day = v[0].textint.value;
                self.month = v[1].intval;
                self.year = v[2].textint;
            }
            51 => {
                // ISO 8601 の YYYY-MM-DD
                self.year = v[0].textint;
                self.month = 0i64.checked_sub(v[1].textint.value)?;
                self.day = 0i64.checked_sub(v[2].textint.value)?;
            }
            52 => {
                if !self.apply_relative_time(v[0].rel, v[1].intval as i32) {
                    return None;
                }
            }
            53 | 54 => {
                if !self.apply_relative_time(v[0].rel, 1) {
                    return None;
                }
            }
            55 => val.rel = rel(&|r| r.year = v[0].intval),
            56 => val.rel = rel(&|r| r.year = v[0].textint.value),
            57 => val.rel = rel(&|r| r.year = 1),
            58 => val.rel = rel(&|r| r.month = v[0].intval),
            59 => val.rel = rel(&|r| r.month = v[0].textint.value),
            60 => val.rel = rel(&|r| r.month = 1),
            61 => {
                let day = v[0].intval.checked_mul(v[1].intval)?;
                val.rel = rel(&|r| r.day = day);
            }
            62 => {
                let day = v[0].textint.value.checked_mul(v[1].intval)?;
                val.rel = rel(&|r| r.day = day);
            }
            63 => val.rel = rel(&|r| r.day = v[0].intval),
            64 => val.rel = rel(&|r| r.hour = v[0].intval),
            65 => val.rel = rel(&|r| r.hour = v[0].textint.value),
            66 => val.rel = rel(&|r| r.hour = 1),
            67 => val.rel = rel(&|r| r.minutes = v[0].intval),
            68 => val.rel = rel(&|r| r.minutes = v[0].textint.value),
            69 => val.rel = rel(&|r| r.minutes = 1),
            70 => val.rel = rel(&|r| r.seconds = v[0].intval),
            71 => val.rel = rel(&|r| r.seconds = v[0].textint.value),
            72 | 73 => {
                val.rel = rel(&|r| {
                    r.seconds = v[0].timespec.sec;
                    r.ns = v[0].timespec.nsec;
                });
            }
            74 => val.rel = rel(&|r| r.seconds = 1),
            76 => val.rel = rel(&|r| r.year = v[0].textint.value),
            77 => val.rel = rel(&|r| r.month = v[0].textint.value),
            78 => {
                let day = v[0].textint.value.checked_mul(v[1].intval)?;
                val.rel = rel(&|r| r.day = day);
            }
            79 => val.rel = rel(&|r| r.hour = v[0].textint.value),
            80 => val.rel = rel(&|r| r.minutes = v[0].textint.value),
            81 => val.rel = rel(&|r| r.seconds = v[0].textint.value),
            82 => val.rel = rel(&|r| r.day = v[0].intval),
            86 | 88 => {
                if !time_fits(v[0].textint.value) {
                    return None;
                }
                val.timespec = Timespec {
                    sec: v[0].textint.value,
                    nsec: 0,
                };
            }
            89 => self.digits_to_date_time(v[0].textint),
            90 => {
                // YYYYMMDD +N days のような数字と相対時間
                self.digits_to_date_time(v[0].textint);
                if !self.apply_relative_time(v[1].rel, 1) {
                    return None;
                }
            }
            91 => val.intval = -1,
            92 => val.intval = v[1].textint.value,
            _ => {}
        }
        Some(val)
    }
}

/// `mktime_ok`: `mktime` が成功し、主な値が変わっていないか。
fn mktime_ok(tm0: &Tm, tm1: &Tm) -> bool {
    tm1.wday >= 0
        && tm0.sec == tm1.sec
        && tm0.min == tm1.min
        && tm0.hour == tm1.hour
        && tm0.mday == tm1.mday
        && tm0.mon == tm1.mon
        && tm0.year == tm1.year
}

/// `to_hour`: 午前・午後を 24 時間制にする (不正なら -1)。
fn to_hour(hours: i64, meridian: i32) -> i32 {
    match meridian {
        MER_AM => {
            if 0 < hours && hours < 12 {
                hours as i32
            } else if hours == 12 {
                0
            } else {
                -1
            }
        }
        MER_PM => {
            if 0 < hours && hours < 12 {
                hours as i32 + 12
            } else if hours == 12 {
                12
            } else {
                -1
            }
        }
        _ => {
            if (0..24).contains(&hours) {
                hours as i32
            } else {
                -1
            }
        }
    }
}

/// `to_tm_year`: 年を `tm_year` (年 - 1900) にする。2 桁の年は 1969〜2068 とみなす。
fn to_tm_year(textyear: TextInt, debug: bool, prog: &str) -> Option<i32> {
    let mut year = textyear.value;
    if 0 <= year && textyear.digits == 2 {
        year += if year < 69 { 2000 } else { 1900 };
        if debug {
            dbg(
                prog,
                format!(
                    "warning: adjusting year value {} to {}\n",
                    textyear.value, year
                )
                .as_bytes(),
            );
        }
    }
    let r = if year < 0 {
        (-1900i64).checked_sub(year)
    } else {
        year.checked_sub(1900)
    };
    match r.and_then(|y| i32::try_from(y).ok()) {
        Some(y) => Some(y),
        None => {
            if debug {
                dbg(
                    prog,
                    format!("error: out-of-range year {year}\n").as_bytes(),
                );
            }
            None
        }
    }
}

/// `debug_strfdatetime`: `(Y-M-D) 2006-04-02 02:45:00` (と、`pc` があればタイムゾーン)。
fn debug_strfdatetime(tm: &Tm, pc: Option<&Pc>) -> String {
    let time = strftime::Time {
        tm,
        ns: 0,
        tz: None,
        secs: None,
    };
    let buf = strftime::nstrftime(100, b"(Y-M-D) %Y-%m-%d %H:%M:%S", &time).unwrap_or_default();
    let mut s = String::from_utf8_lossy(&buf).into_owned();
    if let Some(pc) = pc {
        if buf.len() < 100 && pc.zones_seen != 0 {
            let mut tz = pc.time_zone;
            if pc.local_zones_seen != 0 && pc.zones_seen == 0 && 0 < pc.local_isdst {
                tz += 60 * 60;
            }
            s.push_str(" TZ=");
            s.push_str(&time_zone_str(tz));
        }
    }
    s
}

/// `debug_strfdate`。
fn debug_strfdate(tm: &Tm) -> String {
    format!(
        "(Y-M-D) {}-{:02}-{:02}",
        tm_year_str(tm.year),
        tm.mon + 1,
        tm.mday
    )
}

/// `debug_strftime`。
fn debug_strftime(tm: &Tm) -> String {
    format!("{:02}:{:02}:{:02}", tm.hour, tm.min, tm.sec)
}

/// `debug_mktime_not_ok`。
fn debug_mktime_not_ok(tm0: &Tm, tm1: &Tm, pc: &Pc, time_zone_seen: bool) {
    let prog = pc.prog;
    let eq_sec = tm0.sec == tm1.sec;
    let eq_min = tm0.min == tm1.min;
    let eq_hour = tm0.hour == tm1.hour;
    let eq_mday = tm0.mday == tm1.mday;
    let eq_month = tm0.mon == tm1.mon;
    let eq_year = tm0.year == tm1.year;
    let dst_shift = eq_sec && eq_min && !eq_hour && eq_mday && eq_month && eq_year;
    if !pc.debug {
        return;
    }
    dbg(prog, b"error: invalid date/time value:\n");
    dbg(
        prog,
        format!(
            "    user provided time: '{}'\n",
            debug_strfdatetime(tm0, Some(pc))
        )
        .as_bytes(),
    );
    dbg(
        prog,
        format!(
            "       normalized time: '{}'\n",
            debug_strfdatetime(tm1, Some(pc))
        )
        .as_bytes(),
    );
    let mark = |eq: bool, s: &'static str| if eq { "" } else { s };
    let tmp = format!(
        "                                 {:>4} {:>2} {:>2} {:>2} {:>2} {:>2}",
        mark(eq_year, "----"),
        mark(eq_month, "--"),
        mark(eq_mday, "--"),
        mark(eq_hour, "--"),
        mark(eq_min, "--"),
        mark(eq_sec, "--")
    );
    dbg(prog, format!("{}\n", tmp.trim_end_matches(' ')).as_bytes());
    dbg(prog, b"     possible reasons:\n");
    if dst_shift {
        dbg(prog, b"       nonexistent due to daylight-saving time;\n");
    }
    if !eq_mday && !eq_month {
        dbg(prog, b"       invalid day/month combination;\n");
    }
    dbg(prog, b"       numeric values overflow;\n");
    dbg(
        prog,
        format!(
            "       {}\n",
            if time_zone_seen {
                "incorrect timezone"
            } else {
                "missing timezone"
            }
        )
        .as_bytes(),
    );
}

/// バイト列を表示用の文字列にする (GNU は `%s` でそのまま出力する)。
fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// `parse_datetime`: 日時の文字列 `p` を、TZ 環境変数のタイムゾーンで解釈する (`touch -d` など)。
///
/// `now` は相対的な指定の基準 (`None` なら今の時刻)。`p` は C の文字列と同じく最初の NUL までを
/// 使う。解釈できなければ `None`。
///
/// ```
/// use fsh_common::datetime::parse_datetime::parse_datetime;
/// use fsh_common::datetime::Timespec;
///
/// let now = Timespec { sec: 1_700_000_000, nsec: 0 };
/// let t = parse_datetime(b"1970-01-01 00:02:40 UTC + 1 minute", Some(now));
/// assert_eq!(t, Some(Timespec { sec: 220, nsec: 0 }));
/// let t = parse_datetime(b"@1700000000.5", Some(now));
/// assert_eq!(t, Some(Timespec { sec: 1_700_000_000, nsec: 500_000_000 }));
/// assert_eq!(parse_datetime(b"bogus", Some(now)), None);
/// ```
pub fn parse_datetime(p: &[u8], now: Option<Timespec>) -> Option<Timespec> {
    let tzstring = getenv_tz();
    let tz = Tz::new(tzstring.as_deref());
    parse_datetime2(p, now, None, &tz, tzstring.as_deref())
}

/// `parse_datetime2`: 日時の文字列 `p` を解釈する。
///
/// `now` は相対的な指定の基準 (`None` なら今の時刻)。`debug` が `Some(prog)` なら
/// (gnulib の `PARSE_DATETIME_DEBUG`)、解釈の過程を `prog: ` を付けて標準エラーに書く
/// (`date --debug` は `Some("date")`)。`tzdefault` は既定のタイムゾーン (`tzalloc (tzstring)`)、
/// `tzstring` は TZ 環境変数の値。`p` は C の文字列と同じく最初の NUL までを使う。
/// 解釈できなければ `None`。
pub fn parse_datetime2(
    p: &[u8],
    now: Option<Timespec>,
    debug: Option<&str>,
    tzdefault: &Tz,
    tzstring: Option<&[u8]>,
) -> Option<Timespec> {
    let prog = debug.unwrap_or_default();
    let debug = debug.is_some();
    let p = match p.iter().position(|&b| b == 0) {
        Some(n) => &p[..n],
        None => p,
    };
    let now = now.unwrap_or_else(super::gettime);
    let start_ns = now.nsec;

    let mut i = 0;
    while i < p.len() && is_space(p[i]) {
        i += 1;
    }
    let mut p = &p[i..];

    // 先頭の TZ="..." (`\\` と `\"` はエスケープ)
    let mut tz_own: Option<Tz> = None;
    let mut tzstring: Option<Cow<[u8]>> = tzstring.map(Cow::Borrowed);
    if p.starts_with(b"TZ=\"") {
        let base = &p[4..];
        let mut k = 0;
        while k < base.len() {
            if base[k] == b'\\' {
                k += 1;
                if !(k < base.len() && (base[k] == b'\\' || base[k] == b'"')) {
                    break;
                }
            } else if base[k] == b'"' {
                let mut name = Vec::with_capacity(k);
                let mut j = 0;
                while base[j] != b'"' {
                    if base[j] == b'\\' {
                        j += 1;
                    }
                    name.push(base[j]);
                    j += 1;
                }
                tz_own = Some(Tz::new(Some(&name)));
                tzstring = Some(Cow::Owned(name));
                let mut q = k + 1;
                while q < base.len() && is_space(base[q]) {
                    q += 1;
                }
                p = &base[q..];
                break;
            }
            k += 1;
        }
    }
    let tz: &Tz = tz_own.as_ref().unwrap_or(tzdefault);
    let tz_is_default = tz_own.is_none();

    let tmp = localtime_rz(Some(tz), now.sec)?;

    // 空の文字列は "0" と同じに扱う
    let input: &[u8] = if p.is_empty() { b"0" } else { p };

    let mut pc = Pc {
        input,
        pos: 0,
        day_ordinal: 0,
        day_number: 0,
        local_isdst: 0,
        time_zone: 0,
        meridian: MER24,
        year: TextInt {
            negative: 0,
            value: i64::from(tmp.year) + 1900,
            digits: 0,
        },
        month: i64::from(tmp.mon) + 1,
        day: i64::from(tmp.mday),
        hour: i64::from(tmp.hour),
        minutes: i64::from(tmp.min),
        seconds: Timespec {
            sec: i64::from(tmp.sec),
            nsec: start_ns,
        },
        rel: REL0,
        timespec_seen: false,
        rels_seen: false,
        dates_seen: 0,
        days_seen: 0,
        j_zones_seen: 0,
        local_zones_seen: 0,
        dsts_seen: 0,
        times_seen: 0,
        zones_seen: 0,
        year_seen: false,
        debug,
        prog,
        debug_dates_seen: false,
        debug_days_seen: false,
        debug_local_zones_seen: false,
        debug_times_seen: false,
        debug_zones_seen: false,
        debug_year_seen: false,
        debug_ordinal_day_seen: false,
        local_time_zone_table: [None, None],
    };
    let mut tm = Tm {
        isdst: tmp.isdst,
        ..Tm::default()
    };

    let mut current = LocalZone {
        name: tmp.zone,
        isdst: tmp.isdst,
    };
    let mut other = None;
    // 次の 3 つの四半期の略称を調べ、夏時間かどうかの異なるものを探す
    for quarter in 1..=3i64 {
        let Some(probe) = now
            .sec
            .checked_add(quarter * 90 * 24 * 60 * 60)
            .filter(|&v| time_fits(v))
        else {
            break;
        };
        if let Some(ptm) = localtime_rz(Some(tz), probe) {
            if ptm.isdst != current.isdst {
                other = Some(LocalZone {
                    name: ptm.zone,
                    isdst: ptm.isdst,
                });
                break;
            }
        }
    }
    if other.as_ref().is_some_and(|o| o.name == current.name) {
        // 標準時と夏時間で同じ略称を使うなら、どちらか分からない
        current.isdst = -1;
        other = None;
    }
    pc.local_time_zone_table = [Some(current), other];

    if !pc.yyparse() {
        if debug {
            if pc.input.len() <= pc.pos {
                dbg(prog, b"error: parsing failed\n");
            } else {
                let mut msg = b"error: parsing failed, stopped at '".to_vec();
                msg.extend_from_slice(&pc.input[pc.pos..]);
                msg.extend_from_slice(b"'\n");
                dbg(prog, &msg);
            }
        }
        return None;
    }

    if debug {
        let mut s = String::from("input timezone: ");
        if pc.timespec_seen {
            s.push_str("'@timespec' - always UTC");
        } else if pc.zones_seen != 0 {
            s.push_str("parsed date/time string");
        } else if let Some(ts) = &tzstring {
            if !tz_is_default {
                s.push_str(&format!("TZ=\"{}\" in date string", lossy(ts)));
            } else if ts[..] == b"UTC0"[..] {
                s.push_str("TZ=\"UTC0\" environment value or -u");
            } else {
                s.push_str(&format!("TZ=\"{}\" environment value", lossy(ts)));
            }
        } else {
            s.push_str("system default");
        }
        if pc.local_zones_seen != 0 && pc.zones_seen == 0 && 0 < pc.local_isdst {
            s.push_str(", dst");
        }
        if pc.zones_seen != 0 {
            s.push_str(&format!(" ({})", time_zone_str(pc.time_zone)));
        }
        s.push('\n');
        dbg(prog, s.as_bytes());
    }

    let result = if pc.timespec_seen {
        pc.seconds
    } else {
        resolve(&mut pc, &mut tm, tz)?
    };

    if debug {
        match &tzstring {
            None => dbg(prog, b"timezone: system default\n"),
            Some(ts) if ts[..] == b"UTC0"[..] => dbg(prog, b"timezone: Universal Time\n"),
            Some(ts) => dbg(
                prog,
                format!("timezone: TZ=\"{}\" environment value\n", lossy(ts)).as_bytes(),
            ),
        }
        dbg(
            prog,
            format!("final: {}.{:09} (epoch-seconds)\n", result.sec, result.nsec).as_bytes(),
        );
        if let Some(gmt) = localtime_rz(None, result.sec) {
            dbg(
                prog,
                format!("final: {} (UTC)\n", debug_strfdatetime(&gmt, None)).as_bytes(),
            );
        }
        if let Some(lmt) = localtime_rz(Some(tz), result.sec) {
            dbg(
                prog,
                format!(
                    "final: {} (UTC{})\n",
                    debug_strfdatetime(&lmt, None),
                    time_zone_str(lmt.gmtoff as i32)
                )
                .as_bytes(),
            );
        }
    }
    Some(result)
}

/// 絶対的な日時を求めて相対的な時間を加える (`parse_datetime_body` の後半)。
fn resolve(pc: &mut Pc, tm: &mut Tm, tz: &Tz) -> Option<Timespec> {
    let prog = pc.prog;
    let debug = pc.debug;
    let zones = pc.j_zones_seen + pc.local_zones_seen + pc.zones_seen;
    if 1 < (pc.times_seen | pc.dates_seen | pc.days_seen | pc.dsts_seen | zones) {
        if debug {
            if pc.times_seen > 1 {
                dbg(prog, b"error: seen multiple time parts\n");
            }
            if pc.dates_seen > 1 {
                dbg(prog, b"error: seen multiple date parts\n");
            }
            if pc.days_seen > 1 {
                dbg(prog, b"error: seen multiple days parts\n");
            }
            if pc.dsts_seen > 1 {
                dbg(prog, b"error: seen multiple daylight-saving parts\n");
            }
            if zones > 1 {
                dbg(prog, b"error: seen multiple time-zone parts\n");
            }
        }
        return None;
    }

    let year = to_tm_year(pc.year, debug, prog);
    let mon = pc.month.checked_add(-1).and_then(|m| i32::try_from(m).ok());
    let mday = i32::try_from(pc.day).ok();
    match (year, mon, mday) {
        (Some(y), Some(m), Some(d)) => {
            tm.year = y;
            tm.mon = m;
            tm.mday = d;
        }
        _ => {
            if debug {
                dbg(prog, b"error: year, month, or day overflow\n");
            }
            return None;
        }
    }
    if pc.times_seen != 0 || (pc.rels_seen && pc.dates_seen == 0 && pc.days_seen == 0) {
        tm.hour = to_hour(pc.hour, pc.meridian);
        if tm.hour < 0 {
            let mrd = match pc.meridian {
                MER_AM => "am",
                MER_PM => "pm",
                _ => "",
            };
            if debug {
                dbg(
                    prog,
                    format!("error: invalid hour {}{}\n", pc.hour, mrd).as_bytes(),
                );
            }
            return None;
        }
        tm.min = pc.minutes as i32;
        tm.sec = pc.seconds.sec as i32;
        if debug {
            dbg(
                prog,
                format!(
                    "{}: '{}'\n",
                    if pc.times_seen != 0 {
                        "using specified time as starting value"
                    } else {
                        "using current time as starting value"
                    },
                    debug_strftime(tm)
                )
                .as_bytes(),
            );
        }
    } else {
        tm.hour = 0;
        tm.min = 0;
        tm.sec = 0;
        pc.seconds.nsec = 0;
        if debug {
            dbg(
                prog,
                b"warning: using midnight as starting time: 00:00:00\n",
            );
        }
    }

    // 絶対的な日時なら夏時間かどうかは mktime に決めさせる
    if pc.dates_seen | pc.days_seen | pc.times_seen != 0 {
        tm.isdst = -1;
    }
    // 地方時 (夏時間の有無) が明示されていればそれを使う
    if pc.local_zones_seen != 0 {
        tm.isdst = pc.local_isdst;
    }

    let tm0 = Tm {
        sec: tm.sec,
        min: tm.min,
        hour: tm.hour,
        mday: tm.mday,
        mon: tm.mon,
        year: tm.year,
        isdst: tm.isdst,
        ..Tm::default()
    };
    tm.wday = -1;
    let mut start = mktime_z(Some(tz), tm);

    if !mktime_ok(&tm0, tm) {
        let mut repaired = false;
        let time_zone_seen = pc.zones_seen != 0;
        if time_zone_seen {
            // time_t の境界の近くで他のタイムゾーンの時刻を誤って失敗にしないよう、
            // TZ="XXX+hh:mm" にしてもう一度 mktime する
            let tz2 = Tz::new(Some(
                format!("XXX{}", time_zone_str(pc.time_zone)).as_bytes(),
            ));
            *tm = Tm {
                wday: -1,
                ..tm0.clone()
            };
            start = mktime_z(Some(&tz2), tm);
            repaired = mktime_ok(&tm0, tm);
        }
        if !repaired {
            debug_mktime_not_ok(&tm0, tm, pc, time_zone_seen);
            return None;
        }
    }

    if pc.days_seen != 0 && pc.dates_seen == 0 {
        tm.yday = -1;
        let day_ordinal =
            pc.day_ordinal - i64::from(0 < pc.day_ordinal && tm.wday != pc.day_number);
        let dayincr = day_ordinal
            .checked_mul(7)
            .and_then(|d| d.checked_add(i64::from((pc.day_number - tm.wday + 7) % 7)));
        if let Some(d) = dayincr {
            // ckd_add は桁あふれしても切り詰めた値を書く
            let sum = d.checked_add(i64::from(tm.mday));
            tm.mday = d.wrapping_add(i64::from(tm.mday)) as i32;
            if sum.is_some_and(|v| i32::try_from(v).is_ok()) {
                tm.isdst = -1;
                start = mktime_z(Some(tz), tm);
            }
        }
        if tm.yday < 0 {
            if debug {
                dbg(prog, format!(
                    "error: day '{}' (day ordinal={} number={}) resulted in an invalid date: '{}'\n",
                    pc.str_days(),
                    pc.day_ordinal,
                    pc.day_number,
                    debug_strfdatetime(tm, Some(pc))
                )
                .as_bytes());
            }
            return None;
        }
        if debug {
            dbg(
                prog,
                format!(
                    "new start date: '{}' is '{}'\n",
                    pc.str_days(),
                    debug_strfdatetime(tm, Some(pc))
                )
                .as_bytes(),
            );
        }
    }

    if debug {
        if pc.dates_seen == 0 && pc.days_seen == 0 {
            dbg(
                prog,
                format!(
                    "using current date as starting value: '{}'\n",
                    debug_strfdate(tm)
                )
                .as_bytes(),
            );
        }
        if pc.days_seen != 0 && pc.dates_seen != 0 {
            dbg(
                prog,
                format!(
                    "warning: day ({}) ignored when explicit dates are given\n",
                    pc.str_days()
                )
                .as_bytes(),
            );
        }
        dbg(
            prog,
            format!(
                "starting date/time: '{}'\n",
                debug_strfdatetime(tm, Some(pc))
            )
            .as_bytes(),
        );
    }

    // 相対的な年・月・日を加える
    if pc.rel.year | pc.rel.month | pc.rel.day != 0 {
        if debug {
            if (pc.rel.year != 0 || pc.rel.month != 0) && tm.mday != 15 {
                dbg(prog, b"warning: when adding relative months/years, it is recommended to specify the 15th of the months\n");
            }
            if pc.rel.day != 0 && tm.hour != 12 {
                dbg(
                    prog,
                    b"warning: when adding relative days, it is recommended to specify noon\n",
                );
            }
        }
        let add = |a: i32, b: i64| {
            i64::from(a)
                .checked_add(b)
                .and_then(|v| i32::try_from(v).ok())
        };
        let (Some(year), Some(month), Some(day)) = (
            add(tm.year, pc.rel.year),
            add(tm.mon, pc.rel.month),
            add(tm.mday, pc.rel.day),
        ) else {
            if debug {
                dbg(prog, b"error: parse-datetime.y:2144\n");
            }
            return None;
        };
        tm.year = year;
        tm.mon = month;
        tm.mday = day;
        tm.hour = tm0.hour;
        tm.min = tm0.min;
        tm.sec = tm0.sec;
        tm.isdst = tm0.isdst;
        tm.wday = -1;
        start = mktime_z(Some(tz), tm);
        if tm.wday < 0 {
            if debug {
                dbg(
                    prog,
                    format!(
                        "error: adding relative date resulted in an invalid date: '{}'\n",
                        debug_strfdatetime(tm, Some(pc))
                    )
                    .as_bytes(),
                );
            }
            return None;
        }
        if debug {
            dbg(
                prog,
                format!(
                    "after date adjustment ({:+} years, {:+} months, {:+} days),\n",
                    pc.rel.year, pc.rel.month, pc.rel.day
                )
                .as_bytes(),
            );
            dbg(
                prog,
                format!(
                    "    new date/time = '{}'\n",
                    debug_strfdatetime(tm, Some(pc))
                )
                .as_bytes(),
            );
            if tm0.isdst != -1 && tm.isdst != tm0.isdst {
                dbg(
                    prog,
                    b"warning: daylight saving time changed after date adjustment\n",
                );
            }
            if pc.rel.day == 0 && (tm.mday != day || (pc.rel.month == 0 && tm.mon != month)) {
                dbg(
                    prog,
                    b"warning: month/year adjustment resulted in shifted dates:\n",
                );
                dbg(
                    prog,
                    format!(
                        "     adjusted Y M D: {} {:02} {:02}\n",
                        tm_year_str(year),
                        month + 1,
                        day
                    )
                    .as_bytes(),
                );
                dbg(
                    prog,
                    format!(
                        "   normalized Y M D: {} {:02} {:02}\n",
                        tm_year_str(tm.year),
                        tm.mon + 1,
                        tm.mday
                    )
                    .as_bytes(),
                );
            }
        }
    }

    // タイムゾーンの指定があれば、地方時との差の分だけずらす
    if pc.zones_seen != 0 {
        let utcoff = tm.gmtoff;
        let t1 = i64::from(pc.time_zone)
            .checked_sub(utcoff)
            .and_then(|delta| start.checked_sub(delta))
            .filter(|&v| time_fits(v));
        match t1 {
            Some(t) => start = t,
            None => {
                if debug {
                    dbg(
                        prog,
                        format!("error: timezone {} caused time_t overflow\n", pc.time_zone)
                            .as_bytes(),
                    );
                }
                return None;
            }
        }
    }

    if debug {
        dbg(
            prog,
            format!(
                "'{}' = {} epoch-seconds\n",
                debug_strfdatetime(tm, Some(pc)),
                start
            )
            .as_bytes(),
        );
    }

    // 相対的な時・分・秒を加える (閏秒は考えない)
    let orig_ns = i64::from(pc.seconds.nsec);
    let sum_ns = orig_ns + i64::from(pc.rel.ns);
    let normalized_ns = (sum_ns % BILLION + BILLION) % BILLION;
    let d4 = (sum_ns - normalized_ns) / BILLION;
    let t4 = pc
        .rel
        .hour
        .checked_mul(60 * 60)
        .and_then(|d1| start.checked_add(d1))
        .and_then(|t1| {
            pc.rel
                .minutes
                .checked_mul(60)
                .and_then(|d2| t1.checked_add(d2))
        })
        .and_then(|t2| t2.checked_add(pc.rel.seconds))
        .and_then(|t3| t3.checked_add(d4))
        .filter(|&v| time_fits(v));
    let Some(t4) = t4 else {
        if debug {
            dbg(prog, b"error: adding relative time caused an overflow\n");
        }
        return None;
    };
    let result = Timespec {
        sec: t4,
        nsec: normalized_ns as i32,
    };
    if debug && (pc.rel.hour | pc.rel.minutes | pc.rel.seconds | i64::from(pc.rel.ns)) != 0 {
        dbg(
            prog,
            format!(
                "after time adjustment ({:+} hours, {:+} minutes, {:+} seconds, {:+} ns),\n",
                pc.rel.hour, pc.rel.minutes, pc.rel.seconds, pc.rel.ns
            )
            .as_bytes(),
        );
        dbg(
            prog,
            format!("    new time = {t4} epoch-seconds\n").as_bytes(),
        );
        if tm.isdst != -1 {
            if let Some(lmt) = localtime_rz(Some(tz), result.sec) {
                if tm.isdst != lmt.isdst {
                    dbg(
                        prog,
                        b"warning: daylight saving time changed after time adjustment\n",
                    );
                }
            }
        }
    }
    Some(result)
}
