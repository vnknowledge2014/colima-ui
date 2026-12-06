//! Constrained Local Root CA (`*.colima.localhost` only) for zero-config HTTPS.
//!
//! Security model:
//! - Generates a local P-256 ECDSA Root CA (`CN=ColimaUI Local Domains CA`)
//!   with a **critical** RFC 5280 `NameConstraints` extension (`OID 2.5.29.30`):
//!   - `permittedSubtrees`: `dNSName ".colima.localhost"` and `"colima.localhost"`
//!   - `excludedSubtrees`: `iPAddress 0.0.0.0/0` and `::/0`
//! - Even if the local CA private key were ever compromised, any modern
//!   RFC 5280 / WebPKI verifier (macOS Security.framework, Chrome, curl,
//!   rustls-webpki) rejects certificates issued for external domains or IPs with
//!   `NameConstraintViolation`.
//! - Persisted under `~/.colima-ui/local-ca/` (or `temp_dir` under tests) with
//!   `0700` directory and `0600` file permissions.
//! - Uses pure-Rust ASN.1 DER encoding + `ring` + `rustls` + `rustls-pki-types`
//!   with zero extra dependencies added to `Cargo.lock`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use chrono::{Datelike, Duration, Timelike, Utc};
use ring::rand::SystemRandom;
use ring::signature::{self, EcdsaKeyPair, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::commands::activity::{self, ActivityEntry, ActivityKind};
use crate::path_util;

/// Common Name of the local development Root CA.
pub const CA_COMMON_NAME: &str = "ColimaUI Local Domains CA";
/// Permitted DNS suffix enforced by critical X.509 `NameConstraints`.
pub const PERMITTED_SUFFIX: &str = ".colima.localhost";
/// Apex domain also permitted alongside subdomains.
pub const PERMITTED_APEX: &str = "colima.localhost";
/// Excluded IP CIDR ranges enforced by critical X.509 `NameConstraints`.
pub const EXCLUDED_IPS: &[&str] = &["0.0.0.0/0", "::/0"];

const CA_VALIDITY_DAYS: i64 = 3650;
const LEAF_VALIDITY_DAYS: i64 = 365;

// ASN.1 Object Identifiers (encoded content bytes without tag/length).
const OID_COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03]; // 2.5.4.3
const OID_ECDSA_WITH_SHA256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02]; // 1.2.840.10045.4.3.2
const OID_EC_PUBLIC_KEY: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01]; // 1.2.840.10045.2.1
const OID_PRIME256V1: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07]; // 1.2.840.10045.3.1.7

const OID_SUBJECT_KEY_IDENTIFIER: &[u8] = &[0x55, 0x1D, 0x0E]; // 2.5.29.14
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1D, 0x0F]; // 2.5.29.15
const OID_SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1D, 0x11]; // 2.5.29.17
const OID_BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1D, 0x13]; // 2.5.29.19
const OID_NAME_CONSTRAINTS: &[u8] = &[0x55, 0x1D, 0x1E]; // 2.5.29.30
const OID_AUTHORITY_KEY_IDENTIFIER: &[u8] = &[0x55, 0x1D, 0x23]; // 2.5.29.35
const OID_EXT_KEY_USAGE: &[u8] = &[0x55, 0x1D, 0x25]; // 2.5.29.37
const OID_EKU_SERVER_AUTH: &[u8] = &[0x2B, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01]; // 1.3.6.1.5.5.7.3.1

/// Public status summary for the local constrained Root CA.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CaStatus {
    pub initialized: bool,
    pub cert_path: String,
    pub fingerprint_sha256: String,
    pub trusted_by_os: bool,
    pub permitted_suffix: String,
    pub excluded_ips: Vec<String>,
    pub trust_instructions: String,
}

/// Loaded or freshly generated Root CA material in memory.
#[derive(Clone)]
pub struct LocalCaMaterial {
    pub key_pkcs8_der: Vec<u8>,
    pub cert_der: Vec<u8>,
    pub cert_pem: String,
    pub cert_path: PathBuf,
    pub fingerprint_sha256: String,
    pub subject_key_id: [u8; 20],
}

impl std::fmt::Debug for LocalCaMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalCaMaterial")
            .field("cert_path", &self.cert_path)
            .field("fingerprint_sha256", &self.fingerprint_sha256)
            .finish_non_exhaustive()
    }
}

/// Minted end-entity certificate and private key in DER format.
#[derive(Clone)]
pub struct LeafCertMaterial {
    pub hostname: String,
    pub key_pkcs8_der: Vec<u8>,
    pub cert_der: Vec<u8>,
}

/// Returns the private directory where the local Root CA is persisted.
///
/// Automatically isolated inside `std::env::temp_dir()` during test runs so
/// tests never read or modify the live `~/.colima-ui/local-ca/` directory.
pub fn local_ca_dir() -> PathBuf {
    if path_util::is_test_environment() {
        return std::env::temp_dir().join(format!("cui-test-local-ca-{}", std::process::id()));
    }
    path_util::app_data_dir().join("local-ca")
}

/// Initialize a new P-256 `NameConstraints` Root CA in `local_ca_dir()`, or
/// load the existing one if both `ca.key.pem` and `ca.crt.pem` are already valid.
pub fn init_or_load_ca() -> Result<LocalCaMaterial, String> {
    init_or_load_ca_at(&local_ca_dir())
}

