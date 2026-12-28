//! The certificate of an app that signs in as itself (`docs/SPEC.md`
//! section 5.3). The file holds the certificate and its private key. Only
//! its path is stored, and it is read again each time a token is needed.

use std::io::Read;
use std::path::Path;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use jiff::Timestamp;
use ring::rand::SystemRandom;
use ring::signature::{KeyPair, RsaKeyPair, RSA_PSS_SHA256};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::error::{Result, SpoError};
use crate::output::sanitize;
use crate::redact::Redactor;
use crate::token::SecretString;

/// More than any key with its chain of certificates.
const MAX_FILE: u64 = 256 * 1024;
/// How long an assertion can be used. Microsoft advises five to ten minutes
/// (Docs).
const LIFETIME: i64 = 600;

pub struct Certificate {
    key: RsaKeyPair,
    /// SHA-256 of the certificate, as the assertion names it.
    thumbprint: [u8; 32],
}

impl std::fmt::Debug for Certificate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Certificate({})", self.thumbprint())
    }
}

impl Certificate {
    /// The lines of its key are registered with the redactor.
    pub fn read(path: &Path, redactor: &Redactor) -> Result<Self> {
        let shown = sanitize(&path.display().to_string());
        let failed =
            |what: String| SpoError::message(format!("the certificate file {shown} {what}"));
        let unreadable = |error: std::io::Error| failed(format!("could not be read: {error}"));
        // Before it is opened, because opening a pipe would wait.
        if !std::fs::metadata(path).map_err(unreadable)?.is_file() {
            return Err(failed("is not a file".to_owned()));
        }
        let file = std::fs::File::open(path).map_err(unreadable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = file.metadata().map_err(unreadable)?.permissions().mode();
            if mode & 0o077 != 0 {
                return Err(failed(
                    "holds a private key and is open to other users of this computer; run \
                     'chmod 600' on it"
                        .to_owned(),
                ));
            }
        }
        let mut data = Vec::new();
        file.take(MAX_FILE + 1)
            .read_to_end(&mut data)
            .map_err(unreadable)?;
        if data.len() as u64 > MAX_FILE {
            return Err(failed("is too large to be a certificate".to_owned()));
        }
        let mut in_key = false;
        for line in String::from_utf8_lossy(&data).lines().map(str::trim) {
            if line.starts_with("-----") {
                in_key = line.starts_with("-----BEGIN ") && line.contains("PRIVATE KEY");
            } else if in_key && line.len() >= 16 {
                redactor.register(line);
            }
        }
        Self::parse(&data).map_err(failed)
    }

    /// The error says what is wrong with the file, and never quotes it.
    fn parse(data: &[u8]) -> std::result::Result<Self, String> {
        const JOIN: &str = "; spo needs one PEM file with the certificate and its key: 'cat \
                            key.pem certificate.pem > app.pem'";
        // A PFX is binary (DER), and starts with a SEQUENCE.
        if data.first() == Some(&0x30) {
            return Err(
                "is not PEM. To convert a PFX: 'openssl pkcs12 -in app.pfx -nodes -out app.pem'"
                    .to_owned(),
            );
        }
        let text = std::str::from_utf8(data).map_err(|_| "is not PEM".to_owned())?;
        let mut keys = Vec::new();
        let mut certificates = Vec::new();
        for (label, body) in blocks(text)? {
            match label {
                "PRIVATE KEY" => keys.push(body),
                "CERTIFICATE" => certificates.push(body),
                "ENCRYPTED PRIVATE KEY" => {
                    return Err(
                        "holds a key with a password, which spo does not ask for. To \
                                remove it: 'openssl pkcs8 -topk8 -nocrypt -in key.pem -out \
                                plain.pem'"
                            .to_owned(),
                    )
                }
                "RSA PRIVATE KEY" | "EC PRIVATE KEY" => {
                    return Err(
                        "holds a key in an older form than PKCS#8. To convert it: 'openssl \
                         pkcs8 -topk8 -nocrypt -in key.pem -out pkcs8.pem'"
                            .to_owned(),
                    )
                }
                _ => {}
            }
        }
        let key = match keys.as_slice() {
            [] => return Err(format!("holds no private key{JOIN}")),
            [only] => RsaKeyPair::from_pkcs8(only)
                .map_err(|_| "holds a key that is not RSA of 2048 to 4096 bits".to_owned())?,
            _ => return Err("holds several private keys; keep the one of the app".to_owned()),
        };
        if certificates.is_empty() {
            return Err(format!("holds no certificate{JOIN}"));
        }
        // The file can also hold the certificates that signed this one.
        let public = key.public_key().as_ref();
        let own = certificates
            .iter()
            .find(|body| public_key(body) == Some(public))
            .ok_or_else(|| "holds a certificate that belongs to another key".to_owned())?;
        Ok(Self {
            thumbprint: Sha256::digest(own).into(),
            key,
        })
    }

