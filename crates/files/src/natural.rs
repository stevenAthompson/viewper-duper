use std::{cmp::Ordering, ffi::OsStr};

/// Case-insensitive order where numbers compare by value: `img2` comes before `img10`.
pub fn natural_cmp(a: &OsStr, b: &OsStr) -> Ordering {
    let (x, y) = (a.as_encoded_bytes(), b.as_encoded_bytes());
    let main = if x.is_ascii() && y.is_ascii() {
        compare(x, y, |c| c.is_ascii_digit(), |c| c.to_ascii_lowercase())
    } else {
        let fold = |s: &OsStr| s.to_string_lossy().chars().flat_map(char::to_lowercase).collect::<Vec<_>>();
        compare(&fold(a), &fold(b), |c| c.is_ascii_digit(), |c| c)
    };
    // Names that only differ in case or leading zeros still need a fixed order.
    main.then_with(|| x.cmp(y))
}

fn compare<T: Copy + Ord + ZeroLike>(a: &[T], b: &[T], digit: impl Fn(T) -> bool, fold: impl Fn(T) -> T) -> Ordering {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if digit(a[i]) && digit(b[j]) {
            let run = |s: &[T], mut k: usize| {
                while k < s.len() && s[k].is_zero() { k += 1 }
                let start = k;
                while k < s.len() && digit(s[k]) { k += 1 }
                (start, k)
            };
            let ((s1, e1), (s2, e2)) = (run(a, i), run(b, j));
            let o = (e1 - s1).cmp(&(e2 - s2)).then_with(|| a[s1..e1].cmp(&b[s2..e2]));
            if o != Ordering::Equal { return o }
            (i, j) = (e1, e2);
        } else {
            let o = fold(a[i]).cmp(&fold(b[j]));
            if o != Ordering::Equal { return o }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

trait ZeroLike { fn is_zero(&self) -> bool; }
impl ZeroLike for u8 { fn is_zero(&self) -> bool { *self == b'0' } }
impl ZeroLike for char { fn is_zero(&self) -> bool { *self == '0' } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orders_like_explorer() {
        let mut v = ["img10.jpg", "IMG2.jpg", "img1.jpg", "img02.jpg", "a.png", "Ä1.png", "ä10.png", "ä2.png", "img.jpg"];
        v.sort_by(|a, b| natural_cmp(OsStr::new(a), OsStr::new(b)));
        assert_eq!(v, ["a.png", "img.jpg", "img1.jpg", "IMG2.jpg", "img02.jpg", "img10.jpg", "Ä1.png", "ä2.png", "ä10.png"]);
    }
    #[test]
    fn huge_numbers_do_not_overflow() {
        let (a, b) = ("x99999999999999999999999999998", "x99999999999999999999999999999");
        assert_eq!(natural_cmp(OsStr::new(a), OsStr::new(b)), Ordering::Less);
    }
}