/// Same as [`init_or_load_ca`] rooted at an explicit directory.
pub fn init_or_load_ca_at(dir: &Path) -> Result<LocalCaMaterial, String> {
    path_util::ensure_private_dir(dir)
        .map_err(|e| format!("Failed to prepare local CA directory {}: {e}", dir.display()))?;

    let key_path = dir.join("ca.key.pem");
    let cert_path = dir.join("ca.crt.pem");

    if let Ok(loaded) = load_ca_files(&key_path, &cert_path) {
        return Ok(loaded);
    }

    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
        .map_err(|_| "Failed to generate P-256 Root CA key pair".to_string())?;
    let key_pkcs8_der = pkcs8.as_ref().to_vec();
    let key_pair =
        EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_ASN1_SIGNING, &key_pkcs8_der, &rng)
            .map_err(|_| "Failed to reload generated P-256 Root CA key pair".to_string())?;

    let subject_key_id = compute_ski_20(key_pair.public_key().as_ref());
    let cert_der = build_root_ca_cert_der(&key_pair, &subject_key_id)?;
    let cert_pem = encode_pem("CERTIFICATE", &cert_der);
    let key_pem = encode_pem("PRIVATE KEY", &key_pkcs8_der);

    path_util::write_private_file(&key_path, key_pem.as_bytes())
        .map_err(|e| format!("Failed to write {}: {e}", key_path.display()))?;
    path_util::write_private_file(&cert_path, cert_pem.as_bytes())
        .map_err(|e| format!("Failed to write {}: {e}", cert_path.display()))?;

    let fingerprint_sha256 = sha256_colon_hex(&cert_der);

    Ok(LocalCaMaterial {
        key_pkcs8_der,
        cert_der,
        cert_pem,
        cert_path,
        fingerprint_sha256,
        subject_key_id,
    })
}

fn load_ca_files(key_path: &Path, cert_path: &Path) -> Result<LocalCaMaterial, String> {
    let key_pem = std::fs::read_to_string(key_path)
        .map_err(|e| format!("Failed to read {}: {e}", key_path.display()))?;
    let cert_pem = std::fs::read_to_string(cert_path)
        .map_err(|e| format!("Failed to read {}: {e}", cert_path.display()))?;

    let key_pkcs8_der = decode_pem(&key_pem, "PRIVATE KEY")?;
    let cert_der = decode_pem(&cert_pem, "CERTIFICATE")?;

    let rng = SystemRandom::new();
    let key_pair =
        EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_ASN1_SIGNING, &key_pkcs8_der, &rng)
            .map_err(|_| "Stored CA private key is invalid".to_string())?;
    let subject_key_id = compute_ski_20(key_pair.public_key().as_ref());
    let fingerprint_sha256 = sha256_colon_hex(&cert_der);

    Ok(LocalCaMaterial {
        key_pkcs8_der,
        cert_der,
        cert_pem,
        cert_path: cert_path.to_path_buf(),
        fingerprint_sha256,
        subject_key_id,
    })
}

/// Inspect the current local Root CA status without mutating disk or OS state.
pub fn get_ca_status() -> CaStatus {
    get_ca_status_at(&local_ca_dir())
}

/// Same as [`get_ca_status`] for a specific directory.
pub fn get_ca_status_at(dir: &Path) -> CaStatus {
    let key_path = dir.join("ca.key.pem");
    let cert_path = dir.join("ca.crt.pem");
    let instructions = trust_ca_instructions(&cert_path);

    if let Ok(mat) = load_ca_files(&key_path, &cert_path) {
        let trusted_by_os = if path_util::is_test_environment() {
            false
        } else {
            is_ca_trusted_by_os(&mat.cert_der, &cert_path)
        };
        return CaStatus {
            initialized: true,
            cert_path: cert_path.to_string_lossy().to_string(),
            fingerprint_sha256: mat.fingerprint_sha256,
            trusted_by_os,
            permitted_suffix: PERMITTED_SUFFIX.to_string(),
            excluded_ips: EXCLUDED_IPS.iter().map(|s| (*s).to_string()).collect(),
            trust_instructions: instructions,
        };
    }

    CaStatus {
        initialized: false,
        cert_path: cert_path.to_string_lossy().to_string(),
        fingerprint_sha256: String::new(),
        trusted_by_os: false,
        permitted_suffix: PERMITTED_SUFFIX.to_string(),
        excluded_ips: EXCLUDED_IPS.iter().map(|s| (*s).to_string()).collect(),
        trust_instructions: instructions,
    }
}

/// Return safe, explicit OS instructions for trusting `cert_path` manually.
pub fn trust_ca_instructions(cert_path: &Path) -> String {
    let p = cert_path.display();
    if cfg!(target_os = "macos") {
        format!(
            "security add-trusted-cert -r trustRoot -k ~/Library/Keychains/login.keychain-db \"{}\"",
            p
        )
    } else if cfg!(target_os = "linux") {
        format!(
            "sudo cp \"{}\" /usr/local/share/ca-certificates/colima-ui-local-ca.crt && sudo update-ca-certificates",
            p
        )
    } else {
        format!("Import {} into your OS Trusted Root Certification Authorities store.", p)
    }
}

