//! Merged TLS root certificate store: OS Keychain + Mozilla WebPKI + optional env PEM.
//!
//! Combines three root-of-trust sources into a single `rustls::RootCertStore`:
//! 1. OS native certificates via `rustls_native_certs::load_native_certs()` (which on
//!    macOS queries `security-framework` and honors "Never Trust" user/admin settings).
//! 2. Compiled-in Mozilla WebPKI roots (`webpki_roots::TLS_SERVER_ROOTS`) so public
//!    HTTPS continues to work reliably in minimal containers or environments with
//!    incomplete system stores.
//! 3. Optional user-configured PEM bundle via `SSL_CERT_FILE` or `REQUESTS_CA_BUNDLE`
//!    (validated to be a regular file <= 4 MiB containing valid X.509 certificates).
//!
//! Certificate and hostname verification are always strictly enforced.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use rustls_pki_types::pem::PemObject;
use rustls_pki_types::CertificateDer;
use serde::{Deserialize, Serialize};

/// Maximum permitted size for a custom CA PEM bundle (4 MiB).
pub const MAX_CUSTOM_CA_BYTES: u64 = 4 * 1024 * 1024;

/// Summary of root certificates loaded into the merged TLS trust store.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TlsTrustSummary {
    pub os_roots_loaded: usize,
    pub mozilla_roots_loaded: usize,
    pub custom_env_roots_loaded: usize,
    pub total_roots: usize,
    pub os_errors: Vec<String>,
    pub custom_ca_env_var: Option<String>,
}

fn detect_custom_ca_from<F>(get_var: F) -> (Option<String>, Option<PathBuf>)
where
    F: Fn(&str) -> Option<OsString>,
{
    for var in ["SSL_CERT_FILE", "REQUESTS_CA_BUNDLE"] {
        if let Some(val) = get_var(var) {
            if !val.is_empty() && !val.to_string_lossy().trim().is_empty() {
                return (Some(var.to_string()), Some(PathBuf::from(val)));
            }
        }
    }
    (None, None)
}

fn detect_custom_ca_env() -> (Option<String>, Option<PathBuf>) {
    detect_custom_ca_from(|name| std::env::var_os(name))
}

fn parse_pem_certs_into_store(
    bytes: &[u8],
    path: &Path,
    root_store: &mut rustls::RootCertStore,
    errors: &mut Vec<String>,
) -> usize {
    let mut loaded = 0usize;
    let mut saw_any_section = false;

    for item in CertificateDer::pem_slice_iter(bytes) {
        saw_any_section = true;
        match item {
            Ok(cert) => match root_store.add(cert.into_owned()) {
                Ok(()) => loaded += 1,
                Err(e) => errors.push(format!(
                    "Custom CA certificate in '{}' rejected: {e}",
                    path.display()
                )),
            },
            Err(e) => errors.push(format!(
                "Invalid PEM section in custom CA bundle '{}': {e:?}",
                path.display()
            )),
        }
    }

    if !saw_any_section {
        if let Err(e) = CertificateDer::from_pem_slice(bytes) {
            errors.push(format!(
                "No valid PEM certificates found in custom CA bundle '{}': {e:?}",
                path.display()
            ));
        }
    }

    loaded
}

