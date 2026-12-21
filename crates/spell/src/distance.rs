//! How far a misspelling is from a dictionary word: an optimal string
//! alignment (Damerau) distance whose costs follow the usual typing slips —
//! swapped neighbours (teh → the; ie for ei, as in wierd, least of all), a doubled or undoubled letter
//! (untill → until, ocur → occur), a vowel for a vowel (definately) and a
//! key next to the right one (wprd → word) cost less than other edits.

pub const SWAP: f32 = 0.7;
/// ie typed for ei or the other way round: the commonest swap (recieve, wierd).
pub const IE_SWAP: f32 = 0.5;
/// A letter typed two or three places off (tounge → tongue): see `Builtin::suggest`.
pub const MOVE: f32 = 1.;
pub const DOUBLE: f32 = 0.6;
pub const NEAR: f32 = 0.8;

/// A letter of a compared word: bytes for ASCII words (the whole list but
/// a few), chars otherwise.
pub trait Letter: Copy + Eq { fn ch(self) -> char; }
impl Letter for u8 { fn ch(self) -> char { self as char } }
impl Letter for char { fn ch(self) -> char { self } }

/// Rows reused across many comparisons (the suggestion scan does one per word).
#[derive(Default)]
pub struct Scratch { rows: [Vec<f32>; 3], ins: Vec<f32>, del: Vec<f32> }

/// Inserting or deleting a letter next to the same letter is a doubling slip.
fn edit_costs<T: Letter>(w: &[T], out: &mut Vec<f32>) {
    out.clear();
    out.extend((0..w.len()).map(|i| if (i > 0 && w[i] == w[i - 1]) || (i + 1 < w.len() && w[i] == w[i + 1]) { DOUBLE } else { 1. }));
}

/// The weighted distance from `a` (typed) to `b` (a dictionary word), or
/// None once it must exceed `limit`.
pub fn distance<T: Letter>(a: &[T], b: &[T], limit: f32, s: &mut Scratch) -> Option<f32> {
    let (n, m) = (a.len(), b.len());
    edit_costs(a, &mut s.del);
    edit_costs(b, &mut s.ins);
    let (ins, del) = (&s.ins, &s.del);
    let [p2, p1, cur] = &mut s.rows;
    for r in [&mut *p2, &mut *p1, &mut *cur] { r.clear(); r.resize(m + 1, 0.); }
    for j in 1..=m { p1[j] = p1[j - 1] + ins[j - 1]; }
    for i in 1..=n {
        cur[0] = p1[0] + del[i - 1];
        let mut low = cur[0];
        for j in 1..=m {
            let sub = if a[i - 1] == b[j - 1] { 0. } else { substitution(a[i - 1].ch(), b[j - 1].ch()) };
            let mut d = (p1[j - 1] + sub).min(p1[j] + del[i - 1]).min(cur[j - 1] + ins[j - 1]);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] && a[i - 1] != a[i - 2] {
                d = d.min(p2[j - 2] + if matches!((a[i - 1].ch(), a[i - 2].ch()), ('i', 'e') | ('e', 'i')) { IE_SWAP } else { SWAP });
            }
            cur[j] = d;
            low = low.min(d);
        }
        if low > limit + 1e-4 { return None; }
        std::mem::swap(p2, p1);
        std::mem::swap(p1, cur);
    }
    let d = p1[m];
    (d <= limit + 1e-4).then_some(d)
}

fn substitution(x: char, y: char) -> f32 {
    if is_vowel(x) && is_vowel(y) || adjacent(x, y) { NEAR } else { 1. }
}

pub fn is_vowel(c: char) -> bool { matches!(c, 'a' | 'e' | 'i' | 'o' | 'u') }

/// Neighbouring keys on a QWERTY keyboard.
fn adjacent(x: char, y: char) -> bool {
    match (x, y) {
        ('a'..='z', 'a'..='z') => ADJACENT[x as usize - 'a' as usize] & 1 << (y as u32 - 'a' as u32) != 0,
        _ => false,
    }
}

/// For each letter, a bit per neighbouring letter. Rows are staggered by
/// ¼ and ¾ of a key; keys within one key's width in this row or the next
/// are neighbours.
static ADJACENT: [u32; 26] = {
    const ROWS: [&[u8]; 3] = [b"qwertyuiop", b"asdfghjkl", b"zxcvbnm"];
    const SHIFT: [i32; 3] = [0, 1, 3];
    let mut out = [0u32; 26];
    let mut r1 = 0;
    while r1 < 3 {
        let mut c1 = 0;
        while c1 < ROWS[r1].len() {
            let mut r2 = 0;
            while r2 < 3 {
                let mut c2 = 0;
                while c2 < ROWS[r2].len() {
                    let (x1, x2) = (c1 as i32 * 4 + SHIFT[r1], c2 as i32 * 4 + SHIFT[r2]);
                    let (dr, dx) = (r1 as i32 - r2 as i32, x1 - x2);
                    if (r1 != r2 || c1 != c2) && dr * dr <= 1 && dx * dx <= 16 {
                        out[(ROWS[r1][c1] - b'a') as usize] |= 1 << (ROWS[r2][c2] - b'a');
                    }
                    c2 += 1;
                }
                r2 += 1;
            }
            c1 += 1;
        }
        r1 += 1;
    }
    out
};

#[cfg(test)]
mod tests {
    use super::*;

    fn d(a: &str, b: &str) -> Option<f32> {
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        distance(&a, &b, 3., &mut Scratch::default())
    }

    #[test]
    fn typing_slips_cost_less() {
        assert_eq!(d("the", "the"), Some(0.));
        assert_eq!(d("teh", "the"), Some(SWAP));
        assert_eq!(d("wierd", "weird"), Some(IE_SWAP));
        assert_eq!(d("wierd", "wired"), Some(SWAP));
        assert_eq!(d("untill", "until"), Some(DOUBLE));
        assert_eq!(d("ocur", "occur"), Some(DOUBLE));
        assert_eq!(d("definately", "definitely"), Some(NEAR));
        assert_eq!(d("wprd", "word"), Some(NEAR));
        assert_eq!(d("wxrd", "word"), Some(1.));
        assert_eq!(d("cat", "cart"), Some(1.));
        assert_eq!(d("abc", "xyz"), Some(3.));
        assert_eq!(d("café", "cafe"), Some(1.));
    }

    #[test]
    fn bytes_and_chars_agree_and_stop_past_the_limit() {
        let mut s = Scratch::default();
        assert_eq!(distance(b"spelling", b"zzzzzzzz", 2., &mut s), None);
        assert_eq!(distance(b"recieve", b"receive", 1., &mut s), Some(IE_SWAP));
        for (a, b) in [("speling", "spelling"), ("wierd", "weird"), ("langauge", "language"), ("tounge", "tongue")] {
            let (ca, cb): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
            assert_eq!(distance(a.as_bytes(), b.as_bytes(), 3., &mut s), distance(&ca, &cb, 3., &mut s), "{a}");
        }
        assert!(!adjacent('h', 't') && adjacent('h', 'n') && adjacent('h', 'y') && adjacent('a', 'z') && !adjacent('a', 'a') && !adjacent('é', 'e'));
        assert!(adjacent('q', 'w') && adjacent('w', 'q') && !adjacent('q', 'p'));
    }
}
