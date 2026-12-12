//! Shared contract between modules. scan.rs, export.rs and ui.rs all build against these types.
//! Change them only in an integration pass, never from inside one module.

use std::path::PathBuf;
use std::time::SystemTime;

/// One "shot" on the card. A RAW+JPEG pair with the same base name in the same folder is ONE Photo.
#[derive(Clone, Debug, PartialEq)]
pub struct Photo {
    /// Stable id: primary file path relative to the scanned root, without extension
    /// (e.g. "DCIM/100FUJI/DSCF0001"). Used as UI key and as the persistence key for decisions.
    pub id: String,
    /// File shown in the UI: JPEG/HEIC/PNG preferred over RAW when both exist.
    pub primary: PathBuf,
    /// Every file belonging to this shot (primary + RAW + sidecars like .XMP).
    /// Deleting or uploading acts on all of them.
    pub files: Vec<PathBuf>,
    /// EXIF DateTimeOriginal when readable, else file modified time.
    pub taken: Option<SystemTime>,
    /// Sum of all file sizes in bytes.
    pub bytes: u64,
    pub has_raw: bool,
}

impl Photo {
    /// Base file name without extension, e.g. "DSCF0001".
    pub fn name(&self) -> String {
        self.primary.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Decision {
    #[default]
    Undecided,
    Keep,
    Delete,
}

/// A mounted volume that looks like a camera card (has a DCIM folder), or any folder the user picked.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub name: String,
    pub root: PathBuf,
    /// True for removable/external volumes under /Volumes with a DCIM folder.
    pub is_card: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Provider {
    #[default]
    R2,
    S3,
}

/// Where an export goes. The secret access key is NOT stored here: it lives in the macOS Keychain
/// (see export::save_secret / export::load_secret).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CloudConfig {
    pub provider: Provider,
    /// R2 only: Cloudflare account id → https://<account>.r2.cloudflarestorage.com
    pub r2_account_id: String,
    /// S3 only, e.g. "us-east-1". R2 always signs with region "auto".
    pub region: String,
    /// Optional custom endpoint (MinIO, Backblaze B2...). Empty = provider default.
    pub endpoint: String,
    pub bucket: String,
    /// Key prefix in the bucket. Objects land at <prefix>/<YYYY-MM-DD>/<camera folder>/<file name>.
    pub prefix: String,
    pub access_key_id: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportProgress {
    pub files_done: usize,
    pub files_total: usize,
    /// Files skipped because an object with the same key and size already exists.
    pub files_skipped: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current: String,
}