fn load_custom_pem_certs(
    path: &Path,
    root_store: &mut rustls::RootCertStore,
    errors: &mut Vec<String>,
) -> usize {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            errors.push(format!(
                "Custom CA bundle '{}' unavailable: {e}",
                path.display()
            ));
            return 0;
        }
    };

    if !meta.is_file() {
        errors.push(format!(
            "Custom CA bundle '{}' is not a regular file",
            path.display()
        ));
        return 0;
    }

    if meta.len() > MAX_CUSTOM_CA_BYTES {
        errors.push(format!(
            "Custom CA bundle '{}' exceeds {} byte limit ({} bytes)",
            path.display(),
            MAX_CUSTOM_CA_BYTES,
            meta.len()
        ));
        return 0;
    }

    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            errors.push(format!(
                "Failed to open custom CA bundle '{}': {e}",
                path.display()
            ));
            return 0;
        }
    };

    if let Ok(opened_meta) = file.metadata() {
        if !opened_meta.is_file() {
            errors.push(format!(
                "Custom CA bundle '{}' is not a regular file",
                path.display()
            ));
            return 0;
        }
        if opened_meta.len() > MAX_CUSTOM_CA_BYTES {
            errors.push(format!(
                "Custom CA bundle '{}' exceeds {} byte limit ({} bytes)",
                path.display(),
                MAX_CUSTOM_CA_BYTES,
                opened_meta.len()
            ));
            return 0;
        }
    }

    let mut bytes = Vec::with_capacity(meta.len().min(MAX_CUSTOM_CA_BYTES) as usize);
    if let Err(e) = file.take(MAX_CUSTOM_CA_BYTES + 1).read_to_end(&mut bytes) {
        errors.push(format!(
            "Failed to read custom CA bundle '{}': {e}",
            path.display()
        ));
        return 0;
    }

    if bytes.len() as u64 > MAX_CUSTOM_CA_BYTES {
        errors.push(format!(
            "Custom CA bundle '{}' exceeds {} byte limit while reading",
            path.display(),
            MAX_CUSTOM_CA_BYTES
        ));
        return 0;
    }

    parse_pem_certs_into_store(&bytes, path, root_store, errors)
}

#[cfg(target_os = "macos")]
fn load_macos_keychain_certs() -> (Vec<CertificateDer<'static>>, Vec<String>) {
    use std::collections::HashMap;

    use security_framework::trust_settings::{Domain, TrustSettings, TrustSettingsForCertificate};

    let mut certs = Vec::new();
    let mut errors = Vec::new();
    let mut all_certs: HashMap<Vec<u8>, TrustSettingsForCertificate> = HashMap::new();

    // Per-user Trust Settings override Admin, which override System.
    for domain in [Domain::User, Domain::Admin, Domain::System] {
        let ts = TrustSettings::new(domain);
        let iter = match ts.iter() {
            Ok(iter) => iter,
            Err(err) => {
                let label = match domain {
                    Domain::User => "user",
                    Domain::Admin => "admin",
                    Domain::System => "system",
                };
                errors.push(format!("failed to load {label} trust settings: {err}"));
                continue;
            }
        };

        for cert in iter {
            let der = cert.to_der();
            // Empty Trust Settings array in Apple Security.framework means "always trust as root".
            let trusted = match ts.tls_trust_settings_for_certificate(&cert) {
                Ok(trusted) => trusted.unwrap_or(TrustSettingsForCertificate::TrustRoot),
                Err(err) => {
                    errors.push(format!("certificate trust lookup failed: {err}"));
                    continue;
                }
            };
            // First domain wins (User -> Admin -> System), preserving explicit Deny overrides.
            all_certs.entry(der).or_insert(trusted);
        }
    }

    for (der, trusted) in all_certs {
        if matches!(
            trusted,
            TrustSettingsForCertificate::TrustRoot | TrustSettingsForCertificate::TrustAsRoot
        ) {
            certs.push(CertificateDer::from(der));
        }
    }

    (certs, errors)
}

fn load_merged_root_store_with_native_loader<F>(
    custom_ca_path: Option<&Path>,
    custom_ca_env_var: Option<String>,
    load_native: F,
) -> (rustls::RootCertStore, TlsTrustSummary)
where
    F: FnOnce() -> rustls_native_certs::CertificateResult,
{
    let mut root_store = rustls::RootCertStore::empty();
    let mut os_errors = Vec::new();

    let custom_path_str = custom_ca_path.map(|p| p.to_string_lossy().into_owned());
    // 1. OS native certificate store (honors macOS Keychain "Never Trust").
    let native = load_native();
    for err in native.errors {
        let msg = err.to_string();
        if let Some(ref cp) = custom_path_str {
            if !cp.is_empty() && msg.contains(cp.as_str()) {
                continue;
            }
        }
        os_errors.push(msg);
    }
    let (os_roots_loaded, _os_ignored) = root_store.add_parsable_certificates(native.certs);

    // When SSL_CERT_FILE / SSL_CERT_DIR is set to a missing path, `rustls_native_certs`
    // short-circuits OS Keychain discovery and yields 0 roots. On macOS, fall back directly
    // to Security.framework trust settings without mutating process environment variables.
    #[cfg(target_os = "macos")]
    let os_roots_loaded = if os_roots_loaded == 0 {
        let (macos_certs, macos_errs) = load_macos_keychain_certs();
        os_errors.extend(macos_errs);
        let (loaded, _ignored) = root_store.add_parsable_certificates(macos_certs);
        loaded
    } else {
        os_roots_loaded
    };

    // 2. Compiled-in Mozilla WebPKI root anchors.
    let mozilla_roots_loaded = webpki_roots::TLS_SERVER_ROOTS.len();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    // 3. Optional custom CA bundle (SSL_CERT_FILE / REQUESTS_CA_BUNDLE or explicit path).
    let custom_env_roots_loaded = match custom_ca_path {
        Some(path) => load_custom_pem_certs(path, &mut root_store, &mut os_errors),
        None => 0,
    };

    let summary = TlsTrustSummary {
        os_roots_loaded,
        mozilla_roots_loaded,
        custom_env_roots_loaded,
        total_roots: root_store.len(),
        os_errors,
        custom_ca_env_var,
    };

    (root_store, summary)
}