/// Initialize (if needed) and explicitly install the constrained local CA into
/// the current user's OS trust store. Records the action to `activity`.
pub fn install_local_ca() -> Result<CaStatus, String> {
    let mat = init_or_load_ca()?;
    let res = install_cert_in_os_trust(&mat.cert_path);
    activity::record(
        ActivityEntry::new(ActivityKind::Config, "install_ca", "local_ca", CA_COMMON_NAME)
            .named(CA_COMMON_NAME)
            .detail(format!(
                "Install constrained local Root CA ({}) to OS trust store",
                mat.cert_path.display()
            ))
            .outcome_of(&res),
    );
    res?;
    Ok(get_ca_status())
}

/// Remove the constrained local CA from the OS trust store (if present) and
/// remove local CA key/cert material. Records the action to `activity`.
pub fn uninstall_local_ca() -> Result<CaStatus, String> {
    let dir = local_ca_dir();
    let cert_path = dir.join("ca.crt.pem");
    let key_path = dir.join("ca.key.pem");

    let res = (|| -> Result<(), String> {
        if cert_path.exists() && !path_util::is_test_environment() {
            uninstall_cert_from_os_trust(&cert_path)?;
        }
        if key_path.exists() {
            std::fs::remove_file(&key_path)
                .map_err(|e| format!("Failed to remove {}: {e}", key_path.display()))?;
        }
        if cert_path.exists() {
            std::fs::remove_file(&cert_path)
                .map_err(|e| format!("Failed to remove {}: {e}", cert_path.display()))?;
        }
        Ok(())
    })();

    activity::record(
        ActivityEntry::new(
            ActivityKind::Destructive,
            "uninstall_ca",
            "local_ca",
            CA_COMMON_NAME,
        )
        .named(CA_COMMON_NAME)
        .detail("Remove constrained local Root CA from OS trust store and local storage")
        .outcome_of(&res),
    );
    res?;
    Ok(get_ca_status())
}

fn install_cert_in_os_trust(cert_path: &Path) -> Result<(), String> {
    if path_util::is_test_environment() {
        return Ok(());
    }
    if cfg!(target_os = "macos") {
        let keychain = macos_login_keychain()?;
        let output = Command::new("/usr/bin/security")
            .arg("add-trusted-cert")
            .arg("-r")
            .arg("trustRoot")
            .arg("-k")
            .arg(&keychain)
            .arg(cert_path)
            .output()
            .map_err(|e| format!("Failed to invoke security(1): {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "security add-trusted-cert failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        return Ok(());
    }
    if cfg!(target_os = "linux") {
        return Err(format!(
            "Automatic system trust store installation on Linux requires root privileges. Run: {}",
            trust_ca_instructions(cert_path)
        ));
    }
    Err(trust_ca_instructions(cert_path))
}

fn uninstall_cert_from_os_trust(cert_path: &Path) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let keychain = macos_login_keychain()?;
        let _ = Command::new("/usr/bin/security")
            .arg("remove-trusted-cert")
            .arg(cert_path)
            .output();
        // Best-effort cleanup of the cert entry in the user's login keychain.
        let _ = Command::new("/usr/bin/security")
            .arg("delete-certificate")
            .arg("-c")
            .arg(CA_COMMON_NAME)
            .arg(&keychain)
            .output();
        return Ok(());
    }
    Ok(())
}

fn macos_login_keychain() -> Result<PathBuf, String> {
    let home = std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| "HOME is not set; cannot locate login keychain".to_string())?;
    let db = PathBuf::from(&home).join("Library/Keychains/login.keychain-db");
    if db.exists() {
        return Ok(db);
    }
    Ok(PathBuf::from(home).join("Library/Keychains/login.keychain"))
}

fn is_ca_trusted_by_os(cert_der: &[u8], cert_path: &Path) -> bool {
    if cfg!(target_os = "macos") {
        let mut hasher = Sha256::new();
        hasher.update(cert_der);
        let expected_hex = hex_upper(&hasher.finalize());
        let Ok(output) = Command::new("/usr/bin/security")
            .args(["find-certificate", "-a", "-Z", "-c", CA_COMMON_NAME])
            .output()
        else {
            return false;
        };
        if !output.status.success() {
            return false;
        }
        let stdout = String::from_utf8_lossy(&output.stdout).to_ascii_uppercase();
        if !stdout.contains(&expected_hex) {
            return false;
        }
        return Command::new("/usr/bin/security")
            .arg("verify-cert")
            .arg("-c")
            .arg(cert_path)
            .output()
            .is_ok_and(|verify_out| verify_out.status.success());
    }

    if cfg!(target_os = "linux") {
        let candidates = [
            Path::new("/usr/local/share/ca-certificates/colima-ui-local-ca.crt"),
            Path::new("/etc/pki/ca-trust/source/anchors/colima-ui-local-ca.crt"),
        ];
        if let Ok(ours) = std::fs::read_to_string(cert_path) {
            return candidates
                .iter()
                .any(|p| std::fs::read_to_string(p).is_ok_and(|c| c.trim() == ours.trim()));
        }
    }

    false
}

