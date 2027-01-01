use crate::deezer::AlbumKind;

fn count(n: u64, singular: &str, plural: &str) -> String {
    let word = if n == 1 { singular } else { plural };
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{out} {word}")
}

pub fn fans(n: u64) -> String {
    count(n, "fan", "fans")
}

pub fn tracks(n: u64) -> String {
    count(n, "track", "tracks")
}

pub fn releases(n: u64) -> String {
    count(n, "release", "releases")
}

pub fn album_kind(kind: AlbumKind) -> &'static str {
    match kind {
        AlbumKind::Album => "Album",
        AlbumKind::Single => "Single",
        AlbumKind::Ep => "EP",
        AlbumKind::Compilation => "Compilation",
    }
}

pub fn date(iso: &str) -> String {
    let iso = iso.split([' ', 'T']).next().unwrap_or_default();
    if iso.starts_with("0000") {
        return String::new();
    }
    let mut parts = iso.split('-');
    if let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next())
        && year.len() == 4
        && month.len() == 2
        && day.len() == 2
    {
        return format!("{day}.{month}.{year}");
    }
    iso.to_owned()
}

pub fn unix_date(secs: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    // Civil date from Unix days (Howard Hinnant's algorithm, UTC).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    if !(1970..=9999).contains(&year) {
        return String::new();
    }
    format!("{d:02}.{m:02}.{year:04}")
}

pub fn date_or_timestamp(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() || raw == "0" {
        return String::new();
    }
    if raw.bytes().all(|b| b.is_ascii_digit()) {
        return raw.parse::<u64>().map(unix_date).unwrap_or_default();
    }
    date(raw)
}

pub fn details(parts: impl IntoIterator<Item = String>) -> String {
    parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("  ·  ")
}

#[test]
fn english_catalog_labels() {
    assert_eq!(fans(1), "1 fan");
    assert_eq!(fans(2), "2 fans");
    assert_eq!(fans(11), "11 fans");
    assert_eq!(fans(19_251_729), "19,251,729 fans");
    assert_eq!(releases(111), "111 releases");
    assert_eq!(tracks(32), "32 tracks");
    assert_eq!(date("2002-05-26"), "26.05.2002");
    assert_eq!(date(""), "");
    assert_eq!(unix_date(0), "");
    assert_eq!(unix_date(946_684_800), "01.01.2000");
    assert_eq!(date_or_timestamp("1766534400"), "24.12.2025");
    assert_eq!(date_or_timestamp("2025-12-24 10:00:00"), "24.12.2025");
    assert_eq!(details([date("0000-00-00"), tracks(1)]), "1 track");
}
