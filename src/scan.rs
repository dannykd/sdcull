//! Card discovery, photo scanning, previews, deleting, and per-card decision persistence.
//! OWNER: scan agent. Signatures are the contract with ui.rs.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{Decision, Photo, Source};

mod exif_time;
mod jpeg;

/// Display images (non-RAW), in order of preference for `Photo::primary`.
const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "heic", "heif", "png", "tif", "tiff"];
const RAW_EXTS: &[&str] = &["raf", "cr2", "cr3", "nef", "arw", "dng", "orf", "rw2", "pef", "srw"];
const SIDECAR_EXTS: &[&str] = &["xmp"];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind {
    /// Rank within the display formats: lower is preferred.
    Image(u8),
    Raw,
    Sidecar,
}

fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let ext = ext.as_str();
    let rank = match ext {
        "jpg" | "jpeg" => Some(0),
        "heic" | "heif" => Some(1),
        "png" => Some(2),
        "tif" | "tiff" => Some(3),
        _ => None,
    };
    if let Some(r) = rank {
        debug_assert!(IMAGE_EXTS.contains(&ext));
        return Some(Kind::Image(r));
    }
    if RAW_EXTS.contains(&ext) {
        return Some(Kind::Raw);
    }
    if SIDECAR_EXTS.contains(&ext) {
        return Some(Kind::Sidecar);
    }
    None
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

fn has_dcim(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        (is_dir && e.file_name().to_string_lossy().eq_ignore_ascii_case("dcim")).then(|| e.path())
    })
}

/// Mounted volumes under /Volumes that contain a DCIM folder (camera cards), sorted by name.
pub fn find_sources() -> Vec<Source> {
    let Ok(rd) = fs::read_dir("/Volumes") else { return Vec::new() };
    let mut out: Vec<Source> = rd
        .flatten()
        .filter(|e| {
            // The boot volume shows up as a symlink to "/"; skip it and any other link.
            let link = e.file_type().map(|t| t.is_symlink()).unwrap_or(true);
            !link && !is_hidden(&e.file_name())
        })
        .filter(|e| has_dcim(&e.path()).is_some())
        .map(|e| Source { name: e.file_name().to_string_lossy().into_owned(), root: e.path(), is_card: true })
        .collect();
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}

struct Found {
    path: PathBuf,
    kind: Kind,
    len: u64,
    mtime: Option<SystemTime>,
}

fn walk(dir: &Path, out: &mut Vec<Found>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if is_hidden(&e.file_name()) {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        let path = e.path();
        if ft.is_dir() {
            walk(&path, out);
        } else if ft.is_file()
            && let Some(kind) = kind_of(&path)
        {
            let md = e.metadata().ok();
            out.push(Found {
                path,
                kind,
                len: md.as_ref().map(|m| m.len()).unwrap_or(0),
                mtime: md.and_then(|m| m.modified().ok()),
            });
        }
    }
}

/// Group key: (parent dir, lowercase base name). Sidecars like "X.RAF.xmp" belong to "X".
fn group_key(f: &Found) -> (PathBuf, String) {
    let parent = f.path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut stem = f.path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if f.kind == Kind::Sidecar {
        let inner = Path::new(&stem).to_path_buf();
        if let Some(k) = kind_of(&inner)
            && k != Kind::Sidecar
            && let Some(s) = inner.file_stem()
        {
            stem = s.to_string_lossy().into_owned();
        }
    }
    (parent, stem)
}

fn make_id(root: &Path, primary: &Path) -> String {
    let rel = primary.strip_prefix(root).unwrap_or(primary);
    let rel = rel.with_extension("");
    rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")
}