/// Validate that `hostname` is strictly `colima.localhost` or `*.colima.localhost`.
///
/// Rejects arbitrary domains, IP addresses, control characters, whitespace, empty
/// labels (`..`), leading/trailing dots, and mid-label or non-leading wildcards.
pub fn validate_colima_hostname(hostname: &str) -> Result<String, String> {
    if hostname.is_empty() || hostname.len() > 253 {
        return Err("Hostname length must be 1..=253 bytes".to_string());
    }
    if hostname.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Hostname must not contain whitespace or control characters".to_string());
    }
    if !hostname.is_ascii() {
        return Err("Hostname must be ASCII".to_string());
    }

    let lower = hostname.to_ascii_lowercase();
    if IpAddr::from_str(&lower).is_ok() {
        return Err("IP addresses are excluded by the local CA NameConstraints".to_string());
    }

    let is_apex = lower == PERMITTED_APEX;
    let is_subdomain = lower.ends_with(PERMITTED_SUFFIX);
    if !is_apex && !is_subdomain {
        return Err(format!(
            "Hostname '{hostname}' must be '{PERMITTED_APEX}' or '*{PERMITTED_SUFFIX}'"
        ));
    }

    let labels: Vec<&str> = lower.split('.').collect();
    if labels.iter().any(|l| l.is_empty()) {
        return Err("Hostname must not contain empty labels".to_string());
    }

    for (idx, label) in labels.iter().enumerate() {
        if *label == "*" {
            if idx != 0 || labels.len() < 3 {
                return Err("Wildcard label '*' is only permitted as the leftmost label".to_string());
            }
            continue;
        }
        if label.contains('*') {
            return Err("Partial wildcard labels are not permitted".to_string());
        }
        if label.len() > 63 {
            return Err("DNS label exceeds 63 bytes".to_string());
        }
        let bytes = label.as_bytes();
        if !bytes.first().is_some_and(|b| b.is_ascii_alphanumeric())
            || !bytes.last().is_some_and(|b| b.is_ascii_alphanumeric())
        {
            return Err(format!("Invalid DNS label boundaries in '{label}'"));
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return Err(format!("Invalid character in DNS label '{label}'"));
        }
    }

    Ok(lower)
}

/// Mint an ECDSA P-256 leaf certificate signed by `ca` for a validated
/// `colima.localhost` / `*.colima.localhost` hostname.
pub fn mint_leaf_cert(ca: &LocalCaMaterial, hostname: &str) -> Result<LeafCertMaterial, String> {
    let valid_host = validate_colima_hostname(hostname)?;
    mint_leaf_cert_inner(ca, &valid_host, SanKind::Dns(&valid_host))
}

#[derive(Clone, Copy)]
enum SanKind<'a> {
    Dns(&'a str),
    #[cfg(test)]
    Ip(&'a [u8]),
}

fn mint_leaf_cert_inner(
    ca: &LocalCaMaterial,
    cn_label: &str,
    san: SanKind<'_>,
) -> Result<LeafCertMaterial, String> {
    let rng = SystemRandom::new();
    let ca_key = EcdsaKeyPair::from_pkcs8(
        &signature::ECDSA_P256_SHA256_ASN1_SIGNING,
        &ca.key_pkcs8_der,
        &rng,
    )
    .map_err(|_| "Failed to load Root CA private key".to_string())?;

    let leaf_pkcs8 =
        EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
            .map_err(|_| "Failed to generate leaf ECDSA key pair".to_string())?;
    let leaf_pkcs8_der = leaf_pkcs8.as_ref().to_vec();
    let leaf_key = EcdsaKeyPair::from_pkcs8(
        &signature::ECDSA_P256_SHA256_ASN1_SIGNING,
        &leaf_pkcs8_der,
        &rng,
    )
    .map_err(|_| "Failed to load generated leaf key pair".to_string())?;

    let cn_trimmed: String = cn_label.chars().take(64).collect();
    let issuer_dn = encode_cn_dn(CA_COMMON_NAME);
    let subject_dn = encode_cn_dn(&cn_trimmed);

    let now = Utc::now();
    let not_before = now - Duration::minutes(5);
    let not_after = now + Duration::days(LEAF_VALIDITY_DAYS);

    let sig_alg = sig_alg_ecdsa_sha256();
    let spki = encode_ec_p256_spki(leaf_key.public_key().as_ref());

    // Extensions for leaf cert:
    // - BasicConstraints (critical): CA=FALSE
    // - KeyUsage (critical): digitalSignature (bit 0 -> 0x80, unused_bits=7)
    // - ExtendedKeyUsage (non-critical): serverAuth
    // - AuthorityKeyIdentifier (non-critical): keyIdentifier = ca.subject_key_id
    // - SubjectAltName (non-critical): dNSName or iPAddress
    let ext_bc = encode_extension(
        OID_BASIC_CONSTRAINTS,
        true,
        &der_sequence(&[]),
    );
    let ext_ku = encode_extension(OID_KEY_USAGE, true, &der_bit_string(7, &[0x80]));
    let ext_eku = encode_extension(
        OID_EXT_KEY_USAGE,
        false,
        &der_sequence(&der_oid(OID_EKU_SERVER_AUTH)),
    );
    let aki_inner = der_tlv(0x80, &ca.subject_key_id);
    let ext_aki = encode_extension(
        OID_AUTHORITY_KEY_IDENTIFIER,
        false,
        &der_sequence(&aki_inner),
    );
    let san_entry = match san {
        SanKind::Dns(name) => der_tlv(0x82, name.as_bytes()),
        #[cfg(test)]
        SanKind::Ip(bytes) => der_tlv(0x87, bytes),
    };
    let ext_san = encode_extension(OID_SUBJECT_ALT_NAME, false, &der_sequence(&san_entry));

    let mut exts = Vec::new();
    exts.extend_from_slice(&ext_bc);
    exts.extend_from_slice(&ext_ku);
    exts.extend_from_slice(&ext_eku);
    exts.extend_from_slice(&ext_aki);
    exts.extend_from_slice(&ext_san);

    let cert_der = build_signed_x509_v3(
        &ca_key,
        &sig_alg,
        &issuer_dn,
        not_before,
        not_after,
        &subject_dn,
        &spki,
        &exts,
    )?;

    Ok(LeafCertMaterial {
        hostname: cn_label.to_string(),
        key_pkcs8_der: leaf_pkcs8_der,
        cert_der,
    })
}

/// Build a `tokio_rustls::TlsAcceptor` that dynamically mints and caches P-256
/// leaf certificates for incoming `*.colima.localhost` SNI hostnames.
pub fn build_tls_acceptor(ca: LocalCaMaterial) -> Result<tokio_rustls::TlsAcceptor, String> {
    let resolver = Arc::new(ColimaSniCertResolver::new(ca)?);
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());

    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS protocol configuration failed: {e}"))?
        .with_no_client_auth()
        .with_cert_resolver(resolver);
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(config)))
}

