//! Minimal blocking S3 client: signed requests with retry, plus the few operations export needs.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::sigv4::{self, Signer};
use crate::model::{CloudConfig, Provider};

/// Requests are tried this many times in total (1 + 3 retries) on network errors / 5xx / 429.
const ATTEMPTS: u32 = 4;

/// Stop signal: the user's cancel flag, or a sibling worker's failure.
pub struct Halt<'a> {
    pub cancel: &'a AtomicBool,
    pub stop: &'a AtomicBool,
}

impl Halt<'_> {
    pub fn is_set(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.stop.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
pub enum Fail {
    /// Couldn't talk to the server at all.
    Transport { dns: bool, msg: String },
    /// Server answered with a non-2xx status. `code` is S3's <Code> when the body had one.
    Status { status: u16, code: String, message: String, bucket_region: Option<String> },
    /// Local file problem.
    Io(String),
    /// Halt was set.
    Cancelled,
}

pub enum Body<'a> {
    Empty,
    Bytes(&'a [u8]),
    /// Streamed from disk, unsigned payload.
    File { path: &'a Path, offset: u64, len: u64 },
}

pub struct Client {
    agent: ureq::Agent,
    /// "https://host[:port]"
    base: String,
    /// Host header value (lowercase, default port omitted), as ureq sends it.
    pub host: String,
    bucket: String,
    access_key: String,
    secret_key: String,
    region: String,
}

/// (scheme, authority) for the configured endpoint, plus the signing region.
pub fn resolve_endpoint(cfg: &CloudConfig) -> Result<(String, String, String), String> {
    let region = match cfg.provider {
        Provider::R2 => "auto".to_string(),
        Provider::S3 => {
            let r = cfg.region.trim();
            if r.is_empty() { "us-east-1".to_string() } else { r.to_string() }
        }
    };
    let custom = cfg.endpoint.trim();
    let (scheme, authority) = if !custom.is_empty() {
        let (scheme, rest) = if let Some(r) = custom.strip_prefix("https://") {
            ("https", r)
        } else if let Some(r) = custom.strip_prefix("http://") {
            ("http", r)
        } else {
            ("https", custom)
        };
        let authority = rest.split('/').next().unwrap_or("").to_string();
        if authority.is_empty() {
            return Err("The custom endpoint isn't a valid URL".into());
        }
        (scheme.to_string(), authority)
    } else {
        match cfg.provider {
            Provider::R2 => {
                let acct = cfg.r2_account_id.trim();
                if acct.is_empty() {
                    return Err("Enter your Cloudflare account ID".into());
                }
                ("https".to_string(), format!("{acct}.r2.cloudflarestorage.com"))
            }
            Provider::S3 => ("https".to_string(), format!("s3.{region}.amazonaws.com")),
        }
    };
    let mut authority = authority.to_ascii_lowercase();
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    if let Some(stripped) = authority.strip_suffix(default_port) {
        authority = stripped.to_string();
    }
    Ok((scheme, authority, region))
}

fn xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].trim().to_string())
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn retryable(f: &Fail) -> bool {
    match f {
        Fail::Transport { .. } => true,
        Fail::Status { status, .. } => *status >= 500 || *status == 429,
        _ => false,
    }
}

/// Sleep `d`, waking early (and returning false) if halted.
fn sleep_unless_halted(d: Duration, halt: &Halt) -> bool {
    let step = Duration::from_millis(100);
    let mut slept = Duration::ZERO;
    while slept < d {
        if halt.is_set() {
            return false;
        }
        std::thread::sleep(step);
        slept += step;
    }
    !halt.is_set()
}

