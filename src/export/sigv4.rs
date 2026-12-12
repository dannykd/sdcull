//! AWS Signature Version 4 for S3-compatible services (header-based auth).

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// Payload hash for bodies we stream without hashing (allowed by S3 and R2 over HTTPS).
pub const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";
/// SHA-256 of the empty string.
pub const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// SigV4 URI encoding: unreserved characters (A-Z a-z 0-9 - _ . ~) stay, everything else becomes
/// %XX (uppercase hex, UTF-8 bytes). With `keep_slash`, '/' stays too (object key paths).
pub fn uri_encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b'/' if keep_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Canonical query string: each name and value URI-encoded, sorted by name then value.
/// Also usable verbatim as the request URL's query.
pub fn canonical_query(params: &[(String, String)]) -> String {
    let mut enc: Vec<(String, String)> =
        params.iter().map(|(k, v)| (uri_encode(k, false), uri_encode(v, false))).collect();
    enc.sort();
    enc.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

/// Who signs, and for which region/service.
pub struct Signer<'a> {
    pub access_key: &'a str,
    pub secret_key: &'a str,
    pub region: &'a str,
    pub service: &'a str,
}

/// One request to sign. `path` is the already URI-encoded canonical path ("/bucket/key").
/// `headers` must include `host`, `x-amz-date` and `x-amz-content-sha256`; every header given
/// is signed.
pub struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a [(String, String)],
    pub headers: &'a [(String, String)],
    pub payload_hash: &'a str,
    /// ISO 8601 basic format, e.g. "20130524T000000Z".
    pub amz_date: &'a str,
}

fn canonical_headers(headers: &[(String, String)]) -> (String, String) {
    let mut hs: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.split_whitespace().collect::<Vec<_>>().join(" ")))
        .collect();
    hs.sort();
    let canonical = hs.iter().map(|(k, v)| format!("{k}:{v}\n")).collect::<String>();
    let signed = hs.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
    (canonical, signed)
}

impl Signer<'_> {
    fn scope(&self, date: &str) -> String {
        format!("{date}/{}/{}/aws4_request", self.region, self.service)
    }

    pub fn canonical_request(&self, req: &Request) -> (String, String) {
        let (headers, signed) = canonical_headers(req.headers);
        let cr = format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            req.method,
            req.path,
            canonical_query(req.query),
            headers,
            signed,
            req.payload_hash
        );
        (cr, signed)
    }

    /// Returns (signed header list, hex signature).
    pub fn sign(&self, req: &Request) -> (String, String) {
        let date = &req.amz_date[..8.min(req.amz_date.len())];
        let (cr, signed) = self.canonical_request(req);
        let string_to_sign =
            format!("AWS4-HMAC-SHA256\n{}\n{}\n{}", req.amz_date, self.scope(date), sha256_hex(cr.as_bytes()));
        let k_date = hmac(format!("AWS4{}", self.secret_key).as_bytes(), date.as_bytes());
        let k_region = hmac(&k_date, self.region.as_bytes());
        let k_service = hmac(&k_region, self.service.as_bytes());
        let k_signing = hmac(&k_service, b"aws4_request");
        (signed, hex::encode(hmac(&k_signing, string_to_sign.as_bytes())))
    }

    /// The full `Authorization` header value.
    pub fn authorization(&self, req: &Request) -> String {
        let (signed, sig) = self.sign(req);
        let date = &req.amz_date[..8.min(req.amz_date.len())];
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{},SignedHeaders={signed},Signature={sig}",
            self.access_key,
            self.scope(date)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AK: &str = "AKIAIOSFODNN7EXAMPLE";
    const SK: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";

    fn signer() -> Signer<'static> {
        Signer { access_key: AK, secret_key: SK, region: "us-east-1", service: "s3" }
    }

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    // AWS docs, "Signature Calculations for the Authorization Header", GET Object example.
    #[test]
    fn aws_get_object_vector() {
        let headers = h(&[
            ("Host", "examplebucket.s3.amazonaws.com"),
            ("Range", "bytes=0-9"),
            ("x-amz-content-sha256", EMPTY_SHA256),
            ("x-amz-date", "20130524T000000Z"),
        ]);
        let req = Request {
            method: "GET",
            path: "/test.txt",
            query: &[],
            headers: &headers,
            payload_hash: EMPTY_SHA256,
            amz_date: "20130524T000000Z",
        };
        let (signed, sig) = signer().sign(&req);
        assert_eq!(signed, "host;range;x-amz-content-sha256;x-amz-date");
        assert_eq!(sig, "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41");
        assert_eq!(
            signer().authorization(&req),
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,\
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date,\
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    // Same docs page: GET Bucket lifecycle (empty-valued query parameter).
    #[test]
    fn aws_get_lifecycle_vector() {
        let headers = h(&[
            ("host", "examplebucket.s3.amazonaws.com"),
            ("x-amz-content-sha256", EMPTY_SHA256),
            ("x-amz-date", "20130524T000000Z"),
        ]);
        let query = vec![("lifecycle".to_string(), String::new())];
        let req = Request {
            method: "GET",
            path: "/",
            query: &query,
            headers: &headers,
            payload_hash: EMPTY_SHA256,
            amz_date: "20130524T000000Z",
        };
        assert_eq!(signer().sign(&req).1, "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543");
    }

    // Same docs page: GET Bucket (List Objects), query params sorted.
    #[test]
    fn aws_list_objects_vector() {
        let headers = h(&[
            ("host", "examplebucket.s3.amazonaws.com"),
            ("x-amz-content-sha256", EMPTY_SHA256),
            ("x-amz-date", "20130524T000000Z"),
        ]);
        let query = vec![("prefix".to_string(), "J".to_string()), ("max-keys".to_string(), "2".to_string())];
        let req = Request {
            method: "GET",
            path: "/",
            query: &query,
            headers: &headers,
            payload_hash: EMPTY_SHA256,
            amz_date: "20130524T000000Z",
        };
        assert_eq!(signer().sign(&req).1, "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7");
    }

    #[test]
    fn uri_encoding() {
        assert_eq!(uri_encode("a b/c+d~e_f-g.h", true), "a%20b/c%2Bd~e_f-g.h");
        assert_eq!(uri_encode("a/b", false), "a%2Fb");
        assert_eq!(uri_encode("é*", true), "%C3%A9%2A");
        assert_eq!(uri_encode("A=1&B", false), "A%3D1%26B");
    }

    #[test]
    fn canonical_query_sorted_and_encoded() {
        let q = vec![
            ("uploadId".to_string(), "a/b=c".to_string()),
            ("partNumber".to_string(), "3".to_string()),
            ("uploads".to_string(), String::new()),
        ];
        assert_eq!(canonical_query(&q), "partNumber=3&uploadId=a%2Fb%3Dc&uploads=");
    }

    #[test]
    fn sha256_empty() {
        assert_eq!(sha256_hex(b""), EMPTY_SHA256);
    }
}
