//! gnulib の `filevercmp.c` (バージョン番号の比較。sort の `-V`、ls の `-v`・`--sort=version`)。

use std::cmp::Ordering;

/// gnulib の `filenvercmp`: `a` と `b` をバージョン番号として比べる (長さを指定するので NUL も
/// 普通の文字として扱う)。
pub fn filevercmp(a: &[u8], b: &[u8]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Less,
        (false, true) => return Ordering::Greater,
        _ => {}
    }
    if a[0] == b'.' {
        if b[0] != b'.' {
            return Ordering::Less;
        }
        let adot = a.len() == 1;
        let bdot = b.len() == 1;
        if adot || bdot {
            return bdot.cmp(&adot);
        }
        let adotdot = a[1] == b'.' && a.len() == 2;
        let bdotdot = b[1] == b'.' && b.len() == 2;
        if adotdot || bdotdot {
            return bdotdot.cmp(&adotdot);
        }
    } else if b[0] == b'.' {
        return Ordering::Greater;
    }
    let ap = file_prefixlen(a);
    let bp = file_prefixlen(b);
    let one_pass_only = ap == a.len() && bp == b.len();
    let result = verrevcmp(&a[..ap], &b[..bp]);
    if result != Ordering::Equal || one_pass_only {
        result
    } else {
        verrevcmp(a, b)
    }
}

/// 拡張子 (`(\.[A-Za-z~][A-Za-z0-9~]*)*$`) を除いた長さ (gnulib の `file_prefixlen`)。
fn file_prefixlen(s: &[u8]) -> usize {
    let n = s.len();
    let mut prefixlen = 0;
    let mut i = 0;
    loop {
        if i == n {
            return prefixlen;
        }
        i += 1;
        prefixlen = i;
        while i + 1 < n && s[i] == b'.' && (s[i + 1].is_ascii_alphabetic() || s[i + 1] == b'~') {
            i += 2;
            while i < n && (s[i].is_ascii_alphanumeric() || s[i] == b'~') {
                i += 1;
            }
        }
    }
}

/// gnulib の `order`。
fn order(s: &[u8], pos: usize) -> i32 {
    if pos == s.len() {
        return -1;
    }
    let c = s[pos];
    if c.is_ascii_digit() {
        0
    } else if c.is_ascii_alphabetic() {
        i32::from(c)
    } else if c == b'~' {
        -2
    } else {
        i32::from(c) + 256
    }
}

/// gnulib の `verrevcmp`。
fn verrevcmp(s1: &[u8], s2: &[u8]) -> Ordering {
    let (l1, l2) = (s1.len(), s2.len());
    let (mut p1, mut p2) = (0, 0);
    while p1 < l1 || p2 < l2 {
        let mut first_diff = 0i32;
        while (p1 < l1 && !s1[p1].is_ascii_digit()) || (p2 < l2 && !s2[p2].is_ascii_digit()) {
            let c1 = order(s1, p1);
            let c2 = order(s2, p2);
            if c1 != c2 {
                return c1.cmp(&c2);
            }
            p1 += 1;
            p2 += 1;
        }
        while p1 < l1 && s1[p1] == b'0' {
            p1 += 1;
        }
        while p2 < l2 && s2[p2] == b'0' {
            p2 += 1;
        }
        while p1 < l1 && p2 < l2 && s1[p1].is_ascii_digit() && s2[p2].is_ascii_digit() {
            if first_diff == 0 {
                first_diff = i32::from(s1[p1]) - i32::from(s2[p2]);
            }
            p1 += 1;
            p2 += 1;
        }
        if p1 < l1 && s1[p1].is_ascii_digit() {
            return Ordering::Greater;
        }
        if p2 < l2 && s2[p2].is_ascii_digit() {
            return Ordering::Less;
        }
        if first_diff != 0 {
            return first_diff.cmp(&0);
        }
    }
    Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version() {
        let v = |a: &str, b: &str| filevercmp(a.as_bytes(), b.as_bytes());
        assert_eq!(v("a1", "a10"), Ordering::Less);
        assert_eq!(v("a2", "a10"), Ordering::Less);
        assert_eq!(v("1.0~rc1", "1.0"), Ordering::Less);
        assert_eq!(v(".", ".."), Ordering::Less);
        assert_eq!(v("a.tar.gz", "a.tar"), Ordering::Greater);
    }
}