fn load_merged_root_store_inner(
    custom_ca_path: Option<&Path>,
    custom_ca_env_var: Option<String>,
) -> (rustls::RootCertStore, TlsTrustSummary) {
    load_merged_root_store_with_native_loader(
        custom_ca_path,
        custom_ca_env_var,
        rustls_native_certs::load_native_certs,
    )
}

/// Load the merged root certificate store using OS native certs, Mozilla WebPKI
/// roots, and optional `SSL_CERT_FILE` / `REQUESTS_CA_BUNDLE` PEM bundle.
pub fn load_merged_root_store() -> (rustls::RootCertStore, TlsTrustSummary) {
    let (env_var, env_path) = detect_custom_ca_env();
    load_merged_root_store_inner(env_path.as_deref(), env_var)
}

/// Load the merged root certificate store with an explicit optional PEM bundle
/// path instead of reading `SSL_CERT_FILE` / `REQUESTS_CA_BUNDLE` from the env.
pub fn load_merged_root_store_with_env(
    custom_ca_path: Option<&Path>,
) -> (rustls::RootCertStore, TlsTrustSummary) {
    load_merged_root_store_inner(custom_ca_path, None)
}

fn ring_crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    // rustls 0.23.48 deprecated `ring::default_provider()` (preferring aws-lc-rs for PQ),
    // while colima-ui explicitly selects the `ring` backend in Cargo.toml.
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Build a `rustls::ClientConfig` backed by the `ring` crypto provider and the
/// supplied `RootCertStore`.
pub fn build_client_config(
    root_store: rustls::RootCertStore,
) -> Result<Arc<rustls::ClientConfig>, String> {
    let mut config = rustls::ClientConfig::builder_with_provider(ring_crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("Failed to configure TLS protocol versions: {e}"))?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// Return the process-cached `rustls::ClientConfig` built from the merged root store.
pub fn cached_client_config() -> Arc<rustls::ClientConfig> {
    static TLS_CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    TLS_CONFIG
        .get_or_init(|| {
            let (root_store, _) = load_merged_root_store();
            build_client_config(root_store)
                .expect("ring CryptoProvider supports default TLS protocol versions")
        })
        .clone()
}

/// Configure a `reqwest::ClientBuilder` with an explicit `rustls::ClientConfig`.
pub fn client_builder_with_config(config: &rustls::ClientConfig) -> reqwest::ClientBuilder {
    reqwest::Client::builder().tls_backend_preconfigured(config.clone())
}

/// Return a `reqwest::ClientBuilder` preconfigured with the cached merged TLS root store.
pub fn client_builder() -> reqwest::ClientBuilder {
    let config = cached_client_config();
    client_builder_with_config(&config)
}

/// Inspect the merged TLS trust store summary synchronously.
pub fn tls_trust_status_sync() -> TlsTrustSummary {
    load_merged_root_store().1
}

/// Inspect the merged OS + Mozilla + custom env TLS trust store status.
#[tauri::command]
pub async fn get_tls_trust_status() -> Result<TlsTrustSummary, String> {
    tokio::task::spawn_blocking(tls_trust_status_sync)
        .await
        .map_err(|e| format!("Failed to inspect TLS trust store: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Write;
    use std::time::Duration;

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cui-tls-roots-{}-{}-{}",
            label,
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn merged_store_includes_more_than_100_mozilla_roots() {
        let (store, summary) = load_merged_root_store_with_env(None);
        assert!(
            summary.mozilla_roots_loaded > 100,
            "expected > 100 Mozilla roots, got {}",
            summary.mozilla_roots_loaded
        );
        assert_eq!(summary.custom_env_roots_loaded, 0);
        assert!(summary.custom_ca_env_var.is_none());
        assert_eq!(summary.total_roots, store.len());
        assert!(summary.total_roots >= summary.mozilla_roots_loaded);
        assert_eq!(
            summary.total_roots,
            summary.os_roots_loaded + summary.mozilla_roots_loaded
        );
    }

    #[test]
    fn loads_custom_pem_ca_from_temp_file() {
        let dir = make_temp_dir("custom-ca");
        let ca =
            crate::commands::local_tls::init_or_load_ca_at(&dir).expect("generate test CA PEM");

        let (_base_store, baseline) = load_merged_root_store_with_env(None);
        let (store, summary) = load_merged_root_store_with_env(Some(&ca.cert_path));

        assert_eq!(summary.custom_env_roots_loaded, 1);
        assert_eq!(summary.total_roots, baseline.total_roots + 1);
        assert_eq!(summary.total_roots, store.len());
        assert_eq!(summary.os_errors.len(), baseline.os_errors.len());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_multiple_custom_pem_certs_from_bundle() {
        let dir1 = make_temp_dir("bundle-1");
        let dir2 = make_temp_dir("bundle-2");
        let ca1 = crate::commands::local_tls::init_or_load_ca_at(&dir1).expect("ca1");
        let ca2 = crate::commands::local_tls::init_or_load_ca_at(&dir2).expect("ca2");

        let bundle_path = dir1.join("bundle.pem");
        let combined = format!("{}\n{}\n", ca1.cert_pem, ca2.cert_pem);
        std::fs::write(&bundle_path, combined.as_bytes()).expect("write bundle");

        let (_base_store, baseline) = load_merged_root_store_with_env(None);
        let (_store, summary) = load_merged_root_store_with_env(Some(&bundle_path));

        assert_eq!(summary.custom_env_roots_loaded, 2);
        assert_eq!(summary.total_roots, baseline.total_roots + 2);
        assert_eq!(summary.os_errors.len(), baseline.os_errors.len());

        let _ = std::fs::remove_dir_all(&dir1);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn missing_custom_ca_is_handled_safely() {
        let dir = make_temp_dir("missing");
        let missing = dir.join("does-not-exist.pem");

        let (_base_store, baseline) = load_merged_root_store_with_env(None);
        let (store, summary) = load_merged_root_store_with_env(Some(&missing));

        assert_eq!(summary.custom_env_roots_loaded, 0);
        assert!(summary.mozilla_roots_loaded > 100);
        assert_eq!(summary.total_roots, store.len());
        assert_eq!(summary.total_roots, baseline.total_roots);
        assert!(summary.os_errors.len() > baseline.os_errors.len());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directory_custom_ca_is_rejected_safely() {
        let dir = make_temp_dir("dir-reject");

        let (_base_store, baseline) = load_merged_root_store_with_env(None);
        let (_store, summary) = load_merged_root_store_with_env(Some(&dir));

        assert_eq!(summary.custom_env_roots_loaded, 0);
        assert_eq!(summary.total_roots, baseline.total_roots);
        assert!(summary
            .os_errors
            .iter()
            .any(|e| e.contains("not a regular file")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_custom_ca_is_rejected_safely() {
        let dir = make_temp_dir("oversized");
        let big_file = dir.join("too-big.pem");
        {
            let mut f = std::fs::File::create(&big_file).expect("create oversized file");
            let chunk = vec![b'A'; 64 * 1024];
            let target = (MAX_CUSTOM_CA_BYTES as usize) + 1;
            let mut written = 0usize;
            while written < target {
                let to_write = (target - written).min(chunk.len());
                f.write_all(&chunk[..to_write]).expect("write chunk");
                written += to_write;
            }
        }

        let (_base_store, baseline) = load_merged_root_store_with_env(None);
        let (_store, summary) = load_merged_root_store_with_env(Some(&big_file));

        assert_eq!(summary.custom_env_roots_loaded, 0);
        assert_eq!(summary.total_roots, baseline.total_roots);
        assert!(summary.os_errors.iter().any(|e| e.contains("limit")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_pem_custom_ca_is_rejected_safely() {
        let dir = make_temp_dir("bad-pem");
        let bad_file = dir.join("bad.pem");
        std::fs::write(
            &bad_file,
            b"-----BEGIN CERTIFICATE-----\n!!!not-valid-base64!!!\n-----END CERTIFICATE-----\n",
        )
        .expect("write bad pem");

        let (_base_store, baseline) = load_merged_root_store_with_env(None);
        let (_store, summary) = load_merged_root_store_with_env(Some(&bad_file));

        assert_eq!(summary.custom_env_roots_loaded, 0);
        assert_eq!(summary.total_roots, baseline.total_roots);
        assert!(summary.os_errors.len() > baseline.os_errors.len());

        let empty_file = dir.join("empty.pem");
        std::fs::write(&empty_file, b"not a pem file\n").expect("write non-pem");
        let (_store2, summary2) = load_merged_root_store_with_env(Some(&empty_file));
        assert_eq!(summary2.custom_env_roots_loaded, 0);
        assert!(summary2
            .os_errors
            .iter()
            .any(|e| e.contains("No valid PEM certificates")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn env_var_detection_prefers_ssl_cert_file_over_requests_ca_bundle() {
        let mut vars = HashMap::new();
        vars.insert("REQUESTS_CA_BUNDLE", OsString::from("/tmp/req.pem"));
        let (name, path) = detect_custom_ca_from(|k| vars.get(k).cloned());
        assert_eq!(name.as_deref(), Some("REQUESTS_CA_BUNDLE"));
        assert_eq!(path.as_deref(), Some(Path::new("/tmp/req.pem")));

        vars.insert("SSL_CERT_FILE", OsString::from("/tmp/ssl.pem"));
        let (name, path) = detect_custom_ca_from(|k| vars.get(k).cloned());
        assert_eq!(name.as_deref(), Some("SSL_CERT_FILE"));
        assert_eq!(path.as_deref(), Some(Path::new("/tmp/ssl.pem")));

        vars.insert("SSL_CERT_FILE", OsString::from("   "));
        let (name, path) = detect_custom_ca_from(|k| vars.get(k).cloned());
        assert_eq!(name.as_deref(), Some("REQUESTS_CA_BUNDLE"));
        assert_eq!(path.as_deref(), Some(Path::new("/tmp/req.pem")));
    }

    #[test]
    fn client_builder_builds_and_caches_config() {
        let client = client_builder()
            .timeout(Duration::from_secs(5))
            .build()
            .expect("reqwest client with merged TLS roots must build");
        drop(client);

        let cfg1 = cached_client_config();
        let cfg2 = cached_client_config();
        assert!(Arc::ptr_eq(&cfg1, &cfg2));
        assert_eq!(
            cfg1.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }

    #[tokio::test]
    async fn get_tls_trust_status_serializes_camel_case() {
        let summary = get_tls_trust_status()
            .await
            .expect("get_tls_trust_status must succeed");
        assert!(summary.mozilla_roots_loaded > 100);
        let json = serde_json::to_value(&summary).expect("serialize TlsTrustSummary");
        assert!(json.get("osRootsLoaded").is_some());
        assert!(json.get("mozillaRootsLoaded").is_some());
        assert!(json.get("customEnvRootsLoaded").is_some());
        assert!(json.get("totalRoots").is_some());
        assert!(json.get("osErrors").is_some());
        assert!(json.get("customCaEnvVar").is_some());
    }

    #[tokio::test]
    async fn custom_ca_enables_tls_handshake_while_untrusted_ca_fails() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = make_temp_dir("tls-e2e");
        let ca = crate::commands::local_tls::init_or_load_ca_at(&dir).expect("init test CA");
        let leaf = crate::commands::local_tls::mint_leaf_cert(&ca, "tls-test.colima.localhost")
            .expect("mint leaf");

        let server_cfg = rustls::ServerConfig::builder_with_provider(ring_crypto_provider())
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(leaf.cert_der)],
                rustls_pki_types::PrivateKeyDer::Pkcs8(rustls_pki_types::PrivatePkcs8KeyDer::from(
                    leaf.key_pkcs8_der,
                )),
            )
            .expect("server config");
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");

        let server_task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    if let Ok(mut tls_stream) = acceptor.accept(stream).await {
                        let mut buf = [0u8; 1024];
                        let _ = tls_stream.read(&mut buf).await;
                        let _ = tls_stream
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                            )
                            .await;
                        let _ = tls_stream.shutdown().await;
                    }
                });
            }
        });

        // 1. Baseline store (without custom CA) MUST reject the local CA.
        let (base_store, _) = load_merged_root_store_with_env(None);
        let base_tls = build_client_config(base_store).expect("base config");
        let untrusted_client = client_builder_with_config(&base_tls)
            .no_proxy()
            .resolve("tls-test.colima.localhost", addr)
            .timeout(Duration::from_secs(5))
            .build()
            .expect("untrusted client build");
        let untrusted_res = untrusted_client
            .get(format!(
                "https://tls-test.colima.localhost:{}/",
                addr.port()
            ))
            .send()
            .await;
        assert!(
            untrusted_res.is_err(),
            "baseline trust store must reject untrusted custom CA"
        );

        // 2. Store loaded with custom CA PEM MUST trust the local CA and succeed.
        let (custom_store, summary) = load_merged_root_store_with_env(Some(&ca.cert_path));
        assert_eq!(summary.custom_env_roots_loaded, 1);
        let custom_tls = build_client_config(custom_store).expect("custom config");
        let trusted_client = client_builder_with_config(&custom_tls)
            .no_proxy()
            .resolve("tls-test.colima.localhost", addr)
            .timeout(Duration::from_secs(5))
            .build()
            .expect("trusted client build");
        let resp = trusted_client
            .get(format!(
                "https://tls-test.colima.localhost:{}/",
                addr.port()
            ))
            .send()
            .await
            .expect("request with custom CA must succeed");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        assert_eq!(resp.text().await.expect("body"), "ok");

        server_task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_loads_keychain_os_roots_when_custom_ca_is_missing() {
        let dir = make_temp_dir("macos-fallback");
        let missing = dir.join("missing-ssl-cert-file.pem");

        let (_env_store, env_summary) = load_merged_root_store_with_env(Some(&missing));
        assert!(
            env_summary.os_roots_loaded > 0,
            "expected macOS OS roots > 0 with missing custom CA, got {}",
            env_summary.os_roots_loaded
        );
        assert_eq!(env_summary.custom_env_roots_loaded, 0);

        // Simulate SSL_CERT_FILE pointing to a nonexistent file so rustls_native_certs yields 0
        // OS certs, verifying the Security.framework fallback loads trusted Keychain roots
        // without mutating process environment variables.
        let (fallback_store, fallback_summary) = load_merged_root_store_with_native_loader(
            Some(&missing),
            Some("SSL_CERT_FILE".to_string()),
            || rustls_native_certs::load_certs_from_paths(Some(&missing), None),
        );
        assert!(
            fallback_summary.os_roots_loaded > 0,
            "expected Security.framework fallback to load > 0 OS roots, got {}",
            fallback_summary.os_roots_loaded
        );
        assert_eq!(fallback_summary.custom_env_roots_loaded, 0);
        assert_eq!(fallback_summary.total_roots, fallback_store.len());
        assert_eq!(
            fallback_summary.total_roots,
            fallback_summary.os_roots_loaded + fallback_summary.mozilla_roots_loaded
        );
        assert!(
            !fallback_summary.os_errors.is_empty(),
            "missing custom CA error should still be reported in os_errors"
        );
        assert_eq!(
            fallback_summary.os_errors.len(),
            1,
            "missing custom CA error should appear once without duplicate native loader warnings: {:?}",
            fallback_summary.os_errors
        );

        let (keychain_certs, _errs) = load_macos_keychain_certs();
        assert!(
            !keychain_certs.is_empty(),
            "macOS Keychain must yield trusted root certificates"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