    /// In hexadecimal, as `openssl x509 -fingerprint -sha256` shows it
    /// without the colons. It is not a secret.
    pub fn thumbprint(&self) -> String {
        self.thumbprint
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect()
    }

    /// The signed statement that proves to `audience` who asks. It is a
    /// credential until it expires.
    pub fn assertion(
        &self,
        client_id: &str,
        audience: &str,
        now: Timestamp,
    ) -> Result<SecretString> {
        let header = json!({
            "alg": "PS256",
            "typ": "JWT",
            "x5t#S256": URL_SAFE_NO_PAD.encode(self.thumbprint),
        });
        let mut id = [0; 16];
        getrandom::fill(&mut id)
            .map_err(|error| SpoError::message(format!("no random numbers: {error}")))?;
        let claims = json!({
            "aud": audience,
            "iss": client_id,
            "sub": client_id,
            "jti": uuid::Builder::from_random_bytes(id).into_uuid().to_string(),
            "nbf": now.as_second(),
            "iat": now.as_second(),
            "exp": now.as_second() + LIFETIME,
        });
        let part = |value: &serde_json::Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let signed = format!("{}.{}", part(&header), part(&claims));
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PSS_SHA256,
                &SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .map_err(|_| SpoError::message("the certificate's key could not sign"))?;
        Ok(SecretString::new(format!(
            "{signed}.{}",
            URL_SAFE_NO_PAD.encode(signature)
        )))
    }
}

/// The public key in a certificate (X.509, in DER), in the form that `ring`
/// gives an RSA key: the content of the `BIT STRING`.
fn public_key(certificate: &[u8]) -> Option<&[u8]> {
    const SEQUENCE: u8 = 0x30;
    const VERSION: u8 = 0xa0;
    const BIT_STRING: u8 = 0x03;
    /// The first element: its tag, its content, and what follows it.
    fn element(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (tag, data) = data.split_first()?;
        let (first, data) = data.split_first()?;
        let (length, data) = if *first < 0x80 {
            (usize::from(*first), data)
        } else {
            let bytes = usize::from(first & 0x7f);
            if bytes == 0 || bytes > 4 {
                return None;
            }
            let (length, data) = data.split_at_checked(bytes)?;
            let length = length
                .iter()
                .fold(0, |sum, byte| (sum << 8) | usize::from(*byte));
            (length, data)
        };
        let (content, rest) = data.split_at_checked(length)?;
        Some((*tag, content, rest))
    }
    let inside = |data| element(data).filter(|found| found.0 == SEQUENCE);
    let (_, whole, after) = inside(certificate)?;
    if !after.is_empty() {
        return None;
    }
    let (_, mut fields, _) = inside(whole)?;
    let (tag, _, rest) = element(fields)?;
    if tag == VERSION {
        fields = rest;
    }
    // Serial number, signature algorithm, issuer, validity and subject.
    for _ in 0..5 {
        fields = element(fields)?.2;
    }
    let (_, key, _) = inside(fields)?;
    let (_, _, key) = inside(key)?;
    let (tag, bits, _) = element(key)?;
    // The first byte counts the unused bits.
    let (unused, bits) = bits.split_first()?;
    (tag == BIT_STRING && *unused == 0).then_some(bits)
}

