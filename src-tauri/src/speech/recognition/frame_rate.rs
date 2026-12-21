//! The frame rate that FFmpeg reads from the stand-in video of the audio process.
//!
//! The graph of the audio process (ADR 043) gives each piece a stand-in video,
//! `color=s=2x2:r=<num>/<den>,trim=end_frame=<frames>`, where `<num>/<den>` is the output frame rate
//! of the plan (`graph::stand_in_video_chain`). The option `r` of `color` is a video rate, and
//! `av_parse_video_rate` (libavutil/parseutils.c) reads it. The text `<num>/<den>` is not of the
//! form `<num>:<den>`, so the function evaluates it as an expression, to the `f64` quotient of the
//! two integers, and makes a ratio of that value with `av_d2q` (libavutil/rational.c).
//!
//! `av_d2q` first reduces the value to a ratio whose two terms are at most [`VIDEO_RATE_LIMIT`],
//! the limit of the first reduce. So a rate with a larger term can become another rate:
//! 2499999/100000 becomes 25/1, 1079400/36011 becomes 987709/32952, and 1/2000000 becomes
//! 1/1001000. When the first reduce gives a ratio with a term 0, as for a rate below 1/2002000,
//! `av_d2q` reduces again, with the limit `INT_MAX` (2147483647): so 1/4194304 stays as it is.
//!
//! `concat` counts the video of each piece at the rate that `color` read, so the rule of `starts`
//! reads the rate of [`stand_in_rate`].
//!
//! [`stand_in_rate`] ports that read: `av_parse_video_rate`, `av_d2q` and `av_reduce`, with the
//! wrapping 64-bit arithmetic of the C code. For each of 224288 rates, it gave the rate that
//! `av_parse_video_rate` of libavutil 9.1 gave, as a C program that linked the library read them,
//! or refused the rate as the library did. The tests pin some of those rates, and the ignored test
//! of `starts_measured` compares the port with the rate that ffprobe reports for a `color` source
//! of each rate of its list.

use crate::time::Rational;

/// The limit of the terms of the first reduce of `av_d2q`, as `av_parse_video_rate` asks for it.
/// A rate below 1/2002000 can keep larger terms, from the second reduce.
pub const VIDEO_RATE_LIMIT: i64 = 1_001_000;

/// `INT_MAX` of C: the largest term of an `AVRational`.
const INT_MAX: i64 = i32::MAX as i64;

/// The rate that FFmpeg reads from the text `<num>/<den>` of `rate` in the option `r` of the
/// `color` source, or `None` when FFmpeg refuses that text: when the ratio it makes has a
/// numerator or a denominator that is not more than 0. That is so for a rate that is not more than
/// 0, for a rate above 2147483650 (the ratio 1/0), and for a rate so small that the second reduce
/// gives 0 too.
#[must_use]
pub fn stand_in_rate(rate: Rational) -> Option<Rational> {
    // The expression reads each integer as the nearest `f64`, as `strtod` does, and divides.
    #[allow(clippy::cast_precision_loss)]
    let value = rate.num() as f64 / rate.den() as f64;
    let (num, den) = d2q(value, VIDEO_RATE_LIMIT);
    if num <= 0 || den <= 0 {
        return None;
    }
    Rational::new(i64::from(num), i64::from(den))
}

/// `av_d2q(value, max)`: a ratio near `value` whose terms are at most `max`. When that ratio has a
/// term 0, it reduces again with the limit `INT_MAX`. NaN gives 0/0, and a value further than
/// `INT_MAX` + 3 from 0 gives 1/0 or -1/0.
fn d2q(value: f64, max: i64) -> (i32, i32) {
    if value.is_nan() {
        return (0, 0);
    }
    #[allow(clippy::cast_precision_loss)]
    if value.abs() > (INT_MAX + 3) as f64 {
        return (if value < 0.0 { -1 } else { 1 }, 0);
    }
    // `frexp` gives the exponent e of `value = m * 2^e` with 0.5 <= |m| < 1, and `av_d2q` takes
    // e - 1, or 0 when that is less than 0. For |value| >= 1, e - 1 is the unbiased exponent of the
    // `f64`, at most 31 here.
    let shift = if value.abs() >= 1.0 {
        i64::try_from((value.to_bits() >> 52) & 0x7FF).unwrap_or(1023) - 1023
    } else {
        0
    };
    let den = 1_i64 << (62 - shift);
    // `den` is a power of 2, so `value * den` is exact, and it is less than 2^63.
    // - From 2^-9 up, it is a whole number of at least 2^53, and the add of 0.5 does not change it,
    //   so `reduce` gets the ratio of `value` itself. From 1 up, half of `den` gives the same
    //   ratio, so a `shift` 1 more gives the same result.
    // - From 2^-10 up to 2^-9, it is a whole number below 2^53, and the add of 0.5 rounds a half to
    //   an even number: an odd number goes up by 1 (1/1021 gives 4516832535188432, not
    //   4516832535188431).
    // - Below 2^-10, the add of 0.5 is exact, so `floor` rounds `value * den` to the nearest whole
    //   number, a half up. It is a whole number only when `value` has no part below 2^-62, as for
    //   1/2048.
    // The result is a whole number less than 2^63, so the conversion is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let scaled = (value * den as f64 + 0.5).floor() as i64;
    let mut ratio = reduce(scaled, den, max);
    if (ratio.0 == 0 || ratio.1 == 0) && value != 0.0 && max > 0 && max < INT_MAX {
        ratio = reduce(scaled, den, INT_MAX);
    }
    ratio
}

