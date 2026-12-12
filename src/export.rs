//! Export keepers to Cloudflare R2 / AWS S3 (any S3-compatible endpoint) with SigV4.
//! OWNER: export agent. Signatures are the contract with ui.rs.
//!
//! Every function except the config/key helpers blocks (network or Keychain): call them off the
//! UI thread.

mod client;
mod sigv4;

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::model::{CloudConfig, ExportProgress, Photo, Provider};
use client::{Client, Fail, Halt};

const KEYCHAIN_SERVICE: &str = "sdcull";
const KEYCHAIN_ACCOUNT: &str = "r2-s3-secret";
const DEFAULT_REGION: &str = "us-east-1";
const DEFAULT_PREFIX: &str = "sdcull";
/// Files larger than this go up as multipart uploads.
const MULTIPART_THRESHOLD: u64 = 100 * 1024 * 1024;
const PART_SIZE: u64 = 16 * 1024 * 1024;
const WORKERS: usize = 4;

// ---- config ---------------------------------------------------------------------------------

/// On-disk mirror of CloudConfig (model types don't derive serde).
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
struct ConfigFile {
    provider: String,
    r2_account_id: String,
    region: String,
    endpoint: String,
    bucket: String,
    prefix: String,
    access_key_id: String,
}

impl Default for ConfigFile {
    fn default() -> Self {
        Self::from(&default_config())
    }
}

impl From<&CloudConfig> for ConfigFile {
    fn from(c: &CloudConfig) -> Self {
        Self {
            provider: match c.provider {
                Provider::R2 => "r2",
                Provider::S3 => "s3",
            }
            .into(),
            r2_account_id: c.r2_account_id.clone(),
            region: c.region.clone(),
            endpoint: c.endpoint.clone(),
            bucket: c.bucket.clone(),
            prefix: c.prefix.clone(),
            access_key_id: c.access_key_id.clone(),
        }
    }
}

impl From<ConfigFile> for CloudConfig {
    fn from(f: ConfigFile) -> Self {
        Self {
            provider: if f.provider.eq_ignore_ascii_case("s3") { Provider::S3 } else { Provider::R2 },
            r2_account_id: f.r2_account_id,
            region: if f.region.trim().is_empty() { DEFAULT_REGION.into() } else { f.region },
            endpoint: f.endpoint,
            bucket: f.bucket,
            prefix: f.prefix,
            access_key_id: f.access_key_id,
        }
    }
}

fn default_config() -> CloudConfig {
    CloudConfig { region: DEFAULT_REGION.into(), prefix: DEFAULT_PREFIX.into(), ..Default::default() }
}

fn config_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Application Support/sdcull/cloud.json"))
}

fn config_to_json(cfg: &CloudConfig) -> String {
    serde_json::to_string_pretty(&ConfigFile::from(cfg)).expect("plain struct serializes")
}

fn config_from_json(s: &str) -> Option<CloudConfig> {
    serde_json::from_str::<ConfigFile>(s).ok().map(CloudConfig::from)
}

fn load_config_from(path: &Path) -> CloudConfig {
    std::fs::read_to_string(path).ok().and_then(|s| config_from_json(&s)).unwrap_or_else(default_config)
}

fn save_config_to(path: &Path, cfg: &CloudConfig) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, config_to_json(cfg))?;
    std::fs::rename(&tmp, path)
}

/// Load saved config (non-secret fields) from Application Support. Default if none.
pub fn load_config() -> CloudConfig {
    match config_path() {
        Some(p) => load_config_from(&p),
        None => default_config(),
    }
}

pub fn save_config(cfg: &CloudConfig) -> io::Result<()> {
    let path = config_path().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
    save_config_to(&path, cfg)
}

// ---- secret ---------------------------------------------------------------------------------