struct ColimaSniCertResolver {
    ca: LocalCaMaterial,
    fallback: Arc<CertifiedKey>,
    cache: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl std::fmt::Debug for ColimaSniCertResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ColimaSniCertResolver")
            .field("ca", &self.ca)
            .finish_non_exhaustive()
    }
}

impl ColimaSniCertResolver {
    fn new(ca: LocalCaMaterial) -> Result<Self, String> {
        let fallback = build_certified_key(&ca, PERMITTED_APEX)?;
        Ok(Self {
            ca,
            fallback,
            cache: Mutex::new(HashMap::new()),
        })
    }
}

impl ResolvesServerCert for ColimaSniCertResolver {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let Some(sni) = client_hello.server_name() else {
            return Some(self.fallback.clone());
        };
        let Ok(validated) = validate_colima_hostname(sni) else {
            return None;
        };
        if let Ok(guard) = self.cache.lock() {
            if let Some(cached) = guard.get(&validated) {
                return Some(cached.clone());
            }
        }
        let Ok(ck) = build_certified_key(&self.ca, &validated) else {
            return None;
        };
        if let Ok(mut guard) = self.cache.lock() {
            guard.insert(validated, ck.clone());
        }
        Some(ck)
    }
}

fn build_certified_key(ca: &LocalCaMaterial, hostname: &str) -> Result<Arc<CertifiedKey>, String> {
    let leaf = mint_leaf_cert(ca, hostname)?;
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf.key_pkcs8_der));
    let signing_key = rustls::crypto::ring::sign::any_ecdsa_type(&key_der)
        .map_err(|e| format!("Failed to load leaf signing key: {e}"))?;
    let chain = vec![
        CertificateDer::from(leaf.cert_der),
        CertificateDer::from(ca.cert_der.clone()),
    ];
    Ok(Arc::new(CertifiedKey::new(chain, signing_key)))
}

// ---------------------------------------------------------------------------
// Root CA X.509 v3 DER assembly
// ---------------------------------------------------------------------------