/// Recursively scan `root` (DCIM if present, else the whole folder) for photos.
/// Groups files sharing folder + base name (RAW+JPEG+XMP) into one Photo. Sorted by `taken`, then name.
/// Blocking; call off the UI thread.
pub fn scan(root: &Path) -> io::Result<Vec<Photo>> {
    let md = fs::metadata(root)?;
    if !md.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, format!("{} is not a folder", root.display())));
    }
    let start = has_dcim(root).unwrap_or_else(|| root.to_path_buf());
    let mut found = Vec::new();
    walk(&start, &mut found);

    let mut groups: HashMap<(PathBuf, String), Vec<Found>> = HashMap::new();
    for f in found {
        groups.entry(group_key(&f)).or_default().push(f);
    }

    struct Pending {
        photo: Photo,
        /// Files to try for EXIF DateTimeOriginal, in order.
        exif_sources: Vec<PathBuf>,
        mtime: Option<SystemTime>,
    }

    let mut pending: Vec<Pending> = Vec::with_capacity(groups.len());
    for (_, mut files) in groups {
        files.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.path.cmp(&b.path)));
        // Sorted by kind: images first (by preference), then RAW, then sidecars.
        let primary = match files.first() {
            Some(f) if f.kind != Kind::Sidecar => f.path.clone(),
            _ => continue, // lone sidecar
        };
        let has_raw = files.iter().any(|f| f.kind == Kind::Raw);
        let bytes = files.iter().map(|f| f.len).sum();
        let mtime = files.iter().find(|f| f.path == primary).and_then(|f| f.mtime);
        let exif_sources = files.iter().filter(|f| f.kind != Kind::Sidecar).map(|f| f.path.clone()).collect();
        let photo = Photo {
            id: make_id(root, &primary),
            primary,
            files: files.into_iter().map(|f| f.path).collect(),
            taken: None,
            bytes,
            has_raw,
        };
        pending.push(Pending { photo, exif_sources, mtime });
    }

    // EXIF reads are small header reads; overlap their I/O latency across a few threads.
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
    let chunk = pending.len().div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for part in pending.chunks_mut(chunk) {
            s.spawn(move || {
                for p in part {
                    let exif = p.exif_sources.iter().find_map(|f| exif_time::date_time_original(f));
                    p.photo.taken = exif.or(p.mtime);
                }
            });
        }
    });

    let mut photos: Vec<Photo> = pending.into_iter().map(|p| p.photo).collect();
    photos.sort_by(|a, b| {
        a.taken
            .cmp(&b.taken)
            .then_with(|| a.name().to_lowercase().cmp(&b.name().to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(photos)
}

// ---------------------------------------------------------------------------------------------
// Previews

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn preview_cache_dir() -> PathBuf {
    home().join("Library/Caches/sdcull/previews")
}

/// Stable 64-bit FNV-1a (std's DefaultHasher is not guaranteed stable across releases).
fn fnv1a(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for &b in *p {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // Separator so ("ab","c") != ("a","bc").
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// A path in `dir` no other thread or process will pick, for write-then-rename.
fn unique_tmp(dir: &Path, ext: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    dir.join(format!(".tmp-{}-{n}-{t}.{ext}", std::process::id()))
}

/// Encoded image bytes (JPEG or PNG) that Rune's ImageCache can decode, at most `max_px` on the long edge.
/// Works for JPEG/PNG, HEIC, and RAW-only shots (embedded preview). Cached on disk. Blocking.
///
/// EXIF orientation is preserved as a tag in the output (pixels are not rotated); Rune's decoder
/// applies it, as it does for any camera/phone JPEG.
pub fn preview_bytes(photo: &Photo, max_px: u32) -> Option<Vec<u8>> {
    preview_bytes_in(photo, max_px, &preview_cache_dir())
}

fn preview_bytes_in(photo: &Photo, max_px: u32, cache_dir: &Path) -> Option<Vec<u8>> {
    if max_px == 0 {
        return None;
    }
    let src = &photo.primary;
    let md = fs::metadata(src).ok()?;
    let mtime = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
    let key = fnv1a(&[
        src.as_os_str().as_encoded_bytes(),
        &md.len().to_le_bytes(),
        &mtime.as_nanos().to_le_bytes(),
    ]);
    let cached = cache_dir.join(format!("{key:016x}-{max_px}.jpg"));
    if let Ok(b) = fs::read(&cached)
        && jpeg::is_jpeg(&b)
    {
        return Some(b);
    }
    fs::create_dir_all(cache_dir).ok()?;

    // Small JPEG/PNG already within bounds: hand over as-is (no re-encode, no upscaling).
    if let Some(Kind::Image(r)) = kind_of(src)
        && (r == 0 || r == 2)
        && md.len() < 8 * 1024 * 1024
        && let Ok(b) = fs::read(src)
        && let Some((w, h)) = jpeg::dimensions(&b).or_else(|| png_dimensions(&b))
        && w.max(h) <= max_px
    {
        return Some(b);
    }

    let tmp = unique_tmp(cache_dir, "jpg");
    let mut ok = sips_jpeg(src, max_px, &tmp);
    if !ok && kind_of(src) == Some(Kind::Raw) {
        ok = embedded_preview(src, max_px, cache_dir, &tmp);
    }
    if !ok {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    let bytes = fs::read(&tmp).ok().filter(|b| jpeg::is_jpeg(b));
    match bytes {
        Some(b) => {
            // Atomic publish: concurrent callers for the same key just overwrite with equal bytes.
            if fs::rename(&tmp, &cached).is_err() {
                let _ = fs::remove_file(&tmp);
            }
            Some(b)
        }
        None => {
            let _ = fs::remove_file(&tmp);
            None
        }
    }
}

fn png_dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 24 || &b[..8] != b"\x89PNG\r\n\x1a\n" || &b[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(b[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(b[20..24].try_into().ok()?);
    Some((w, h))
}

/// `sips` downscale + convert to JPEG. True when `out` holds a non-empty JPEG.
fn sips_jpeg(src: &Path, max_px: u32, out: &Path) -> bool {
    sips(&["-s", "format", "jpeg", "-s", "formatOptions", "85", "-Z", &max_px.to_string()], src, out)
}

fn sips(args: &[&str], src: &Path, out: &Path) -> bool {
    let status = std::process::Command::new("/usr/bin/sips")
        .args(args)
        .arg(src)
        .arg("--out")
        .arg(out)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    // sips exits 0 even for unreadable inputs; trust the output file instead.
    matches!(status, Ok(s) if s.success()) && fs::metadata(out).map(|m| m.len() > 0).unwrap_or(false)
}

/// RAW fallback: pull out the largest embedded JPEG, then downscale it with sips (or return it
/// as-is if sips fails). Applies the RAW's orientation if the embedded JPEG carries none.
fn embedded_preview(raw: &Path, max_px: u32, cache_dir: &Path, out: &Path) -> bool {
    let Ok(data) = fs::read(raw) else { return false };
    let Some(range) = jpeg::largest_embedded(&data) else { return false };
    let embedded = &data[range];
    let extracted = unique_tmp(cache_dir, "jpg");
    if fs::write(&extracted, embedded).is_err() {
        return false;
    }
    let mut args: Vec<String> =
        ["-s", "format", "jpeg", "-s", "formatOptions", "85", "-Z", &max_px.to_string()].map(String::from).to_vec();
    if exif_time::orientation_of_bytes(embedded).is_none() {
        let deg = match exif_time::orientation_of_file(raw) {
            Some(3) => Some("180"),
            Some(6) => Some("90"),
            Some(8) => Some("270"),
            _ => None,
        };
        if let Some(d) = deg {
            args.extend(["-r".to_string(), d.to_string()]);
        }
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let ok = sips(&argv, &extracted, out) || fs::rename(&extracted, out).is_ok();
    let _ = fs::remove_file(&extracted);
    ok
}

// ---------------------------------------------------------------------------------------------
// Trash and eject

/// Safely eject the volume mounted at `root` (like Finder's ⏏). Blocking; usually under a second.
/// Fails with diskutil's message when something still has files open on the card.
pub fn eject(root: &Path) -> Result<(), String> {
    if !root.exists() {
        return Err(format!("{} isn't mounted.", root.display()));
    }
    let out = std::process::Command::new("/usr/sbin/diskutil")
        .arg("eject")
        .arg(root)
        .output()
        .map_err(|e| format!("Couldn't run diskutil: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let msg = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    let msg = if msg.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_owned() } else { msg };
    Err(if msg.is_empty() { "The card couldn't be ejected.".into() } else { msg })
}

/// Move every file of `photo` to the Trash (recoverable). Never hard-deletes.
///
/// Uses NSFileManager's trashItemAtURL (no Finder automation prompt). Files that no longer exist
/// are skipped. Returns the first error after attempting every file.
pub fn move_to_trash(photo: &Photo) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    use trash::macos::{DeleteMethod, TrashContextExtMacos};

    let mut ctx = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    ctx.set_delete_method(DeleteMethod::NsFileManager);

    let mut first_err: Option<io::Error> = None;
    for f in &photo.files {
        if fs::symlink_metadata(f).is_err() {
            continue;
        }
        if let Err(e) = ctx.delete(f) {
            first_err.get_or_insert_with(|| io::Error::other(format!("could not trash {}: {e}", f.display())));
        }
    }
    first_err.map_or(Ok(()), Err)
}

// ---------------------------------------------------------------------------------------------
// Decisions

fn decisions_dir() -> PathBuf {
    home().join("Library/Application Support/sdcull/decisions")
}

fn decisions_file(dir: &Path, root: &Path) -> PathBuf {
    let canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let volume = canon
        .strip_prefix("/Volumes")
        .ok()
        .and_then(|r| r.components().next())
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .unwrap_or_default();
    let key = fnv1a(&[canon.as_os_str().as_encoded_bytes(), volume.as_bytes()]);
    dir.join(format!("{key:016x}.json"))
}

/// Decisions saved for the card/folder at `root`, keyed by Photo::id.
pub fn load_decisions(root: &Path) -> HashMap<String, Decision> {
    load_decisions_in(&decisions_dir(), root)
}

fn load_decisions_in(dir: &Path, root: &Path) -> HashMap<String, Decision> {
    let Ok(text) = fs::read_to_string(decisions_file(dir, root)) else { return HashMap::new() };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text) else {
        return HashMap::new();
    };
    map.into_iter()
        .filter_map(|(k, v)| match v.as_str()? {
            "keep" => Some((k, Decision::Keep)),
            "delete" => Some((k, Decision::Delete)),
            _ => None,
        })
        .collect()
}

/// Persist decisions for `root` (so quitting mid-cull resumes where you left off).
pub fn save_decisions(root: &Path, decisions: &HashMap<String, Decision>) -> io::Result<()> {
    save_decisions_in(&decisions_dir(), root, decisions)
}

fn save_decisions_in(dir: &Path, root: &Path, decisions: &HashMap<String, Decision>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let map: serde_json::Map<String, serde_json::Value> = decisions
        .iter()
        .filter_map(|(k, d)| {
            let v = match d {
                Decision::Keep => "keep",
                Decision::Delete => "delete",
                Decision::Undecided => return None,
            };
            Some((k.clone(), serde_json::Value::from(v)))
        })
        .collect();
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(map)).map_err(io::Error::other)?;
    let target = decisions_file(dir, root);
    let tmp = unique_tmp(dir, "json");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &target).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Read up to `n` bytes from `offset`.
fn read_prefix(path: &Path, offset: u64, n: usize) -> io::Result<Vec<u8>> {
    let mut f = fs::File::open(path)?;
    if offset > 0 {
        f.seek(SeekFrom::Start(offset))?;
    }
    let mut buf = Vec::with_capacity(n);
    f.take(n as u64).read_to_end(&mut buf)?;
    Ok(buf)
}

#[cfg(test)]
mod tests;
