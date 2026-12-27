pub(crate) const HUGE: f64 = 1e300;
pub(crate) const FRAC_2_SQRT_PI: f64 = 5.641_895_835_477_563e-1;

/// pureoffice: the recurrences take one step per order. Beyond this many a cell
/// would take from 0.1 s to forever.
pub(crate) const MAX_ORDER: i32 = 10_000_000;

/// pureoffice: what to give for an order beyond `MAX_ORDER`, where the function is
/// less than e^`log_bound`: 0 if that is less than any number, or else no result.
pub(crate) fn beyond_max_order(log_bound: f64) -> f64 {
    if log_bound < -745.2 {
        0.0
    } else {
        f64::NAN
    }
}

pub(crate) fn high_word(x: f64) -> i32 {
    let [_, _, _, _, a1, a2, a3, a4] = x.to_ne_bytes();
    // let binding = x.to_ne_bytes();
    // let high = <&[u8; 4]>::try_from(&binding[4..8]).expect("");
    i32::from_ne_bytes([a1, a2, a3, a4])
}

pub(crate) fn split_words(x: f64) -> (i32, i32) {
    let [a1, a2, a3, a4, b1, b2, b3, b4] = x.to_ne_bytes();
    // let binding = x.to_ne_bytes();
    // let high = <&[u8; 4]>::try_from(&binding[4..8]).expect("");
    (
        i32::from_ne_bytes([a1, a2, a3, a4]),
        i32::from_ne_bytes([b1, b2, b3, b4]),
    )
}