fn build_root_ca_cert_der(
    ca_key: &EcdsaKeyPair,
    subject_key_id: &[u8; 20],
) -> Result<Vec<u8>, String> {
    let dn = encode_cn_dn(CA_COMMON_NAME);
    let now = Utc::now();
    let not_before = now - Duration::minutes(5);
    let not_after = now + Duration::days(CA_VALIDITY_DAYS);
    let sig_alg = sig_alg_ecdsa_sha256();
    let spki = encode_ec_p256_spki(ca_key.public_key().as_ref());

    // 1. BasicConstraints (critical = TRUE): SEQUENCE { BOOLEAN TRUE, INTEGER 0 }
    let mut bc_inner = Vec::new();
    bc_inner.extend_from_slice(&der_boolean(true));
    bc_inner.extend_from_slice(&der_integer_unsigned(&[0]));
    let ext_bc = encode_extension(OID_BASIC_CONSTRAINTS, true, &der_sequence(&bc_inner));

    // 2. KeyUsage (critical = TRUE): keyCertSign (bit 5) | cRLSign (bit 6) => 0x06, unused = 1
    let ext_ku = encode_extension(OID_KEY_USAGE, true, &der_bit_string(1, &[0x06]));

    // 3. NameConstraints (OID 2.5.29.30, critical = TRUE)
    let mut permitted = Vec::new();
    permitted.extend_from_slice(&der_sequence(&der_tlv(0x82, PERMITTED_SUFFIX.as_bytes())));
    permitted.extend_from_slice(&der_sequence(&der_tlv(0x82, PERMITTED_APEX.as_bytes())));

    let mut excluded = Vec::new();
    // IPv4 0.0.0.0/0 (4 bytes addr + 4 bytes mask)
    excluded.extend_from_slice(&der_sequence(&der_tlv(0x87, &[0u8; 8])));
    // IPv6 ::/0 (16 bytes addr + 16 bytes mask)
    excluded.extend_from_slice(&der_sequence(&der_tlv(0x87, &[0u8; 32])));

    let mut nc_inner = Vec::new();
    nc_inner.extend_from_slice(&der_tlv(0xA0, &permitted));
    nc_inner.extend_from_slice(&der_tlv(0xA1, &excluded));
    let ext_nc = encode_extension(OID_NAME_CONSTRAINTS, true, &der_sequence(&nc_inner));

    // 4. SubjectKeyIdentifier (non-critical): OCTET STRING (20 bytes)
    let ext_ski = encode_extension(
        OID_SUBJECT_KEY_IDENTIFIER,
        false,
        &der_octet_string(subject_key_id),
    );

    let mut exts = Vec::new();
    exts.extend_from_slice(&ext_bc);
    exts.extend_from_slice(&ext_ku);
    exts.extend_from_slice(&ext_nc);
    exts.extend_from_slice(&ext_ski);

    build_signed_x509_v3(
        ca_key,
        &sig_alg,
        &dn,
        not_before,
        not_after,
        &dn,
        &spki,
        &exts,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_signed_x509_v3(
    signer: &EcdsaKeyPair,
    sig_alg: &[u8],
    issuer_dn: &[u8],
    not_before: chrono::DateTime<Utc>,
    not_after: chrono::DateTime<Utc>,
    subject_dn: &[u8],
    spki: &[u8],
    extensions_concat: &[u8],
) -> Result<Vec<u8>, String> {
    let mut serial: [u8; 16] = rand::random();
    // Clear sign bit and ensure positive non-zero 128-bit integer.
    serial[0] = (serial[0] & 0x7F) | 0x01;

    let mut tbs_inner = Vec::new();
    // [0] EXPLICIT Version (v3 = 2)
    tbs_inner.extend_from_slice(&der_tlv(0xA0, &der_integer_unsigned(&[2])));
    // serialNumber
    tbs_inner.extend_from_slice(&der_integer_unsigned(&serial));
    // signature AlgorithmIdentifier
    tbs_inner.extend_from_slice(sig_alg);
    // issuer Name
    tbs_inner.extend_from_slice(issuer_dn);
    // validity Validity
    let mut validity = Vec::new();
    validity.extend_from_slice(&der_x509_time(not_before));
    validity.extend_from_slice(&der_x509_time(not_after));
    tbs_inner.extend_from_slice(&der_sequence(&validity));
    // subject Name
    tbs_inner.extend_from_slice(subject_dn);
    // subjectPublicKeyInfo
    tbs_inner.extend_from_slice(spki);
    // [3] EXPLICIT Extensions (SEQUENCE OF Extension)
    tbs_inner.extend_from_slice(&der_tlv(0xA3, &der_sequence(extensions_concat)));

    let tbs = der_sequence(&tbs_inner);

    let rng = SystemRandom::new();
    let signature = signer
        .sign(&rng, &tbs)
        .map_err(|_| "ECDSA signing failed".to_string())?;

    let mut cert_inner = Vec::with_capacity(tbs.len() + sig_alg.len() + signature.as_ref().len() + 16);
    cert_inner.extend_from_slice(&tbs);
    cert_inner.extend_from_slice(sig_alg);
    cert_inner.extend_from_slice(&der_bit_string(0, signature.as_ref()));

    Ok(der_sequence(&cert_inner))
}

fn sig_alg_ecdsa_sha256() -> Vec<u8> {
    der_sequence(&der_oid(OID_ECDSA_WITH_SHA256))
}

fn encode_ec_p256_spki(uncompressed_point: &[u8]) -> Vec<u8> {
    let mut alg = Vec::new();
    alg.extend_from_slice(&der_oid(OID_EC_PUBLIC_KEY));
    alg.extend_from_slice(&der_oid(OID_PRIME256V1));

    let mut spki = Vec::new();
    spki.extend_from_slice(&der_sequence(&alg));
    spki.extend_from_slice(&der_bit_string(0, uncompressed_point));
    der_sequence(&spki)
}

fn encode_cn_dn(cn: &str) -> Vec<u8> {
    let mut atv = Vec::new();
    atv.extend_from_slice(&der_oid(OID_COMMON_NAME));
    atv.extend_from_slice(&der_utf8_string(cn));
    let rdn = der_set(&der_sequence(&atv));
    der_sequence(&rdn)
}

fn encode_extension(oid: &[u8], critical: bool, value: &[u8]) -> Vec<u8> {
    let mut inner = Vec::new();
    inner.extend_from_slice(&der_oid(oid));
    if critical {
        inner.extend_from_slice(&der_boolean(true));
    }
    inner.extend_from_slice(&der_octet_string(value));
    der_sequence(&inner)
}

fn compute_ski_20(pubkey_bytes: &[u8]) -> [u8; 20] {
    let mut hasher = Sha256::new();
    hasher.update(pubkey_bytes);
    let digest = hasher.finalize();
    let mut out = [0u8; 20];
    out.copy_from_slice(&digest[..20]);
    out
}

fn sha256_colon_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

// ---------------------------------------------------------------------------
// Minimal pure-Rust ASN.1 DER & PEM primitives
// ---------------------------------------------------------------------------

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + content.len());
    out.push(tag);
    let len = content.len();
    if len < 128 {
        out.push(len as u8);
    } else {
        let be = len.to_be_bytes();
        let first_nz = be.iter().position(|&b| b != 0).unwrap_or(be.len() - 1);
        let num_bytes = be.len() - first_nz;
        out.push(0x80 | (num_bytes as u8));
        out.extend_from_slice(&be[first_nz..]);
    }
    out.extend_from_slice(content);
    out
}