/// The label and the bytes of each block of a PEM file. Text around them,
/// such as `openssl pkcs12` writes, is skipped.
fn blocks(text: &str) -> std::result::Result<Vec<(&str, Vec<u8>)>, String> {
    let mut found = Vec::new();
    let mut open: Option<(&str, String)> = None;
    for line in text.lines().map(str::trim) {
        let label = |edge: &str| line.strip_prefix(edge)?.strip_suffix("-----");
        if let Some(begin) = label("-----BEGIN ") {
            open = Some((begin, String::new()));
        } else if let Some(end) = label("-----END ") {
            // Its label is not quoted: a damaged file can have anything there.
            let damaged = || "has a damaged block".to_owned();
            let (begin, body) = open.take().ok_or_else(damaged)?;
            // An older key can have header lines in its block. Its label is
            // enough to say what to do.
            let body = if begin.ends_with("PRIVATE KEY") && begin != "PRIVATE KEY" {
                Vec::new()
            } else {
                STANDARD.decode(body).map_err(|_| damaged())?
            };
            if begin != end {
                return Err(damaged());
            }
            found.push((begin, body));
        } else if let Some((_, body)) = &mut open {
            body.push_str(line);
        }
    }
    if open.is_some() {
        return Err("ends in the middle of a block".to_owned());
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{UnparsedPublicKey, RSA_PSS_2048_8192_SHA256};
    use serde_json::Value;

    const APP: &str = include_str!("../tests/fixtures/auth/made-up-app.pem");

    fn part(label: &str) -> &'static str {
        let start = APP.find(&format!("-----BEGIN {label}-----")).unwrap();
        let end = format!("-----END {label}-----");
        &APP[start..APP.find(&end).unwrap() + end.len()]
    }

    #[test]
    fn an_assertion_says_who_asks_and_is_signed() {
        let certificate = Certificate::parse(APP.as_bytes()).unwrap();
        let now = crate::env::test_epoch();
        let audience = "https://login.example/token";
        let jwt = certificate.assertion("the-app", audience, now).unwrap();
        let (signed, signature) = jwt.expose().rsplit_once('.').unwrap();
        UnparsedPublicKey::new(
            &RSA_PSS_2048_8192_SHA256,
            certificate.key.public_key().as_ref(),
        )
        .verify(
            signed.as_bytes(),
            &URL_SAFE_NO_PAD.decode(signature).unwrap(),
        )
        .unwrap();
        let (header, claims) = signed.split_once('.').unwrap();
        let read = |part: &str| -> Value {
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap()
        };
        let der = STANDARD
            .decode(
                part("CERTIFICATE")
                    .lines()
                    .filter(|line| !line.starts_with('-'))
                    .collect::<String>(),
            )
            .unwrap();
        assert_eq!(
            read(header),
            json!({"alg": "PS256", "typ": "JWT",
                   "x5t#S256": URL_SAFE_NO_PAD.encode(Sha256::digest(der))})
        );
        let claims = read(claims);
        assert_eq!(claims["aud"], audience);
        assert_eq!(claims["iss"], "the-app");
        assert_eq!(claims["sub"], "the-app");
        assert_eq!(claims["nbf"], now.as_second());
        assert_eq!(claims["exp"], now.as_second() + 600);
        let again = certificate.assertion("the-app", audience, now).unwrap();
        assert_ne!(again.expose(), jwt.expose());
    }

    #[test]
    fn a_file_that_cannot_be_used_says_what_to_do_and_quotes_nothing() {
        let (key, certificate) = (part("PRIVATE KEY"), part("CERTIFICATE"));
        let body = key.lines().nth(1).unwrap();
        let relabelled = key.replace("PRIVATE KEY", "RSA PRIVATE KEY");
        let locked = key.replace("PRIVATE KEY", "ENCRYPTED PRIVATE KEY");
        for (text, says) in [
            (key.to_owned(), "holds no certificate"),
            (certificate.to_owned(), "holds no private key"),
            (format!("{key}\n{key}\n{certificate}"), "several"),
            (format!("{relabelled}\n{certificate}"), "pkcs8 -topk8"),
            (format!("{locked}\n{certificate}"), "with a password"),
            (key[..key.len() - 30].to_owned(), "middle of a block"),
            (key.replace(body, "!"), "damaged block"),
            (
                key.replace("END PRIVATE KEY", &format!("END {body}")),
                "damaged block",
            ),
            (
                // The right public key, but not in a certificate.
                format!(
                    "{key}\n-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----",
                    STANDARD.encode(
                        Certificate::parse(APP.as_bytes())
                            .unwrap()
                            .key
                            .public_key()
                            .as_ref()
                    )
                ),
                "another key",
            ),
            (
                format!(
                    "{key}\n{}",
                    certificate.replace(certificate.lines().nth(8).unwrap(), &"A".repeat(64))
                ),
                "another key",
            ),
            (String::new(), "holds no private key"),
            ("0\u{1}".to_owned(), "PFX"),
        ] {
            let error = Certificate::parse(text.as_bytes()).unwrap_err();
            assert!(error.contains(says), "{error}");
            assert!(!error.contains(body));
        }
        // Order, and what openssl writes between the blocks, do not matter.
        let text = format!("Bag Attributes\n  x: y\n{certificate}\nKey Attributes\n{key}\n");
        assert!(Certificate::parse(text.as_bytes()).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_key_that_others_can_read_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), APP).unwrap();
        for (mode, good) in [(0o600, true), (0o400, true), (0o640, false), (0o604, false)] {
            std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(mode)).unwrap();
            let redactor = Redactor::new();
            let read = Certificate::read(file.path(), &redactor);
            assert_eq!(read.is_ok(), good, "{mode:o}");
            if let Err(error) = read {
                assert!(error.to_string().contains("chmod 600"));
            } else {
                let line = part("PRIVATE KEY").lines().nth(3).unwrap();
                assert!(!redactor.redact(line).contains(line));
            }
        }
        assert!(Certificate::read(Path::new("/"), &Redactor::new()).is_err());
    }
}
