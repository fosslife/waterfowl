//! PostgreSQL's binary wire format → its text output, for types sqlx has no
//! decoder for.
//!
//! Each function takes the bytes the server sends in binary format (its
//! `*send` function) and returns what the server's `*out` function would
//! print, so a cell reads the same as `SELECT col::text` and an export can be
//! fed straight back in. `None` means the bytes weren't shaped as expected;
//! the caller falls back to a placeholder.
//!
//! Timestamps print in UTC, which is what sqlx sets the session to, so they
//! match the server's text for the same connection.

use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};
use serde_json::Value;

/// Big-endian cursor over a binary value.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }

    fn i16(&mut self) -> Option<i16> {
        self.u16().map(|v| v as i16)
    }

    fn i32(&mut self) -> Option<i32> {
        let b = self.take(4)?;
        Some(i32::from_be_bytes(b.try_into().ok()?))
    }

    fn i64(&mut self) -> Option<i64> {
        let b = self.take(8)?;
        Some(i64::from_be_bytes(b.try_into().ok()?))
    }

    /// A non-negative `int32` count, as a `usize`.
    fn count(&mut self) -> Option<usize> {
        let b = self.take(4)?;
        usize::try_from(i32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok()
    }

    fn f64(&mut self) -> Option<f64> {
        let b = self.take(8)?;
        Some(f64::from_be_bytes(b.try_into().ok()?))
    }

    /// A NUL-terminated string.
    fn cstr(&mut self) -> Option<&'a str> {
        let end = self.0.iter().position(|&b| b == 0)?;
        let s = std::str::from_utf8(&self.0[..end]).ok()?;
        self.0 = &self.0[end + 1..];
        Some(s)
    }

    /// Succeeds only if every byte was consumed: trailing bytes mean the
    /// value wasn't the shape we decoded it as.
    fn finish<T>(self, value: T) -> Option<T> {
        self.0.is_empty().then_some(value)
    }
}

/// A `float8` as `float8out` prints it with the default
/// `extra_float_digits = 1`: the shortest string that round-trips, switching
/// to exponent notation below 1e-4 or from 1e15 up.
pub fn float8(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    // `{:e}` is also shortest-round-trip, as `d.ddde<exp>`.
    let sci = format!("{f:e}");
    let (mantissa, exp) = sci.split_once('e').expect("`{:e}` always has an exponent");
    let exp: i32 = exp.parse().expect("`{:e}` exponent is an integer");
    if f != 0.0 && !(-4..15).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exp.abs())
    } else {
        format!("{f}")
    }
}

fn point(r: &mut Reader) -> Option<String> {
    Some(format!("({},{})", float8(r.f64()?), float8(r.f64()?)))
}

fn points(r: &mut Reader, n: usize) -> Option<String> {
    let pts = (0..n).map(|_| point(r)).collect::<Option<Vec<_>>>()?;
    Some(pts.join(","))
}

/// `{A,B,C}`, the line `Ax + By + C = 0`.
pub fn line(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let s = format!(
        "{{{},{},{}}}",
        float8(r.f64()?),
        float8(r.f64()?),
        float8(r.f64()?)
    );
    r.finish(s)
}

/// `[(x1,y1),(x2,y2)]`.
pub fn lseg(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let s = format!("[{}]", points(&mut r, 2)?);
    r.finish(s)
}

/// `((x,y),...)` when closed, `[(x,y),...]` when open.
pub fn path(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let closed = r.u8()? != 0;
    let n = r.count()?;
    let pts = points(&mut r, n)?;
    let s = if closed {
        format!("({pts})")
    } else {
        format!("[{pts}]")
    };
    r.finish(s)
}

/// `((x,y),...)`.
pub fn polygon(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let n = r.count()?;
    let s = format!("({})", points(&mut r, n)?);
    r.finish(s)
}

/// `<(x,y),r>`.
pub fn circle(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let s = format!("<{},{}>", point(&mut r)?, float8(r.f64()?));
    r.finish(s)
}