fn der_sequence(content: &[u8]) -> Vec<u8> {
    der_tlv(0x30, content)
}

fn der_set(content: &[u8]) -> Vec<u8> {
    der_tlv(0x31, content)
}

fn der_octet_string(content: &[u8]) -> Vec<u8> {
    der_tlv(0x04, content)
}

fn der_oid(content: &[u8]) -> Vec<u8> {
    der_tlv(0x06, content)
}

fn der_utf8_string(s: &str) -> Vec<u8> {
    der_tlv(0x0C, s.as_bytes())
}

fn der_boolean(v: bool) -> Vec<u8> {
    der_tlv(0x01, &[if v { 0xFF } else { 0x00 }])
}

fn der_integer_unsigned(bytes: &[u8]) -> Vec<u8> {
    let trimmed = match bytes.iter().position(|&b| b != 0) {
        Some(idx) => &bytes[idx..],
        None => &[0u8],
    };
    if trimmed[0] & 0x80 != 0 {
        let mut buf = Vec::with_capacity(1 + trimmed.len());
        buf.push(0x00);
        buf.extend_from_slice(trimmed);
        der_tlv(0x02, &buf)
    } else {
        der_tlv(0x02, trimmed)
    }
}

fn der_bit_string(unused_bits: u8, bytes: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(1 + bytes.len());
    buf.push(unused_bits);
    buf.extend_from_slice(bytes);
    der_tlv(0x03, &buf)
}

fn der_x509_time(dt: chrono::DateTime<Utc>) -> Vec<u8> {
    let year = dt.year();
    if (1950..=2049).contains(&year) {
        let s = format!(
            "{:02}{:02}{:02}{:02}{:02}{:02}Z",
            year % 100,
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        );
        der_tlv(0x17, s.as_bytes())
    } else {
        let s = format!(
            "{:04}{:02}{:02}{:02}{:02}{:02}Z",
            year,
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        );
        der_tlv(0x18, s.as_bytes())
    }
}

