//! EXIF capture time / orientation, reading only header bytes (never whole files).

use std::fs::File;
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use exif::{DateTime, Exif, In, Reader, Tag, Value};

/// Most TIFF-based RAWs keep IFD0 + Exif IFD in the first few KB; this is generous.
const TIFF_PREFIX: usize = 256 * 1024;
/// A JPEG's EXIF APP1 is <= 64 KB and comes right after SOI/APP0; stop looking after this.
const JPEG_LIMIT: u64 = 256 * 1024;

/// Bounded, buffered reader for kamadak's JPEG path (needs BufRead + Seek; JPEG never seeks).
struct Bounded(BufReader<io::Take<File>>);

impl Read for Bounded {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}
impl BufRead for Bounded {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.0.fill_buf()
    }
    fn consume(&mut self, amt: usize) {
        self.0.consume(amt)
    }
}
impl Seek for Bounded {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "bounded reader"))
    }
}

fn ext(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn unwrap_partial(r: Result<Exif, exif::Error>) -> Option<Exif> {
    match r {
        Ok(e) => Some(e),
        Err(exif::Error::PartialResult(p)) => Some(p.into_inner().0),
        Err(_) => None,
    }
}

fn read_jpeg_at(path: &Path, offset: u64) -> Option<Exif> {
    let mut f = File::open(path).ok()?;
    if offset > 0 {
        f.seek(SeekFrom::Start(offset)).ok()?;
    }
    let mut r = Bounded(BufReader::with_capacity(16 * 1024, f.take(JPEG_LIMIT)));
    unwrap_partial(Reader::new().continue_on_error(true).read_from_container(&mut r))
}

fn read_tiff_prefix(path: &Path) -> Option<Exif> {
    let mut buf = super::read_prefix(path, 0, TIFF_PREFIX).ok()?;
    if buf.len() < 8 {
        return None;
    }
    // Panasonic RW2 ("IIU\0") and Olympus ORF ("IIRO"/"IIRS"/"MMOR") use TIFF layout with a custom magic.
    match &buf[..4] {
        b"IIU\0" | b"IIRO" | b"IIRS" => buf[2..4].copy_from_slice(b"*\0"),
        b"MMOR" => buf[2..4].copy_from_slice(b"\0*"),
        _ => {}
    }
    unwrap_partial(Reader::new().continue_on_error(true).read_raw(buf))
}

/// Parse whatever EXIF block `path` has, reading as little as possible.
pub(super) fn read_exif(path: &Path) -> Option<Exif> {
    match ext(path).as_str() {
        "jpg" | "jpeg" | "png" => read_jpeg_at(path, 0),
        "heic" | "heif" | "cr3" => {
            // ISO-BMFF: the parser seeks to the boxes it needs.
            let f = File::open(path).ok()?;
            let mut r = BufReader::with_capacity(16 * 1024, f);
            unwrap_partial(Reader::new().continue_on_error(true).read_from_container(&mut r))
        }
        "raf" => {
            // Fujifilm RAF: big-endian offset of the embedded (EXIF-bearing) JPEG at byte 84.
            let hdr = super::read_prefix(path, 0, 92).ok()?;
            if hdr.len() < 92 || !hdr.starts_with(b"FUJIFILMCCD-RAW") {
                return None;
            }
            let off = u32::from_be_bytes(hdr[84..88].try_into().ok()?) as u64;
            read_jpeg_at(path, off)
        }
        _ => read_tiff_prefix(path),
    }
}

fn ascii(exif: &Exif, tag: Tag) -> Option<Vec<u8>> {
    match &exif.get_field(tag, In::PRIMARY)?.value {
        Value::Ascii(v) => v.first().cloned(),
        _ => None,
    }
}

/// EXIF DateTimeOriginal (falling back to DateTime), as an absolute time. Uses OffsetTimeOriginal
/// when the camera wrote one; otherwise the wall-clock time is taken as this Mac's local time.
pub fn date_time_original(path: &Path) -> Option<SystemTime> {
    let exif = read_exif(path)?;
    let (raw, sub, off) = match ascii(&exif, Tag::DateTimeOriginal) {
        Some(v) => (v, Tag::SubSecTimeOriginal, Tag::OffsetTimeOriginal),
        None => (ascii(&exif, Tag::DateTime)?, Tag::SubSecTime, Tag::OffsetTime),
    };
    let mut dt = DateTime::from_ascii(&raw).ok()?;
    if let Some(s) = ascii(&exif, sub) {
        let _ = dt.parse_subsec(&s);
    }
    if let Some(o) = ascii(&exif, off) {
        let _ = dt.parse_offset(&o);
    }
    to_system_time(&dt)
}

fn to_system_time(dt: &DateTime) -> Option<SystemTime> {
    use chrono::{Local, NaiveDate, TimeZone};
    let naive = NaiveDate::from_ymd_opt(dt.year.into(), dt.month.into(), dt.day.into())?
        .and_hms_opt(dt.hour.into(), dt.minute.into(), dt.second.into())?;
    let secs = match dt.offset {
        Some(min) => naive.and_utc().timestamp() - i64::from(min) * 60,
        None => Local.from_local_datetime(&naive).earliest()?.timestamp(),
    };
    let nanos = dt.nanosecond.unwrap_or(0).min(999_999_999);
    if secs >= 0 {
        Some(UNIX_EPOCH + Duration::new(secs as u64, nanos))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_secs(secs.unsigned_abs()))?.checked_add(Duration::from_nanos(nanos.into()))
    }
}

fn orientation(exif: &Exif) -> Option<u32> {
    exif.get_field(Tag::Orientation, In::PRIMARY)?.value.get_uint(0).filter(|o| (1..=8).contains(o))
}

/// EXIF orientation (1..=8) of a file, if present.
pub fn orientation_of_file(path: &Path) -> Option<u32> {
    orientation(&read_exif(path)?)
}

/// EXIF orientation (1..=8) of an in-memory JPEG, if present.
pub fn orientation_of_bytes(jpeg: &[u8]) -> Option<u32> {
    let mut c = Cursor::new(jpeg);
    orientation(&unwrap_partial(Reader::new().continue_on_error(true).read_from_container(&mut c))?)
}