/// `(x,y)`.
pub fn point_text(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let s = point(&mut r)?;
    r.finish(s)
}

/// `(x1,y1),(x2,y2)`: upper-right corner, then lower-left.
pub fn box_text(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let s = points(&mut r, 2)?;
    r.finish(s)
}

/// Six bytes as `08:00:2b:01:02:03`.
pub fn macaddr(bytes: &[u8]) -> Option<String> {
    (bytes.len() == 6).then(|| hex_pairs(bytes))
}

/// Eight bytes as `08:00:2b:01:02:03:04:05`.
pub fn macaddr8(bytes: &[u8]) -> Option<String> {
    (bytes.len() == 8).then(|| hex_pairs(bytes))
}

fn hex_pairs(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// `inet` and `cidr`: family, prefix length, cidr flag, address length,
/// address. An `inet` prints its prefix only when it isn't the full width;
/// a `cidr` always does.
pub fn inet(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let family = r.u8()?;
    let bits = r.u8()?;
    let is_cidr = r.u8()? != 0;
    let len = usize::from(r.u8()?);
    let addr = r.take(len)?;
    let (addr, max_bits) = match (family, len) {
        (2, 4) => (
            std::net::IpAddr::from(<[u8; 4]>::try_from(addr).ok()?),
            32,
        ),
        (3, 16) => (
            std::net::IpAddr::from(<[u8; 16]>::try_from(addr).ok()?),
            128,
        ),
        _ => return None,
    };
    let s = if is_cidr || bits != max_bits {
        format!("{addr}/{bits}")
    } else {
        addr.to_string()
    };
    r.finish(s)
}

/// `money` in cents as `cash_out` prints it under the C locale:
/// `-$1,234.56`. Exact, where going through a float loses cents.
pub fn money(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let cents = r.i64()?;
    let abs = cents.unsigned_abs();
    let whole = (abs / 100).to_string();
    let mut grouped = String::with_capacity(whole.len() + whole.len() / 3);
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let sign = if cents < 0 { "-" } else { "" };
    r.finish(format!("{sign}${grouped}.{:02}", abs % 100))
}

/// `.ffffff` with trailing zeros dropped, or nothing for whole seconds.
fn fraction(micros: u32) -> String {
    if micros == 0 {
        return String::new();
    }
    let s = format!(".{micros:06}");
    s.trim_end_matches('0').to_string()
}

/// `HH:MM:SS[.ffffff]` from microseconds since midnight.
pub fn time_of_day(micros: i64) -> Option<String> {
    if !(0..=86_400_000_000).contains(&micros) {
        return None;
    }
    let secs = micros / 1_000_000;
    Some(format!(
        "{:02}:{:02}:{:02}{}",
        secs / 3600,
        secs / 60 % 60,
        secs % 60,
        fraction((micros % 1_000_000) as u32)
    ))
}

/// `timetz`: time of day, then the zone in seconds *west* of UTC, printed
/// as `+HH[:MM[:SS]]` east of UTC.
pub fn timetz(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let time = time_of_day(r.i64()?)?;
    let east = -r.i32()?;
    let sign = if east < 0 { '-' } else { '+' };
    let east = east.unsigned_abs();
    let mut zone = format!("{sign}{:02}", east / 3600);
    if east % 3600 != 0 {
        zone.push_str(&format!(":{:02}", east / 60 % 60));
        if east % 60 != 0 {
            zone.push_str(&format!(":{:02}", east % 60));
        }
    }
    r.finish(format!("{time}{zone}"))
}

fn epoch() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2000, 1, 1)
        .expect("valid date")
        .and_hms_opt(0, 0, 0)
        .expect("valid time")
}

/// `date` as days since 2000-01-01, `int32` max and min meaning ±infinity.
pub fn date_days(days: i32) -> Option<Result<NaiveDate, &'static str>> {
    match days {
        i32::MAX => Some(Err("infinity")),
        i32::MIN => Some(Err("-infinity")),
        _ => epoch()
            .date()
            .checked_add_signed(chrono::Duration::days(i64::from(days)))
            .map(Ok),
    }
}