/// Store the secret access key in the macOS Keychain. An empty secret removes it.
pub fn save_secret(secret: &str) -> Result<(), String> {
    let store = rune::credentials::Credentials::system();
    let secret = secret.trim();
    let result = if secret.is_empty() {
        store.delete_account(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map(|_| ())
    } else {
        store.write_account(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, secret.as_bytes())
    };
    result.map_err(|e| format!("Couldn't save the secret key to the Keychain: {e}"))
}

pub fn load_secret() -> Option<String> {
    let store = rune::credentials::Credentials::system();
    let cred = store.read_account(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).ok()??;
    String::from_utf8(cred.secret().to_vec()).ok().filter(|s| !s.is_empty())
}

// ---- connectivity ---------------------------------------------------------------------------

/// Cheap reachability check (is there an internet connection at all?). Blocking, < ~3 s.
pub fn is_online() -> bool {
    [("1.1.1.1:443", 2000), ("8.8.8.8:443", 1000)].iter().any(|(addr, ms)| {
        let addr: SocketAddr = addr.parse().expect("valid literal address");
        TcpStream::connect_timeout(&addr, Duration::from_millis(*ms)).is_ok()
    })
}

/// Verify credentials + bucket access (a signed ListObjectsV2 with max-keys=1). Blocking.
pub fn test_connection(cfg: &CloudConfig, secret: &str) -> Result<(), String> {
    let client = Client::new(cfg, secret)?;
    let never = AtomicBool::new(false);
    let halt = Halt { cancel: &never, stop: &never };
    client.list_one(&halt).map_err(|f| client::describe(&f, &client.host))
}

// ---- keys -----------------------------------------------------------------------------------

/// "YYYY-MM-DD" of `taken` in local time, or "undated".
fn date_folder(taken: Option<SystemTime>) -> String {
    match taken {
        Some(t) => chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d").to_string(),
        None => "undated".into(),
    }
}

/// Name of the folder holding `path` (e.g. "100FUJI"), unless it is empty, hidden or a dot segment.
fn camera_folder(path: &Path) -> Option<String> {
    let f = path.parent()?.file_name()?.to_string_lossy().into_owned();
    (!f.is_empty() && !f.starts_with('.')).then_some(f)
}

/// <prefix>/<date>/<leaf>, where leaf is "<camera folder>/<file name>"; prefix segments that are empty, "." or ".." are dropped.
fn object_key(prefix: &str, date: &str, file_name: &str) -> String {
    let mut parts: Vec<&str> = prefix.split('/').filter(|s| !s.is_empty() && *s != "." && *s != "..").collect();
    parts.push(date);
    parts.push(file_name);
    parts.join("/")
}

fn content_type(path: &Path) -> &'static str {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "heic" => "image/heic",
        "heif" | "hif" => "image/heif",
        "png" => "image/png",
        "tif" | "tiff" => "image/tiff",
        "dng" => "image/x-adobe-dng",
        "raf" => "image/x-fuji-raf",
        "cr2" => "image/x-canon-cr2",
        "cr3" => "image/x-canon-cr3",
        "nef" => "image/x-nikon-nef",
        "arw" => "image/x-sony-arw",
        "orf" => "image/x-olympus-orf",
        "rw2" => "image/x-panasonic-rw2",
        "xmp" => "application/rdf+xml",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        _ => "application/octet-stream",
    }
}

// ---- upload ---------------------------------------------------------------------------------

struct Job {
    path: PathBuf,
    key: String,
    name: String,
    size: u64,
}

enum Event {
    Started(usize),
    /// Bytes of a multipart part that just finished.
    Bytes(u64),
    /// File finished; `bytes` is what wasn't reported via Bytes yet.
    Done { skipped: bool, bytes: u64 },
    Failed(String),
}

/// Returns true when skipped (already in the bucket with the same size).
fn upload_job(c: &Client, job: &Job, halt: &Halt, tx: &mpsc::Sender<Event>) -> Result<bool, Fail> {
    if c.head_object(&job.key, halt)? == Some(job.size) {
        return Ok(true);
    }
    let ctype = content_type(&job.path);
    if job.size <= MULTIPART_THRESHOLD {
        c.put_object(&job.key, &job.path, job.size, ctype, halt)?;
        return Ok(false);
    }
    let upload_id = c.create_multipart(&job.key, ctype, halt)?;
    let parts = || -> Result<(), Fail> {
        let mut etags = Vec::new();
        let mut offset = 0;
        let mut number = 1;
        while offset < job.size {
            if halt.is_set() {
                return Err(Fail::Cancelled);
            }
            let len = PART_SIZE.min(job.size - offset);
            etags.push(c.upload_part(&job.key, &upload_id, number, &job.path, offset, len, halt)?);
            let _ = tx.send(Event::Bytes(len));
            offset += len;
            number += 1;
        }
        if halt.is_set() {
            return Err(Fail::Cancelled);
        }
        c.complete_multipart(&job.key, &upload_id, &etags, halt)
    };
    if let Err(e) = parts() {
        c.abort_multipart(&job.key, &upload_id);
        return Err(e);
    }
    Ok(false)
}

