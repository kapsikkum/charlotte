//! Small, dependency-free helpers: base64, RFC 3339, SHA-256 hex.

use sha2::{Digest, Sha256};

/// Lowercase hex SHA-256 digest. The index and `verify_asset` share this.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Parse the RFC 3339 subset the protocol uses.
///
/// Accepted: `YYYY-MM-DDTHH:MM:SSZ`, `YYYY-MM-DDTHH:MM:SS+00:00`,
/// fractional seconds, and explicit `±HH:MM` offsets (normalised to UTC).
/// Rejected: missing offset, impossible dates, trailing garbage.
pub fn parse_rfc3339(input: &str) -> Option<u64> {
    let s = input.trim();
    let b = s.as_bytes();
    if b.len() < 20 {
        return None;
    }
    if b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }

    let year = parse_num(&b[0..4])? as i64;
    let month = parse_num(&b[5..7])?;
    let day = parse_num(&b[8..10])?;
    let hour = parse_num(&b[11..13])?;
    let minute = parse_num(&b[14..16])?;
    let second = parse_num(&b[17..19])?;

    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > days_in_month || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // A leap second is clamped onto the previous second for comparison purposes.
    let second = second.min(59);

    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return None;
        }
    }

    let offset_seconds = match b.get(i) {
        Some(b'Z' | b'z') => {
            i += 1;
            0
        }
        Some(sign @ (b'+' | b'-')) => {
            if b.len() < i + 6 || b[i + 3] != b':' {
                return None;
            }
            let hours = parse_num(&b[i + 1..i + 3])? as i64;
            let minutes = parse_num(&b[i + 4..i + 6])? as i64;
            if hours > 23 || minutes > 59 {
                return None;
            }
            i += 6;
            let magnitude = hours * 3600 + minutes * 60;
            if *sign == b'+' { magnitude } else { -magnitude }
        }
        _ => return None,
    };
    if i != b.len() {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let unix = days * 86_400 + hour as i64 * 3_600 + minute as i64 * 60 + second as i64
        - offset_seconds;
    u64::try_from(unix).ok()
}

fn parse_num(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    let mut value = 0u32;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
    }
    Some(value)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month as i64 + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day as i64 - 1;
    let day_of_era =
        year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Standard padded base64. Used by repo tooling and tests.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let combined = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((combined >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((combined >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((combined >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(combined & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Standard padded base64. Padding is optional on input. `None` on any
/// character outside the alphabet, data after padding, or a bad final group.
pub(crate) fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Some(Vec::new());
    }

    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 3);
    let mut accumulator = 0u32;
    let mut bits = 0u32;
    let mut padding = 0usize;

    for &byte in bytes {
        if byte == b'=' {
            padding += 1;
            if padding > 2 {
                return None;
            }
            continue;
        }
        if padding > 0 {
            // Data after the first padding character.
            return None;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        accumulator = (accumulator << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((accumulator >> bits) as u8);
            accumulator &= (1 << bits) - 1;
        }
    }

    if padding > 0 && bytes.len() & 3 != 0 {
        return None;
    }
    match (padding, bits) {
        (0, 0) | (1, 2) | (2, 4) => Some(out),
        // Unpadded input: 2 or 3 trailing characters.
        (0, 2) | (0, 4) => Some(out),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_is_lowercase() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn epoch_and_known_dates() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2000-01-01T00:00:00Z"), Some(946_684_800));
        assert_eq!(parse_rfc3339("2024-02-29T00:00:00Z"), Some(1_709_164_800));
    }

    #[test]
    fn zero_offset_spellings_agree() {
        let z = parse_rfc3339("2026-12-04T10:00:00Z");
        assert!(z.is_some());
        assert_eq!(z, parse_rfc3339("2026-12-04T10:00:00+00:00"));
        assert_eq!(z, parse_rfc3339("2026-12-04T10:00:00.000Z"));
    }

    #[test]
    fn explicit_offsets_normalise() {
        assert_eq!(parse_rfc3339("1970-01-01T02:00:00+02:00"), Some(0));
        assert_eq!(parse_rfc3339("1969-12-31T23:00:00-01:00"), Some(0));
    }

    #[test]
    fn rejects_garbage() {
        for bad in [
            "",
            "2026-12-04",
            "2026-12-04T10:00:00",
            "2026-13-04T10:00:00Z",
            "2023-02-29T00:00:00Z",
            "2026-12-04T24:00:00Z",
            "2026-12-04T10:00:00+1:00",
            "2026-12-04T10:00:00Zjunk",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn base64_round_trip_vectors() {
        assert_eq!(base64_decode("AQID"), Some(vec![1, 2, 3]));
        assert_eq!(base64_decode("AQ=="), Some(vec![1]));
        assert_eq!(base64_decode("AQ"), Some(vec![1]));
        assert_eq!(base64_decode(""), Some(Vec::new()));
        assert_eq!(base64_decode("!!!!"), None);
        assert_eq!(base64_decode("A==="), None);
        assert_eq!(base64_decode("AQ=A"), None);
    }

    #[test]
    fn base64_encode_vectors() {
        assert_eq!(base64_encode(&[1, 2, 3]), "AQID");
        assert_eq!(base64_encode(&[1]), "AQ==");
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        for length in [0usize, 1, 2, 3, 4, 5, 31, 32, 33, 64] {
            let bytes: Vec<u8> = (0..length).map(|value| value as u8).collect();
            assert_eq!(base64_decode(&base64_encode(&bytes)), Some(bytes));
        }
    }
}