/// `timestamp` as microseconds since 2000-01-01, `int64` max and min
/// meaning ±infinity.
pub fn timestamp_micros(micros: i64) -> Option<Result<NaiveDateTime, &'static str>> {
    match micros {
        i64::MAX => Some(Err("infinity")),
        i64::MIN => Some(Err("-infinity")),
        _ => epoch()
            .checked_add_signed(chrono::Duration::microseconds(micros))
            .map(Ok),
    }
}

/// `YYYY-MM-DD`, with ` BC` for years before 1 (chrono's year 0 is 1 BC).
fn iso_date(d: NaiveDate) -> (String, &'static str) {
    let (year, era) = if d.year() <= 0 {
        (1 - d.year(), " BC")
    } else {
        (d.year(), "")
    };
    (format!("{year:04}-{:02}-{:02}", d.month(), d.day()), era)
}

/// A `date` range bound, as `date_out` prints it.
pub fn date(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let s = match date_days(r.i32()?)? {
        Ok(d) => {
            let (date, era) = iso_date(d);
            format!("{date}{era}")
        }
        Err(inf) => inf.to_string(),
    };
    r.finish(s)
}

fn timestamp_with(bytes: &[u8], zone: &str) -> Option<String> {
    let mut r = Reader(bytes);
    let s = match timestamp_micros(r.i64()?)? {
        Ok(ts) => {
            let (date, era) = iso_date(ts.date());
            format!(
                "{date} {:02}:{:02}:{:02}{}{zone}{era}",
                ts.hour(),
                ts.minute(),
                ts.second(),
                fraction(ts.nanosecond() / 1000)
            )
        }
        Err(inf) => inf.to_string(),
    };
    r.finish(s)
}

/// A `timestamp` range bound, as `timestamp_out` prints it.
pub fn timestamp(bytes: &[u8]) -> Option<String> {
    timestamp_with(bytes, "")
}

/// A `timestamptz` range bound, in UTC.
pub fn timestamptz(bytes: &[u8]) -> Option<String> {
    timestamp_with(bytes, "+00")
}

/// An `int4` range bound.
pub fn int4(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let s = r.i32()?.to_string();
    r.finish(s)
}

/// An `int8` range bound.
pub fn int8(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let s = r.i64()?.to_string();
    r.finish(s)
}

/// Most dimensions PostgreSQL allows an array (`MAXDIM`).
const MAX_ARRAY_DIMS: usize = 6;

/// An array: dimension count, a has-nulls flag, the element type's OID, each
/// dimension's length and lower bound, then each element as a length
/// (`-1` for NULL) and its bytes. Becomes nested JSON arrays, one level per
/// dimension, with `null` for NULL elements. Lower bounds other than 1 are
/// dropped; JSON has nowhere to put them.
pub fn array(bytes: &[u8], element: impl Fn(&[u8]) -> Option<Value>) -> Option<Value> {
    let mut r = Reader(bytes);
    let ndim = r.count()?;
    if ndim > MAX_ARRAY_DIMS {
        return None;
    }
    r.i32()?; // has-nulls flag
    r.take(4)?; // element type OID
    if ndim == 0 {
        return r.finish(Value::Array(Vec::new()));
    }
    let mut dims = Vec::with_capacity(ndim);
    for _ in 0..ndim {
        dims.push(r.count()?);
        r.i32()?; // lower bound
    }
    let total = dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d))?;
    // Every element takes at least its 4-byte length, so a count the bytes
    // can't hold is malformed, and capping the allocation by it is safe.
    if total > r.0.len() / 4 {
        return None;
    }
    let mut flat = Vec::with_capacity(total);
    for _ in 0..total {
        let len = r.i32()?;
        flat.push(if len == -1 {
            Value::Null
        } else {
            element(r.take(usize::try_from(len).ok()?)?)?
        });
    }
    let mut flat = flat.into_iter();
    let nested = nest(&mut flat, &dims);
    r.finish(nested)
}