impl Client {
    pub fn new(cfg: &CloudConfig, secret: &str) -> Result<Self, String> {
        if cfg.bucket.trim().is_empty() {
            return Err("Enter a bucket name".into());
        }
        if cfg.access_key_id.trim().is_empty() {
            return Err("Enter the access key ID".into());
        }
        if secret.trim().is_empty() {
            return Err("Enter the secret access key".into());
        }
        let (scheme, host, region) = resolve_endpoint(cfg)?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(60))
            .timeout_write(Duration::from_secs(60))
            .redirects(0)
            .build();
        Ok(Self {
            agent,
            base: format!("{scheme}://{host}"),
            host,
            bucket: cfg.bucket.trim().to_string(),
            access_key: cfg.access_key_id.trim().to_string(),
            secret_key: secret.trim().to_string(),
            region,
        })
    }

    /// Canonical (encoded) path: /bucket[/key].
    pub fn path(&self, key: Option<&str>) -> String {
        object_path(&self.bucket, key)
    }

    /// Signed request with retries. Returns the 2xx response.
    pub fn request(
        &self,
        method: &str,
        key: Option<&str>,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        body: &Body,
        halt: &Halt,
    ) -> Result<ureq::Response, Fail> {
        let mut delay = Duration::from_millis(500);
        let mut attempt = 1;
        loop {
            if halt.is_set() {
                return Err(Fail::Cancelled);
            }
            match self.attempt(method, key, query, headers, body) {
                Err(f) if attempt < ATTEMPTS && retryable(&f) => {
                    if !sleep_unless_halted(delay, halt) {
                        return Err(Fail::Cancelled);
                    }
                    delay *= 2;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    fn attempt(
        &self,
        method: &str,
        key: Option<&str>,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        body: &Body,
    ) -> Result<ureq::Response, Fail> {
        let path = self.path(key);
        let query: Vec<(String, String)> = query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let qs = sigv4::canonical_query(&query);
        let url = if qs.is_empty() { format!("{}{path}", self.base) } else { format!("{}{path}?{qs}", self.base) };
        let amz_date = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let payload_hash = match body {
            Body::Empty => sigv4::EMPTY_SHA256.to_string(),
            Body::Bytes(b) => sigv4::sha256_hex(b),
            Body::File { .. } => sigv4::UNSIGNED_PAYLOAD.to_string(),
        };
        let mut signed: Vec<(String, String)> = vec![
            ("host".into(), self.host.clone()),
            ("x-amz-content-sha256".into(), payload_hash.clone()),
            ("x-amz-date".into(), amz_date.clone()),
        ];
        signed.extend(headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.to_string())));
        let signer = Signer {
            access_key: &self.access_key,
            secret_key: &self.secret_key,
            region: &self.region,
            service: "s3",
        };
        let auth = signer.authorization(&sigv4::Request {
            method,
            path: &path,
            query: &query,
            headers: &signed,
            payload_hash: &payload_hash,
            amz_date: &amz_date,
        });

        let mut req = self
            .agent
            .request(method, &url)
            .set("x-amz-content-sha256", &payload_hash)
            .set("x-amz-date", &amz_date)
            .set("Authorization", &auth);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let result = match body {
            Body::Empty => req.call(),
            Body::Bytes(b) => req.send_bytes(b),
            Body::File { path, offset, len } => {
                let mut f = File::open(path).map_err(|e| Fail::Io(format!("Can't read {}: {e}", path.display())))?;
                f.seek(SeekFrom::Start(*offset)).map_err(|e| Fail::Io(format!("Can't read {}: {e}", path.display())))?;
                req.set("Content-Length", &len.to_string()).send(f.take(*len))
            }
        };
        match result {
            Ok(resp) if (200..300).contains(&resp.status()) => Ok(resp),
            Ok(resp) => Err(status_fail(resp)),
            Err(ureq::Error::Status(_, resp)) => Err(status_fail(resp)),
            Err(ureq::Error::Transport(t)) => {
                let dns = t.kind() == ureq::ErrorKind::Dns;
                // An io error while sending the body may be a local read failure; ureq reports both as Io.
                Err(Fail::Transport { dns, msg: t.to_string() })
            }
        }
    }

    // ---- S3 operations -------------------------------------------------------------------

    /// Size of an existing object, None if absent (404, or 403 when we can't list).
    pub fn head_object(&self, key: &str, halt: &Halt) -> Result<Option<u64>, Fail> {
        match self.request("HEAD", Some(key), &[], &[], &Body::Empty, halt) {
            Ok(resp) => Ok(resp.header("content-length").and_then(|v| v.trim().parse().ok())),
            Err(Fail::Status { status: 404 | 403, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn put_object(&self, key: &str, path: &Path, len: u64, content_type: &str, halt: &Halt) -> Result<(), Fail> {
        self.request(
            "PUT",
            Some(key),
            &[],
            &[("Content-Type", content_type)],
            &Body::File { path, offset: 0, len },
            halt,
        )
        .map(|_| ())
    }

    pub fn create_multipart(&self, key: &str, content_type: &str, halt: &Halt) -> Result<String, Fail> {
        let resp = self.request("POST", Some(key), &[("uploads", "")], &[("Content-Type", content_type)], &Body::Empty, halt)?;
        let body = resp.into_string().unwrap_or_default();
        xml_tag(&body, "UploadId").filter(|s| !s.is_empty()).ok_or_else(|| Fail::Status {
            status: 200,
            code: "BadResponse".into(),
            message: "CreateMultipartUpload returned no UploadId".into(),
            bucket_region: None,
        })
    }

    /// Returns the part's ETag.
    #[allow(clippy::too_many_arguments)]
    pub fn upload_part(
        &self,
        key: &str,
        upload_id: &str,
        part_number: u32,
        path: &Path,
        offset: u64,
        len: u64,
        halt: &Halt,
    ) -> Result<String, Fail> {
        let pn = part_number.to_string();
        let resp = self.request(
            "PUT",
            Some(key),
            &[("partNumber", &pn), ("uploadId", upload_id)],
            &[],
            &Body::File { path, offset, len },
            halt,
        )?;
        resp.header("etag").map(str::to_string).ok_or_else(|| Fail::Status {
            status: 200,
            code: "BadResponse".into(),
            message: "UploadPart returned no ETag".into(),
            bucket_region: None,
        })
    }

    pub fn complete_multipart(&self, key: &str, upload_id: &str, etags: &[String], halt: &Halt) -> Result<(), Fail> {
        let body = complete_xml(etags);
        let resp = self.request(
            "POST",
            Some(key),
            &[("uploadId", upload_id)],
            &[("Content-Type", "application/xml")],
            &Body::Bytes(body.as_bytes()),
            halt,
        )?;
        // S3 may answer 200 and still report an error in the body.
        let text = resp.into_string().unwrap_or_default();
        if text.contains("<Error>") {
            return Err(Fail::Status {
                status: 200,
                code: xml_tag(&text, "Code").unwrap_or_default(),
                message: xml_tag(&text, "Message").unwrap_or_default(),
                bucket_region: None,
            });
        }
        Ok(())
    }

    /// Best effort; ignores errors and the halt flag.
    pub fn abort_multipart(&self, key: &str, upload_id: &str) {
        let never = AtomicBool::new(false);
        let halt = Halt { cancel: &never, stop: &never };
        let _ = self.request("DELETE", Some(key), &[("uploadId", upload_id)], &[], &Body::Empty, &halt);
    }

    /// ListObjectsV2 with max-keys=1: proves credentials, region and bucket access.
    pub fn list_one(&self, halt: &Halt) -> Result<(), Fail> {
        self.request("GET", None, &[("list-type", "2"), ("max-keys", "1")], &[], &Body::Empty, halt).map(|_| ())
    }
}

pub fn object_path(bucket: &str, key: Option<&str>) -> String {
    match key {
        Some(k) => format!("/{}/{}", sigv4::uri_encode(bucket, false), sigv4::uri_encode(k, true)),
        None => format!("/{}", sigv4::uri_encode(bucket, false)),
    }
}

pub fn complete_xml(etags: &[String]) -> String {
    let mut s = String::from("<CompleteMultipartUpload>");
    for (i, etag) in etags.iter().enumerate() {
        s.push_str(&format!("<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>", i + 1, xml_escape(etag)));
    }
    s.push_str("</CompleteMultipartUpload>");
    s
}

fn status_fail(resp: ureq::Response) -> Fail {
    let status = resp.status();
    let bucket_region = resp.header("x-amz-bucket-region").map(str::to_string);
    let mut body = String::new();
    let _ = resp.into_reader().take(64 * 1024).read_to_string(&mut body);
    Fail::Status {
        status,
        code: xml_tag(&body, "Code").unwrap_or_default(),
        message: xml_tag(&body, "Message").unwrap_or_default(),
        bucket_region,
    }
}

/// Human-readable message for the UI.
pub fn describe(f: &Fail, host: &str) -> String {
    match f {
        Fail::Cancelled => "Cancelled".into(),
        Fail::Io(msg) => msg.clone(),
        Fail::Transport { dns: true, .. } => {
            format!("Can't find server {host} — check the account ID / endpoint and your internet connection")
        }
        Fail::Transport { msg, .. } => format!("Network error talking to {host} — check your internet connection ({msg})"),
        Fail::Status { status, code, message, bucket_region } => match (code.as_str(), *status) {
            ("NoSuchBucket", _) => "Bucket not found — check the bucket name".into(),
            ("InvalidAccessKeyId", _) => "Access denied — check the access key ID".into(),
            ("SignatureDoesNotMatch", _) => "Access denied — check the secret access key".into(),
            ("RequestTimeTooSkewed", _) => "Your Mac's clock is off — fix the date and time, then retry".into(),
            ("AuthorizationHeaderMalformed" | "PermanentRedirect" | "IllegalLocationConstraintException", _)
            | (_, 301 | 307) => match bucket_region {
                Some(r) => format!("Wrong region — this bucket is in {r}"),
                None => "Wrong region or endpoint for this bucket".into(),
            },
            ("AccessDenied", _) | (_, 401 | 403) => {
                "Access denied — check the access key and that it may read and write this bucket".into()
            }
            (_, 404) => "Bucket not found — check the bucket name".into(),
            (_, s) if s >= 500 => format!("Server error ({s}) — try again later"),
            ("", s) => format!("Request failed (HTTP {s})"),
            (c, s) if message.is_empty() => format!("Request failed: {c} (HTTP {s})"),
            (c, _) => format!("{message} ({c})"),
        },
    }
}

/// Open a file just to make sure it's readable (used for early, clear errors).
pub fn file_len(path: &Path) -> Result<u64, String> {
    std::fs::metadata(path).map(|m| m.len()).map_err(|e| format!("Can't read {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(provider: Provider) -> CloudConfig {
        CloudConfig {
            provider,
            r2_account_id: "abc123".into(),
            region: "eu-west-2".into(),
            bucket: "photos".into(),
            ..Default::default()
        }
    }

    #[test]
    fn endpoints() {
        assert_eq!(
            resolve_endpoint(&cfg(Provider::R2)).unwrap(),
            ("https".into(), "abc123.r2.cloudflarestorage.com".into(), "auto".into())
        );
        assert_eq!(
            resolve_endpoint(&cfg(Provider::S3)).unwrap(),
            ("https".into(), "s3.eu-west-2.amazonaws.com".into(), "eu-west-2".into())
        );
        let mut c = cfg(Provider::S3);
        c.endpoint = "http://LocalHost:9000/".into();
        assert_eq!(resolve_endpoint(&c).unwrap(), ("http".into(), "localhost:9000".into(), "eu-west-2".into()));
        c.endpoint = "https://s3.us-west-004.backblazeb2.com:443".into();
        assert_eq!(resolve_endpoint(&c).unwrap().1, "s3.us-west-004.backblazeb2.com");
        let mut r2 = cfg(Provider::R2);
        r2.r2_account_id.clear();
        assert!(resolve_endpoint(&r2).is_err());
    }

    #[test]
    fn paths_are_encoded_per_segment() {
        assert_eq!(object_path("photos", Some("sdcull/2024-05-01/IMG 0001+.JPG")), "/photos/sdcull/2024-05-01/IMG%200001%2B.JPG");
        assert_eq!(object_path("photos", None), "/photos");
    }

    #[test]
    fn complete_body() {
        let x = complete_xml(&["\"a\"".into(), "\"b\"".into()]);
        assert_eq!(
            x,
            "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>\"a\"</ETag></Part>\
             <Part><PartNumber>2</PartNumber><ETag>\"b\"</ETag></Part></CompleteMultipartUpload>"
        );
    }

    #[test]
    fn xml_parsing_and_messages() {
        let body = "<?xml version=\"1.0\"?><InitiateMultipartUploadResult><UploadId>xyz</UploadId></InitiateMultipartUploadResult>";
        assert_eq!(xml_tag(body, "UploadId").as_deref(), Some("xyz"));
        let st = |status, code: &str| Fail::Status { status, code: code.into(), message: String::new(), bucket_region: None };
        assert_eq!(describe(&st(404, ""), "h"), "Bucket not found — check the bucket name");
        assert_eq!(describe(&st(404, "NoSuchBucket"), "h"), "Bucket not found — check the bucket name");
        assert!(describe(&st(403, ""), "h").starts_with("Access denied"));
        assert_eq!(describe(&st(403, "InvalidAccessKeyId"), "h"), "Access denied — check the access key ID");
        assert_eq!(describe(&st(403, "SignatureDoesNotMatch"), "h"), "Access denied — check the secret access key");
        assert!(describe(&st(503, "SlowDown"), "h").starts_with("Server error"));
    }
}