/// Upload every file of every photo to <prefix>/<YYYY-MM-DD of taken>/<camera folder>/<file name>.
/// Skips objects that already exist with the same size. Stops early when `cancel` is set.
/// Calls `progress` after each file. Blocking; call off the UI thread.
pub fn upload(
    photos: &[Photo],
    cfg: &CloudConfig,
    secret: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&ExportProgress),
) -> Result<ExportProgress, String> {
    let client = Client::new(cfg, secret)?;

    let mut jobs = Vec::new();
    for photo in photos {
        let date = date_folder(photo.taken);
        for path in &photo.files {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let size = client::file_len(path)?;
            // Keep the camera folder (e.g. "100FUJI") so file-counter rollovers on one day can't collide.
            let leaf = camera_folder(path).map_or_else(|| name.clone(), |f| format!("{f}/{name}"));
            jobs.push(Job { key: object_key(&cfg.prefix, &date, &leaf), path: path.clone(), name, size });
        }
    }

    let mut prog = ExportProgress {
        files_total: jobs.len(),
        bytes_total: jobs.iter().map(|j| j.size).sum(),
        ..Default::default()
    };
    progress(&prog);

    let stop = AtomicBool::new(false);
    let next = AtomicUsize::new(0);
    let mut first_error: Option<String> = None;
    let (tx, rx) = mpsc::channel::<Event>();

    std::thread::scope(|s| {
        for _ in 0..WORKERS.min(jobs.len()) {
            let tx = tx.clone();
            let (client, jobs, next, stop) = (&client, &jobs, &next, &stop);
            s.spawn(move || {
                let halt = Halt { cancel, stop };
                loop {
                    if halt.is_set() {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(job) = jobs.get(i) else { break };
                    let _ = tx.send(Event::Started(i));
                    match upload_job(client, job, &halt, &tx) {
                        Ok(skipped) => {
                            // Multipart uploads already reported their bytes part by part.
                            let multipart = !skipped && job.size > MULTIPART_THRESHOLD;
                            let _ = tx.send(Event::Done { skipped, bytes: if multipart { 0 } else { job.size } });
                        }
                        Err(Fail::Cancelled) => break,
                        Err(f) => {
                            stop.store(true, Ordering::SeqCst);
                            let _ = tx.send(Event::Failed(format!(
                                "Uploading {} failed: {}",
                                job.name,
                                client::describe(&f, &client.host)
                            )));
                            break;
                        }
                    }
                }
            });
        }
        drop(tx);

        for ev in rx {
            match ev {
                Event::Started(i) => prog.current = jobs[i].name.clone(),
                Event::Bytes(n) => {
                    prog.bytes_done += n;
                    progress(&prog);
                }
                Event::Done { skipped, bytes } => {
                    prog.bytes_done += bytes;
                    prog.files_done += 1;
                    if skipped {
                        prog.files_skipped += 1;
                    }
                    progress(&prog);
                }
                Event::Failed(msg) => {
                    first_error.get_or_insert(msg);
                }
            }
        }
    });

    if cancel.load(Ordering::SeqCst) {
        return Err("Cancelled".into());
    }
    if let Some(e) = first_error {
        return Err(e);
    }
    Ok(prog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_building() {
        assert_eq!(object_key("sdcull", "2024-05-01", "DSCF0001.RAF"), "sdcull/2024-05-01/DSCF0001.RAF");
        assert_eq!(object_key("/a//b/", "undated", "x.jpg"), "a/b/undated/x.jpg");
        assert_eq!(object_key("", "2024-05-01", "x.jpg"), "2024-05-01/x.jpg");
        assert_eq!(object_key("../p/.", "2024-05-01", "x.jpg"), "p/2024-05-01/x.jpg");
    }

    #[test]
    fn camera_folder_keeps_rollover_shots_apart() {
        assert_eq!(camera_folder(Path::new("/Volumes/CARD/DCIM/100FUJI/DSCF0001.JPG")).as_deref(), Some("100FUJI"));
        assert_eq!(camera_folder(Path::new("/Volumes/CARD/DCIM/101FUJI/DSCF0001.JPG")).as_deref(), Some("101FUJI"));
        assert_eq!(camera_folder(Path::new("x.jpg")), None);
        assert_eq!(object_key("sdcull", "2024-05-01", "100FUJI/DSCF0001.JPG"), "sdcull/2024-05-01/100FUJI/DSCF0001.JPG");
    }

    #[test]
    fn date_folders() {
        assert_eq!(date_folder(None), "undated");
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_714_564_800); // 2024-05-01 12:00 UTC
        let d = date_folder(Some(t));
        assert!(d == "2024-05-01" || d == "2024-04-30" || d == "2024-05-02", "{d}");
        assert_eq!(d, chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d").to_string());
    }

    #[test]
    fn key_is_uri_encoded_in_path() {
        let key = object_key("my photos", "2024-05-01", "IMG 1+2.JPG");
        assert_eq!(client::object_path("b", Some(&key)), "/b/my%20photos/2024-05-01/IMG%201%2B2.JPG");
    }

    #[test]
    fn content_types() {
        assert_eq!(content_type(Path::new("a/B.JPG")), "image/jpeg");
        assert_eq!(content_type(Path::new("a/B.RAF")), "image/x-fuji-raf");
        assert_eq!(content_type(Path::new("a/B")), "application/octet-stream");
    }

    #[test]
    fn config_json_round_trip() {
        let cfg = CloudConfig {
            provider: Provider::S3,
            r2_account_id: "acct".into(),
            region: "eu-central-1".into(),
            endpoint: "https://minio.local:9000".into(),
            bucket: "pics".into(),
            prefix: "cards/a".into(),
            access_key_id: "AKIA123".into(),
        };
        let json = config_to_json(&cfg);
        assert!(json.contains("\"provider\": \"s3\""));
        assert_eq!(config_from_json(&json).unwrap(), cfg);

        let r2 = CloudConfig { provider: Provider::R2, ..cfg };
        assert_eq!(config_from_json(&config_to_json(&r2)).unwrap(), r2);
    }

    #[test]
    fn config_defaults() {
        let d = config_from_json("{}").unwrap();
        assert_eq!(d.region, "us-east-1");
        assert_eq!(d.prefix, "sdcull");
        assert_eq!(d.provider, Provider::R2);
        assert!(config_from_json("not json").is_none());
    }

    #[test]
    fn config_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("sdcull-export-test-{}", std::process::id()));
        let path = dir.join("nested/cloud.json");
        assert_eq!(load_config_from(&path), default_config());
        let cfg = CloudConfig { bucket: "b".into(), prefix: String::new(), ..default_config() };
        save_config_to(&path, &cfg).unwrap();
        assert_eq!(load_config_from(&path), cfg);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upload_validates_before_network() {
        let cancel = AtomicBool::new(false);
        let cfg = CloudConfig { bucket: String::new(), ..default_config() };
        let err = upload(&[], &cfg, "s", &cancel, &mut |_| {}).unwrap_err();
        assert_eq!(err, "Enter a bucket name");
        let cfg = CloudConfig { bucket: "b".into(), access_key_id: "a".into(), ..default_config() };
        assert_eq!(test_connection(&cfg, "").unwrap_err(), "Enter the secret access key");
        assert_eq!(upload(&[], &cfg, "s", &cancel, &mut |_| {}).unwrap_err(), "Enter your Cloudflare account ID");
    }

    #[test]
    fn upload_nothing_is_ok() {
        let cancel = AtomicBool::new(false);
        let cfg = CloudConfig { bucket: "b".into(), access_key_id: "a".into(), r2_account_id: "x".into(), ..default_config() };
        let mut calls = 0;
        let p = upload(&[], &cfg, "s", &cancel, &mut |_| calls += 1).unwrap();
        assert_eq!((p.files_total, p.bytes_total), (0, 0));
        assert_eq!(calls, 1);
    }
}