fn nest(flat: &mut std::vec::IntoIter<Value>, dims: &[usize]) -> Value {
    match dims {
        [len] => Value::Array(flat.take(*len).collect()),
        [len, inner @ ..] => Value::Array((0..*len).map(|_| nest(flat, inner)).collect()),
        [] => Value::Array(Vec::new()),
    }
}

/// `bit` and `varbit`: a bit count, then the bits packed high-first.
pub fn bits(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let len = r.count()?;
    let packed = r.take(len.div_ceil(8))?;
    let s = (0..len)
        .map(|i| {
            if packed[i / 8] & (0x80 >> (i % 8)) != 0 {
                '1'
            } else {
                '0'
            }
        })
        .collect();
    r.finish(s)
}

/// `numeric`: base-10000 digit groups, the weight of the first group, a sign
/// word and the display scale. Printed to exactly `dscale` decimals, as
/// `numeric_out` does: `1.50` stays `1.50`, which a decimal type that drops
/// the scale would print as `1.5` or `1.5000`.
pub fn numeric(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let ndigits = usize::from(r.u16()?);
    let weight = i32::from(r.i16()?);
    let sign = r.u16()?;
    let dscale = usize::from(r.u16()?);
    let digits = (0..ndigits).map(|_| r.u16()).collect::<Option<Vec<_>>>()?;
    if digits.iter().any(|&d| d > 9999) {
        return None;
    }
    let s = match sign {
        0xC000 => "NaN".to_string(),
        0xD000 => "Infinity".to_string(),
        0xF000 => "-Infinity".to_string(),
        0x0000 | 0x4000 => {
            // The group at power-of-10000 position `p`.
            let group = |p: i32| -> u16 {
                usize::try_from(weight - p)
                    .ok()
                    .and_then(|i| digits.get(i).copied())
                    .unwrap_or(0)
            };
            let mut s = String::new();
            if sign == 0x4000 {
                s.push('-');
            }
            if weight < 0 {
                s.push('0');
            } else {
                s.push_str(&group(weight).to_string());
                for p in (0..weight).rev() {
                    s.push_str(&format!("{:04}", group(p)));
                }
            }
            if dscale > 0 {
                let mut frac = String::with_capacity(dscale + 4);
                let mut p = -1;
                while frac.len() < dscale {
                    frac.push_str(&format!("{:04}", group(p)));
                    p -= 1;
                }
                frac.truncate(dscale);
                s.push('.');
                s.push_str(&frac);
            }
            s
        }
        _ => return None,
    };
    r.finish(s)
}

/// Range flags, from `rangetypes.h`.
const RANGE_EMPTY: u8 = 0x01;
const RANGE_LB_INC: u8 = 0x02;
const RANGE_UB_INC: u8 = 0x04;
const RANGE_LB_INF: u8 = 0x08;
const RANGE_UB_INF: u8 = 0x10;

/// A range whose bounds `bound` decodes: `[lo,hi)`, `(,hi]`, `empty`. A bound
/// is quoted when its text would otherwise read as range syntax.
pub fn range(bytes: &[u8], bound: fn(&[u8]) -> Option<String>) -> Option<String> {
    let mut r = Reader(bytes);
    let flags = r.u8()?;
    if flags & RANGE_EMPTY != 0 {
        return r.finish("empty".to_string());
    }
    let mut read_bound = |infinite: bool| -> Option<String> {
        if infinite {
            return Some(String::new());
        }
        let len = r.count()?;
        Some(range_bound_escape(&bound(r.take(len)?)?))
    };
    let lower = read_bound(flags & RANGE_LB_INF != 0)?;
    let upper = read_bound(flags & RANGE_UB_INF != 0)?;
    let s = format!(
        "{}{lower},{upper}{}",
        if flags & RANGE_LB_INC != 0 { '[' } else { '(' },
        if flags & RANGE_UB_INC != 0 { ']' } else { ')' },
    );
    r.finish(s)
}

