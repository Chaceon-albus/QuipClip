//! The parsers of single values in an answer of ffprobe, which writes a value as a JSON number, as
//! text or as `N/A`.

use super::ProbeDataError;
use crate::time::Rational;
use serde_json::Value;

pub(super) fn required_text<'a>(
    value: Option<&'a str>,
    field: &'static str,
) -> Result<&'a str, ProbeDataError> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != "N/A")
        .ok_or(ProbeDataError::MissingField { field })
}

pub(super) fn required_json_integer(
    value: Option<&Value>,
    field: &'static str,
) -> Result<i128, ProbeDataError> {
    value
        .ok_or(ProbeDataError::MissingField { field })
        .and_then(|value| json_integer(value, field))
}

pub(super) fn json_integer(value: &Value, field: &'static str) -> Result<i128, ProbeDataError> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from)),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
    .ok_or_else(|| ProbeDataError::InvalidInteger {
        field,
        value: value.to_string(),
    })
}

pub(super) fn parse_optional_i64_value(
    value: Option<&Value>,
    field: &'static str,
) -> Result<Option<i64>, ProbeDataError> {
    let Some(value) = value else { return Ok(None) };
    if matches!(value, Value::String(text) if text.trim().is_empty() || text == "N/A") {
        return Ok(None);
    }
    let integer = json_integer(value, field)?;
    i64::try_from(integer)
        .map(Some)
        .map_err(|_| ProbeDataError::InvalidInteger {
            field,
            value: value.to_string(),
        })
}

pub(super) fn parse_optional_text_i64(
    value: Option<&str>,
    field: &'static str,
) -> Result<Option<i64>, ProbeDataError> {
    let Some(text) = value
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != "N/A")
    else {
        return Ok(None);
    };
    text.parse()
        .map(Some)
        .map_err(|_| ProbeDataError::InvalidInteger {
            field,
            value: text.to_owned(),
        })
}

pub(super) fn optional_positive_rational(value: Option<&str>) -> Option<Rational> {
    value
        .and_then(Rational::from_ffprobe)
        .filter(|value| value.num() > 0)
}

/// Parse a duration that ffprobe writes with `%f`, exactly, or `None` for anything else.
///
/// This is `metadata::parse_format_start_time`'s rule, for a duration: fixed point through
/// `Rational::from_decimal_str`, never `f64` (ADR 002), and `N/A` or any other text as unknown.
pub(super) fn parse_decimal_seconds(value: Option<&str>) -> Option<Rational> {
    let text = value
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != "N/A")?;
    Rational::from_decimal_str(text)
}

/// Parse a `sample_aspect_ratio` as ffprobe writes it, `64:45`. ffprobe writes `0:1` and `N/A`
/// for a stream that does not say, and both read as `None`, as any part that is not a positive
/// integer does.
pub(in crate::ffmpeg) fn parse_sample_aspect_ratio(value: Option<&str>) -> Option<Rational> {
    let (numerator, denominator) = value?.trim().split_once(':')?;
    let numerator: i64 = numerator.trim().parse().ok()?;
    let denominator: i64 = denominator.trim().parse().ok()?;
    if numerator <= 0 || denominator <= 0 {
        return None;
    }
    Rational::new(numerator, denominator)
}