/// `av_gcd` for values that are not less than 0.
fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// `av_reduce(num, den, max)`: the ratio `num / den` with terms of at most `max`, from the
/// convergents of its continued fraction and one semiconvergent. The arithmetic wraps where the C
/// code converts to `uint64_t`, and a term is stored as an `int`, as in `AVRational`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
fn reduce(num: i64, den: i64, max: i64) -> (i32, i32) {
    let negative = (num < 0) ^ (den < 0);
    let (mut num, mut den) = (num.wrapping_abs(), den.wrapping_abs());
    let divisor = gcd(num, den);
    if divisor != 0 {
        num /= divisor;
        den /= divisor;
    }
    // `a0` and `a1` are the last two convergents, as `AVRational { num, den }`.
    let mut a0: (i32, i32) = (0, 1);
    let mut a1: (i32, i32) = (1, 0);
    if num <= max && den <= max {
        a1 = (num as i32, den as i32);
        den = 0;
    }
    // A term of an `AVRational`, converted to `uint64_t` as C converts an `int`.
    let wide = |term: i32| i64::from(term) as u64;
    while den != 0 {
        let x = (num / den) as u64;
        let next_den = (num as u64).wrapping_sub((den as u64).wrapping_mul(x)) as i64;
        let a2n = x.wrapping_mul(wide(a1.0)).wrapping_add(wide(a0.0)) as i64;
        let a2d = x.wrapping_mul(wide(a1.1)).wrapping_add(wide(a0.1)) as i64;
        if a2n > max || a2d > max {
            let mut x = x;
            if a1.0 != 0 {
                x = ((max - i64::from(a0.0)) / i64::from(a1.0)) as u64;
            }
            if a1.1 != 0 {
                x = x.min(((max - i64::from(a0.1)) / i64::from(a1.1)) as u64);
            }
            let left = (den as u64).wrapping_mul(
                2_u64
                    .wrapping_mul(x)
                    .wrapping_mul(wide(a1.1))
                    .wrapping_add(wide(a0.1)),
            );
            let right = (num as u64).wrapping_mul(wide(a1.1));
            if left > right {
                a1 = (
                    x.wrapping_mul(wide(a1.0)).wrapping_add(wide(a0.0)) as i32,
                    x.wrapping_mul(wide(a1.1)).wrapping_add(wide(a0.1)) as i32,
                );
            }
            break;
        }
        a0 = a1;
        a1 = (a2n as i32, a2d as i32);
        num = den;
        den = next_den;
    }
    (if negative { a1.0.wrapping_neg() } else { a1.0 }, a1.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(num: i64, den: i64) -> Rational {
        Rational::new(num, den).unwrap()
    }

    /// Rates and the rate that `av_parse_video_rate` of libavutil 9.1 gave for the text
    /// `<num>/<den>`, read with a C program that links that library. ffprobe gave the same rates
    /// for the `color` sources of the first four.
    const READ_BY_FFMPEG: [((i64, i64), (i64, i64)); 16] = [
        ((2_499_999, 100_000), (25, 1)),
        ((1_079_400, 36_011), (987_709, 32_952)),
        ((2_000_000, 1), (1_001_000, 1)),
        ((1, 2_000_000), (1, 1_001_000)),
        ((1, 3_000_000_000), (1, 2_147_483_647)),
        ((9_007_199_254_740_991, 360_287_970_189_639), (25, 1)),
        ((1_001_001, 1), (1_001_000, 1)),
        ((1_001_000, 1), (1_001_000, 1)),
        ((1_001_000, 1_000_999), (1_001_000, 1_000_999)),
        ((1_001_001, 1_001_000), (1_001_000, 1_000_999)),
        ((30_000_001, 1_000_000), (30, 1)),
        ((299_999, 10_000), (299_999, 10_000)),
        ((2_997_003, 100_000), (979_001, 32_666)),
        ((60_000_001, 1_000_000), (60, 1)),
        ((1_200_000, 50_003), (616_667, 25_696)),
        ((23_976_023, 1_000_000), (858_965, 35_826)),
    ];

    #[test]
    fn the_port_reads_each_rate_as_libavutil_read_it() {
        for ((num, den), (read_num, read_den)) in READ_BY_FFMPEG {
            assert_eq!(
                stand_in_rate(r(num, den)),
                Some(r(read_num, read_den)),
                "{num}/{den}"
            );
        }
    }

    #[test]
    fn a_rate_below_1_in_2002000_takes_the_second_reduce() {
        // The first reduce gives 0, so the second, with the limit INT_MAX, decides. libavutil and
        // ffprobe kept 1/4194304. At 1/2002000 and above, the first reduce gives 1/1001000.
        for ((num, den), (read_num, read_den)) in [
            ((1, 4_194_304), (1, 4_194_304)),
            ((1, 2_002_001), (1, 2_002_001)),
            ((1, 2_002_000), (1, 1_001_000)),
            ((1, 2_001_999), (1, 1_001_000)),
            ((3, 4_000_000), (1, 1_001_000)),
        ] {
            assert_eq!(
                stand_in_rate(r(num, den)),
                Some(r(read_num, read_den)),
                "{num}/{den}"
            );
        }
        // 1/1021 scales to an odd whole number, which the add of 0.5 raises by 1, and 1/2048, below
        // 2^-10, scales to a whole number. libavutil kept both.
        assert_eq!(stand_in_rate(r(1, 1_021)), Some(r(1, 1_021)));
        assert_eq!(stand_in_rate(r(1, 2_048)), Some(r(1, 2_048)));
    }

    #[test]
    fn a_rate_below_one_frame_in_1001000_s_keeps_the_rounding_of_av_d2q() {
        // For these three rates, below 2^-10, `value * 2^62` is not a whole number, so the scale
        // 2^62 and the rounding to the nearest whole number decide the second reduce, with the
        // limit INT_MAX. libavutil gave these three ratios. The scale 2^61 gives 16/1493802145 for
        // the second rate and 55/1878210973 for the third, and a rounding down gives 2/1662012391
        // for the first rate and 55/1878210973 for the third.
        for ((num, den), (read_num, read_den)) in [
            ((6_303_906, 5_238_584_939_502_562), (1, 831_006_195)),
            ((82_891_896, 7_739_005_753_110_829), (15, 1_400_439_511)),
            ((257_910_158, 8_807_448_887_163_610), (12, 409_791_485)),
        ] {
            assert_eq!(
                stand_in_rate(r(num, den)),
                Some(r(read_num, read_den)),
                "{num}/{den}"
            );
        }
    }

    #[test]
    fn a_rate_with_small_terms_stays_as_it_is() {
        for (num, den) in [
            (24_000, 1_001),
            (24, 1),
            (25, 1),
            (30_000, 1_001),
            (30, 1),
            (50, 1),
            (60_000, 1_001),
            (60, 1),
            (112, 1),
            (960, 1),
            (1, 1),
            (1, 1_000_000),
        ] {
            assert_eq!(stand_in_rate(r(num, den)), Some(r(num, den)), "{num}/{den}");
        }
    }

    #[test]
    fn a_rate_that_ffmpeg_refuses_gives_none() {
        // libavutil refused each of these texts. A rate that is not more than 0.
        assert_eq!(stand_in_rate(r(0, 1)), None);
        assert_eq!(stand_in_rate(r(-25, 1)), None);
        // Above 2147483650 the ratio has the denominator 0.
        assert_eq!(stand_in_rate(r(3_000_000_000, 1)), None);
        assert_eq!(stand_in_rate(r(2_147_483_651, 1)), None);
        assert_eq!(stand_in_rate(r(2_147_483_650, 1)), Some(r(1_001_000, 1)));
        // A rate so small that the ratio is 0 also with the limit INT_MAX: libavutil gave 0/1 and
        // refused it.
        assert_eq!(stand_in_rate(r(1, 9_007_199_254_740_991)), None);
    }

    #[test]
    fn reduce_and_d2q_follow_the_c_code() {
        // Each value is what `av_d2q` or `av_reduce` of libavutil 9.1 gave for the same input.
        // Pi with terms of at most 1000 is 355/113.
        assert_eq!(d2q(std::f64::consts::PI, 1_000), (355, 113));
        // Within the limit, the ratio only loses its common factor.
        assert_eq!(reduce(6, 4, 1_000), (3, 2));
        assert_eq!(reduce(-6, 4, 1_000), (-3, 2));
        assert_eq!(reduce(6, -4, 1_000), (-3, 2));
        assert_eq!(reduce(0, 5, 1_000), (0, 1));
        // With no common factor to remove, the ratio 0/0 stays as it is, and the loop would give
        // 1/0.
        assert_eq!(reduce(0, 0, 1_000), (0, 0));
        assert_eq!(reduce(5, 0, 1_000), (1, 0));
        assert_eq!(d2q(f64::NAN, 1_000), (0, 0));
        assert_eq!(d2q(-3e9, 1_000), (-1, 0));
        assert_eq!(gcd(0, 7), 7);
        assert_eq!(gcd(12, 18), 6);
    }
}