/// `range_bound_escape`: quote an empty bound or one containing range
/// syntax or whitespace, doubling `"` and `\` inside the quotes.
fn range_bound_escape(s: &str) -> String {
    let needs_quotes = s.is_empty()
        || s.chars().any(|c| {
            matches!(c, '"' | '\\' | '(' | ')' | '[' | ']' | ',') || c.is_ascii_whitespace()
        });
    if !needs_quotes {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push(c);
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// A lexeme or query operand in quotes, `'` and `\` doubled.
fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if c == '\'' || c == '\\' {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// `'lexeme':1A,2 'other'`: each lexeme with its positions, a position's
/// weight letter shown unless it's the default `D`.
pub fn tsvector(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let n = r.count()?;
    let mut entries = Vec::with_capacity(n);
    for _ in 0..n {
        let mut entry = quoted(r.cstr()?);
        let npos = r.u16()?;
        for i in 0..npos {
            let pos = r.u16()?;
            entry.push(if i == 0 { ':' } else { ',' });
            entry.push_str(&(pos & 0x3fff).to_string());
            match pos >> 14 {
                3 => entry.push('A'),
                2 => entry.push('B'),
                1 => entry.push('C'),
                _ => {}
            }
        }
        entries.push(entry);
    }
    r.finish(entries.join(" "))
}

enum QueryItem<'a> {
    Operand {
        text: &'a str,
        weight: u8,
        prefix: bool,
    },
    Not,
    And,
    Or,
    Phrase(i16),
}

impl QueryItem<'_> {
    /// Binding strength, as `tsearch_op_priority`.
    fn priority(&self) -> i32 {
        match self {
            QueryItem::Not => 4,
            QueryItem::Phrase(_) => 3,
            QueryItem::And => 2,
            QueryItem::Or => 1,
            QueryItem::Operand { .. } => 0,
        }
    }
}

/// The query tree, stored operator-first: an operator's right operand comes
/// right after it, then its left.
pub fn tsquery(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    let n = r.count()?;
    let mut items = Vec::with_capacity(n);
    for _ in 0..n {
        let item = match r.u8()? {
            1 => {
                let weight = r.u8()?;
                let prefix = r.u8()? != 0;
                QueryItem::Operand {
                    text: r.cstr()?,
                    weight,
                    prefix,
                }
            }
            2 => match r.u8()? {
                1 => QueryItem::Not,
                2 => QueryItem::And,
                3 => QueryItem::Or,
                4 => QueryItem::Phrase(r.i16()?),
                _ => return None,
            },
            _ => return None,
        };
        items.push(item);
    }
    if items.is_empty() {
        return r.finish(String::new());
    }

    let mut next = 0;
    let s = infix(&items, &mut next, -1, false)?;
    if next != items.len() {
        return None;
    }
    r.finish(s)
}

/// Prints the subtree at `items[*next]` and advances past it, parenthesizing
/// exactly as `tsquery.c`'s `infix` does, so the text matches the server's.
fn infix(
    items: &[QueryItem],
    next: &mut usize,
    parent: i32,
    right_of_phrase: bool,
) -> Option<String> {
    let item = items.get(*next)?;
    *next += 1;
    let priority = item.priority();
    let (open, close) = ("( ", " )");

    Some(match item {
        QueryItem::Operand {
            text,
            weight,
            prefix,
        } => {
            let mut s = quoted(text);
            if *weight != 0 || *prefix {
                s.push(':');
                if *prefix {
                    s.push('*');
                }
                for (bit, letter) in [(3, 'A'), (2, 'B'), (1, 'C'), (0, 'D')] {
                    if weight & (1 << bit) != 0 {
                        s.push(letter);
                    }
                }
            }
            s
        }
        QueryItem::Not => {
            let operand = infix(items, next, priority, false)?;
            if priority < parent {
                format!("{open}!{operand}{close}")
            } else {
                format!("!{operand}")
            }
        }
        QueryItem::And | QueryItem::Or | QueryItem::Phrase(_) => {
            let is_phrase = matches!(item, QueryItem::Phrase(_));
            let right = infix(items, next, priority, is_phrase)?;
            let left = infix(items, next, priority, false)?;
            let op = match item {
                QueryItem::And => "&".to_string(),
                QueryItem::Or => "|".to_string(),
                QueryItem::Phrase(1) => "<->".to_string(),
                QueryItem::Phrase(d) => format!("<{d}>"),
                _ => unreachable!(),
            };
            let s = format!("{left} {op} {right}");
            if priority < parent || (is_phrase && right_of_phrase) {
                format!("{open}{s}{close}")
            } else {
                s
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(values: &[f64]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    #[test]
    fn floats_print_like_float8out() {
        assert_eq!(float8(1.0), "1");
        assert_eq!(float8(-0.73), "-0.73");
        assert_eq!(float8(0.0), "0");
        assert_eq!(float8(-0.0), "-0");
        assert_eq!(float8(0.0001), "0.0001");
        assert_eq!(float8(0.00001), "1e-05");
        assert_eq!(float8(123456789012345.0), "123456789012345");
        assert_eq!(float8(1e15), "1e+15");
        assert_eq!(float8(1.5e300), "1.5e+300");
        assert_eq!(float8(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(float8(f64::NAN), "NaN");
        assert_eq!(float8(f64::NEG_INFINITY), "-Infinity");
    }

    #[test]
    fn geometric_shapes() {
        assert_eq!(line(&f(&[1.0, -2.5, 3.0])).unwrap(), "{1,-2.5,3}");
        assert_eq!(lseg(&f(&[0.0, 1.0, 2.0, 3.0])).unwrap(), "[(0,1),(2,3)]");
        assert_eq!(circle(&f(&[1.0, 2.0, 0.5])).unwrap(), "<(1,2),0.5>");

        let mut closed = vec![1, 0, 0, 0, 2];
        closed.extend(f(&[0.0, 0.0, 1.0, 1.0]));
        assert_eq!(path(&closed).unwrap(), "((0,0),(1,1))");
        closed[0] = 0;
        assert_eq!(path(&closed).unwrap(), "[(0,0),(1,1)]");

        let mut poly = vec![0, 0, 0, 1];
        poly.extend(f(&[5.0, 6.0]));
        assert_eq!(polygon(&poly).unwrap(), "((5,6))");
    }

    #[test]
    fn short_or_long_input_is_rejected() {
        assert_eq!(line(&f(&[1.0, 2.0])), None);
        assert_eq!(circle(&f(&[1.0, 2.0, 3.0, 4.0])), None);
        assert_eq!(macaddr8(&[1, 2, 3, 4, 5, 6]), None);
        assert_eq!(bits(&[0, 0, 0, 9, 0xff]), None);
        assert_eq!(polygon(&[0xff, 0xff, 0xff, 0xff]), None);
    }

    #[test]
    fn bit_strings_keep_their_length() {
        assert_eq!(bits(&[0, 0, 0, 8, 0x61]).unwrap(), "01100001");
        assert_eq!(bits(&[0, 0, 0, 3, 0xa0]).unwrap(), "101");
        assert_eq!(bits(&[0, 0, 0, 0]).unwrap(), "");
    }

    #[test]
    fn macaddr8_is_lowercase_hex_pairs() {
        assert_eq!(
            macaddr8(&[0x08, 0x00, 0x2b, 0x01, 0x02, 0x03, 0x04, 0xff]).unwrap(),
            "08:00:2b:01:02:03:04:ff"
        );
    }

    #[test]
    fn tsvector_positions_weights_and_quoting() {
        let mut v = vec![0, 0, 0, 2];
        v.extend(b"it's\0");
        v.extend([0, 2, 0xc0, 1, 0, 7]); // 1A, 7
        v.extend(b"a\\b\0");
        v.extend([0, 0]);
        assert_eq!(tsvector(&v).unwrap(), r"'it''s':1A,7 'a\\b'");
        assert_eq!(tsvector(&[0, 0, 0, 0]).unwrap(), "");
    }

    #[test]
    fn tsquery_operators_and_operands() {
        // 'adeptio' & 'iure', as the server sent it.
        let mut q = vec![0, 0, 0, 3, 2, 2, 1, 0, 0];
        q.extend(b"iure\0");
        q.extend([1, 0, 0]);
        q.extend(b"adeptio\0");
        assert_eq!(tsquery(&q).unwrap(), "'adeptio' & 'iure'");

        // !'a':*AB
        let mut q = vec![0, 0, 0, 2, 2, 1, 1, 0b1100, 1];
        q.extend(b"a\0");
        assert_eq!(tsquery(&q).unwrap(), "!'a':*AB");

        assert_eq!(tsquery(&[0, 0, 0, 0]).unwrap(), "");
        // An operator with nothing after it.
        assert_eq!(tsquery(&[0, 0, 0, 1, 2, 2]), None);
    }

    fn numeric_bytes(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend((digits.len() as u16).to_be_bytes());
        b.extend(weight.to_be_bytes());
        b.extend(sign.to_be_bytes());
        b.extend(dscale.to_be_bytes());
        for d in digits {
            b.extend(d.to_be_bytes());
        }
        b
    }

    #[test]
    fn numeric_keeps_its_display_scale() {
        assert_eq!(
            numeric(&numeric_bytes(0, 0, 2, &[34, 7200])).unwrap(),
            "34.72"
        );
        assert_eq!(
            numeric(&numeric_bytes(0, 0, 2, &[1, 5000])).unwrap(),
            "1.50"
        );
        assert_eq!(numeric(&numeric_bytes(0, 0, 0, &[])).unwrap(), "0");
        assert_eq!(numeric(&numeric_bytes(0, 0, 2, &[])).unwrap(), "0.00");
        assert_eq!(
            numeric(&numeric_bytes(1, 0x4000, 0, &[1, 0])).unwrap(),
            "-10000"
        );
        assert_eq!(
            numeric(&numeric_bytes(-2, 0, 6, &[1200])).unwrap(),
            "0.000012"
        );
        assert_eq!(numeric(&numeric_bytes(0, 0xC000, 0, &[])).unwrap(), "NaN");
        assert_eq!(
            numeric(&numeric_bytes(0, 0xF000, 0, &[])).unwrap(),
            "-Infinity"
        );
        assert_eq!(numeric(&numeric_bytes(0, 0, 0, &[10000])), None);
    }

    #[test]
    fn ranges_print_bounds_and_emptiness() {
        let n = |v: &[u16]| numeric_bytes(0, 0, 1, v);
        let mut b = vec![RANGE_LB_INC];
        for bound in [n(&[1, 5000]), n(&[2])] {
            b.extend((bound.len() as i32).to_be_bytes());
            b.extend(bound);
        }
        assert_eq!(range(&b, numeric).unwrap(), "[1.5,2.0)");

        let mut b = vec![RANGE_LB_INF | RANGE_UB_INC];
        let bound = n(&[3]);
        b.extend((bound.len() as i32).to_be_bytes());
        b.extend(bound);
        assert_eq!(range(&b, numeric).unwrap(), "(,3.0]");

        assert_eq!(
            range(&[RANGE_LB_INF | RANGE_UB_INF], numeric).unwrap(),
            "(,)"
        );
        assert_eq!(range(&[RANGE_EMPTY], numeric).unwrap(), "empty");
        assert_eq!(range_bound_escape("a b"), "\"a b\"");
        assert_eq!(range_bound_escape("x\"y"), "\"x\"\"y\"");
    }
}