const B64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode_pem(label: &str, der: &[u8]) -> String {
    let b64 = base64_encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

fn decode_pem(pem: &str, expected_label: &str) -> Result<Vec<u8>, String> {
    let begin = format!("-----BEGIN {expected_label}-----");
    let end = format!("-----END {expected_label}-----");
    let start_idx = pem
        .find(&begin)
        .ok_or_else(|| format!("Missing PEM header '{begin}'"))?
        + begin.len();
    let rest = &pem[start_idx..];
    let end_idx = rest
        .find(&end)
        .ok_or_else(|| format!("Missing PEM footer '{end}'"))?;
    let body: String = rest[..end_idx]
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    base64_decode(&body)
}

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64_ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_ALPHABET[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_ALPHABET[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return Err("Invalid base64 PEM length".to_string());
    }
    let decode_char = |c: u8| -> Result<u8, String> {
        match c {
            b'A'..=b'Z' => Ok(c - b'A'),
            b'a'..=b'z' => Ok(c - b'a' + 26),
            b'0'..=b'9' => Ok(c - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("Invalid base64 character in PEM".to_string()),
        }
    };

    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let (chunks, _) = bytes.as_chunks::<4>();
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_last = (idx + 1) * 4 == bytes.len();
        let a = decode_char(chunk[0])?;
        let b = decode_char(chunk[1])?;
        let c_pad = chunk[2] == b'=';
        let d_pad = chunk[3] == b'=';
        if (c_pad || d_pad) && !is_last {
            return Err("Unexpected base64 padding before end".to_string());
        }
        if c_pad && !d_pad {
            return Err("Malformed base64 padding".to_string());
        }
        let c = if c_pad { 0 } else { decode_char(chunk[2])? };
        let d = if d_pad { 0 } else { decode_char(chunk[3])? };
        let n = (u32::from(a) << 18) | (u32::from(b) << 12) | (u32::from(c) << 6) | u32::from(d);
        out.push(((n >> 16) & 0xFF) as u8);
        if !c_pad {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !d_pad {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{ServerName, UnixTime};
    use std::time::Duration as StdDuration;

    fn fresh_temp_ca_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cui-local-tls-{tag}-{}-{}",
            std::process::id(),
            path_util::random_hex_u64()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    struct CleanupDir(PathBuf);
    impl Drop for CleanupDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn verify_cert_against_ca(ca_der: &[u8], leaf_der: &[u8], target: &str) -> Result<(), webpki::Error> {
        let ca_cert = CertificateDer::from(ca_der);
        let anchor = webpki::anchor_from_trusted_cert(&ca_cert)?;
        let anchors = [anchor];
        let leaf_cert = CertificateDer::from(leaf_der);
        let ee = webpki::EndEntityCert::try_from(&leaf_cert)?;
        let now_secs = Utc::now().timestamp().max(0) as u64;
        let now = UnixTime::since_unix_epoch(StdDuration::from_secs(now_secs));

        ee.verify_for_usage(
            webpki::ALL_VERIFICATION_ALGS,
            &anchors,
            &[],
            now,
            webpki::KeyUsage::server_auth(),
            None,
            None,
        )?;
        let server_name = ServerName::try_from(target).expect("valid ServerName for test target");
        ee.verify_is_valid_for_subject_name(&server_name)?;
        Ok(())
    }

    #[test]
    fn webpki_verifies_valid_colima_localhost_leaf_cert() {
        let dir = fresh_temp_ca_dir("valid");
        let _cleanup = CleanupDir(dir.clone());
        let ca = init_or_load_ca_at(&dir).expect("init CA");
        let leaf = mint_leaf_cert(&ca, "api.colima.localhost").expect("mint leaf");

        verify_cert_against_ca(&ca.cert_der, &leaf.cert_der, "api.colima.localhost")
            .expect("api.colima.localhost leaf cert must verify against constrained CA");
    }

    #[test]
    fn webpki_rejects_forged_external_domain_with_name_constraint_violation() {
        let dir = fresh_temp_ca_dir("forged-dns");
        let _cleanup = CleanupDir(dir.clone());
        let ca = init_or_load_ca_at(&dir).expect("init CA");

        let forged = mint_leaf_cert_inner(&ca, "github.com", SanKind::Dns("github.com"))
            .expect("forge leaf");

        let err = verify_cert_against_ca(&ca.cert_der, &forged.cert_der, "github.com")
            .expect_err("forged github.com cert signed by constrained CA must be rejected");
        assert_eq!(err, webpki::Error::NameConstraintViolation);
    }

    #[test]
    fn webpki_rejects_forged_ip_san_with_name_constraint_violation() {
        let dir = fresh_temp_ca_dir("forged-ip");
        let _cleanup = CleanupDir(dir.clone());
        let ca = init_or_load_ca_at(&dir).expect("init CA");

        for (label, octets) in [
            ("127.0.0.1", [127u8, 0, 0, 1]),
            ("1.1.1.1", [1u8, 1, 1, 1]),
        ] {
            let forged = mint_leaf_cert_inner(&ca, label, SanKind::Ip(&octets))
                .expect("forge IP leaf");
            let err = verify_cert_against_ca(&ca.cert_der, &forged.cert_der, label)
                .expect_err("forged IP cert signed by constrained CA must be rejected");
            assert_eq!(err, webpki::Error::NameConstraintViolation);
        }
    }

    #[test]
    #[cfg(unix)]
    fn ca_private_key_has_0600_mode_and_tests_never_touch_live_home() {
        use std::os::unix::fs::PermissionsExt;

        let dir = fresh_temp_ca_dir("perms");
        let _cleanup = CleanupDir(dir.clone());
        let ca = init_or_load_ca_at(&dir).expect("init CA");

        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let key_mode = std::fs::metadata(dir.join("ca.key.pem"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let crt_mode = std::fs::metadata(&ca.cert_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(key_mode, 0o600);
        assert_eq!(crt_mode, 0o600);

        let test_ca_dir = local_ca_dir();
        assert!(
            test_ca_dir.starts_with(std::env::temp_dir()),
            "local_ca_dir() under test must resolve inside temp_dir, got: {}",
            test_ca_dir.display()
        );
        if let Ok(home) = std::env::var("HOME") {
            let live_ca = PathBuf::from(home).join(".colima-ui").join("local-ca");
            assert_ne!(test_ca_dir, live_ca);
        }
    }

    #[test]
    fn mint_leaf_cert_rejects_non_colima_and_malformed_hostnames() {
        let dir = fresh_temp_ca_dir("validate");
        let _cleanup = CleanupDir(dir.clone());
        let ca = init_or_load_ca_at(&dir).expect("init CA");

        for valid in [
            "colima.localhost",
            "api.colima.localhost",
            "web.myapp.colima.localhost",
            "*.colima.localhost",
        ] {
            assert!(
                mint_leaf_cert(&ca, valid).is_ok(),
                "expected '{valid}' to be accepted"
            );
        }

        for invalid in [
            "",
            "github.com",
            "evilcolima.localhost",
            "127.0.0.1",
            "1.1.1.1",
            "::1",
            "bad..colima.localhost",
            ".colima.localhost",
            "api.colima.localhost\n",
            "foo.*.colima.localhost",
            "a*.colima.localhost",
            "-bad.colima.localhost",
        ] {
            assert!(
                mint_leaf_cert(&ca, invalid).is_err(),
                "expected '{invalid}' to be rejected"
            );
        }
    }

    #[test]
    fn reloading_ca_from_disk_preserves_fingerprint_and_trust_chain() {
        let dir = fresh_temp_ca_dir("reload");
        let _cleanup = CleanupDir(dir.clone());
        let ca1 = init_or_load_ca_at(&dir).expect("first init");
        let ca2 = init_or_load_ca_at(&dir).expect("reload");
        assert_eq!(ca1.fingerprint_sha256, ca2.fingerprint_sha256);
        assert_eq!(ca1.cert_der, ca2.cert_der);

        let leaf = mint_leaf_cert(&ca2, "db.stack.colima.localhost").expect("mint from reloaded CA");
        verify_cert_against_ca(&ca1.cert_der, &leaf.cert_der, "db.stack.colima.localhost")
            .expect("leaf signed by reloaded CA verifies against original CA");
    }
}
