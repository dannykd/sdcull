//! Small formatting helpers.

use std::time::SystemTime;

pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if n < 1000 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1000.0;
    let mut u = 0;
    while v >= 1000.0 && u + 1 < UNITS.len() {
        v /= 1000.0;
        u += 1;
    }
    if v >= 100.0 { format!("{v:.0} {}", UNITS[u]) } else { format!("{v:.1} {}", UNITS[u]) }
}

/// "12 Mar 2026 · 14:05" in the Mac's local time. scan.rs turns EXIF wall time into a real instant
/// (camera offset tag when present, else local time), so local display gives back the camera's clock.
pub fn date(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "No date".into() };
    chrono::DateTime::<chrono::Local>::from(t).format("%-d %b %Y · %H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn formats_bytes_and_dates() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(24_300_000), "24.3 MB");
        assert_eq!(bytes(1_500_000_000), "1.5 GB");
        let t: SystemTime = chrono::Local.with_ymd_and_hms(2026, 3, 12, 14, 5, 0).unwrap().into();
        assert_eq!(date(Some(t)), "12 Mar 2026 · 14:05");
        assert_eq!(date(None), "No date");
    }
}
