//! Post-Quantum (`ML-DSA-65`) + Classical (`Ed25519`) W3C Verifiable Credentials v2.0
//! Execution Receipt & SQLite BLAKE3 Hash-Chain Audit Engine (`GAP v1.2.4`).
//!
//! Security & Isolation Guarantees:
//! - Keys (`ed25519.seed`, `mldsa65.seed`, `tenant.salt`) live in `gap_keys/` (`0700` dir,
//!   `0600` files via `write_private_file` + `O_NOFOLLOW`).
//! - Never writes to live `~/.colima-ui/` when `crate::path_util::is_test_environment()` is true
//!   (auto-isolates into `$TMPDIR/cui-test-gap-sec-<pid>`), and supports explicit `new_in_dir(dir)`.
//! - Scrubs every string and JSON payload through `crate::redact::redact` and `gap_sec::vault::Redactor`
//!   before hashing/signing (`SEC-041`), and pseudonymizes human actors (`pseudonymize_actor_id`).
//! - Appends every receipt to an append-only BLAKE3 hash chain in `gap_audit.db` with an
//!   Ed25519-signed `AuditAnchorV2` + 64-leaf epoch Merkle inclusion proof (`AnchorProof`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use gap_core::clock::Timestamp;
use gap_core::error::GapError;
use gap_sec::audit::{
    build_merkle_inclusion, canonical_receipt_args_hash, canonical_receipt_result_hash,
    compute_chain_commitment, decode_lower_hex_32, encode_ed25519_jwk, encode_mldsa65_jwk,
    export_prov_jsonld, is_lower_hex_64, pseudonymize_actor_id, sign_execution_receipt_hybrid,
    to_rfc8785_jcs, verify_execution_receipt_json, verify_execution_receipt_mldsa65_json,
    verify_execution_receipt_pqc_json, ActorPrincipalKind, AnchorProof, ApprovalProofRef,
    AuditAnchorV2, ExecutionReceipt, PqcReceiptVerifyOptions, ProvAuditRecord,
    ReceiptBranchBinding, ReceiptCredentialSubject, ReceiptDecision, ReceiptVerifyOptions,
    TaintSummary, UnsignedExecutionReceipt, EDDSA_JCS_2022_CRYPTOSUITE,
    MLDSA65_JCS_2026_CRYPTOSUITE,
};
use gap_sec::authn::crypto::{
    base64url_encode, blake3_hash, hex_encode, Ed25519SigningKey, Ed25519VerifyingKey,
    MlDsa65SigningKey, MlDsa65VerifyingKey,
};
use gap_sec::authn::json::JsonValue;
use gap_sec::vault::Redactor;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::path_util::{
    app_data_dir, ensure_private_dir, is_test_environment, set_private_file_permissions,
    write_private_file,
};
use crate::redact::redact;

const DEFAULT_ISSUER: &str = "did:web:localhost:colima-ui";
const CHAIN_STORAGE_KEY: &str = "colimaui-gap-audit-v1";
const EPOCH_WINDOW_SIZE: u64 = 64;
const MAX_QUERY_LIMIT: usize = 1000;
const SEED_LEN: usize = 32;

/// Process-local mutex serializing first-time key material creation per directory.
static KEY_INIT_LOCK: Mutex<()> = Mutex::new(());

/// Input payload for signing and persisting a hybrid W3C VC v2.0 execution receipt.
#[derive(Debug, Clone)]
pub struct ReceiptSignInput {
    pub request_id: String,
    pub snapshot_generation: u64,
    pub branch_set_hash: String,
    pub plan_hash: String,
    pub policy_version_hex: String,
    pub policy_version_u64: u64,
    pub decision: ReceiptDecision,
    pub actor_chain: Vec<String>,
    pub approval_proof_ref: Option<ApprovalProofRef>,
    pub branches: Vec<ReceiptBranchBinding>,
    pub operation_name: String,
    pub args_json: serde_json::Value,
    pub result_json: serde_json::Value,
    pub taint_summary: TaintSummary,
}

/// Summary DTO of a persisted hybrid execution receipt returned to API/UI/CLI callers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredReceiptSummary {
    pub id: String,
    pub request_id: String,
    pub operation: String,
    pub decision: String,
    pub audit_seq: u64,
    pub audit_record_hash: String,
    pub created_at: String,
    pub cryptosuites: Vec<String>,
    pub has_anchor: bool,
    pub receipt_json: serde_json::Value,
}

/// Offline verification result for classical, PQC, and Merkle anchor proofs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptVerifyReport {
    pub valid: bool,
    pub classical_valid: bool,
    pub pqc_valid: Option<bool>,
    pub anchor_valid: Option<bool>,
    pub receipt_id: Option<String>,
    pub policy_version_hex: Option<String>,
    pub audit_seq: Option<u64>,
    pub error: Option<String>,
}

/// Gateway public key export bundle containing Ed25519 OKP JWK, ML-DSA-65 AKP JWK, and JWKS.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayPubkeyExport {
    pub issuer: String,
    pub ed25519_key_id: String,
    pub mldsa65_key_id: String,
    pub ed25519_jwk: serde_json::Value,
    pub mldsa65_jwk: serde_json::Value,
    pub jwks: serde_json::Value,
}

/// Persistent hybrid receipt issuer, verifier, and append-only SQLite BLAKE3 audit log.
pub struct GapReceiptStore {
    issuer: String,
    ed25519_key_id: String,
    mldsa65_key_id: String,
    ed25519_sk: Ed25519SigningKey,
    ed25519_vk: Ed25519VerifyingKey,
    mldsa65_sk: MlDsa65SigningKey,
    mldsa65_vk: MlDsa65VerifyingKey,
    tenant_salt: [u8; 32],
    chain_commitment: [u8; 32],
    chain_commitment_hex: String,
    db_path: PathBuf,
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for GapReceiptStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GapReceiptStore")
            .field("issuer", &self.issuer)
            .field("ed25519_key_id", &self.ed25519_key_id)
            .field("mldsa65_key_id", &self.mldsa65_key_id)
            .field("db_path", &self.db_path)
            .finish()
    }
}

impl GapReceiptStore {
    /// Opens or initializes the receipt store in the default app/test data directory.
    ///
    /// Automatically isolates into `$TMPDIR/cui-test-gap-sec-<pid>` when running under tests.
    pub fn new_default() -> Result<Self, String> {
        let base_dir = default_base_dir();
        Self::new_in_dir(&base_dir)
    }

    /// Opens or initializes the receipt store inside `dir` (keys in `dir/gap_keys`, DB in `dir/gap_audit.db`).
    pub fn new_in_dir(dir: &Path) -> Result<Self, String> {
        ensure_private_dir(dir)
            .map_err(|e| format!("failed to prepare GAP receipt directory: {e}"))?;

        let keys_dir = gap_keys_dir(dir);
        ensure_private_dir(&keys_dir)
            .map_err(|e| format!("failed to prepare GAP keys directory: {e}"))?;

        let KeyMaterial {
            mut ed_seed,
            mut pqc_seed,
            tenant_salt,
        } = load_or_create_key_material(&keys_dir)?;

        let ed25519_sk = Ed25519SigningKey::from_seed(ed_seed).map_err(gap_err);
        scrub_bytes(&mut ed_seed);
        let ed25519_sk = ed25519_sk?;
        let ed25519_vk = ed25519_sk.verifying_key().map_err(gap_err)?;

        let mldsa65_sk = MlDsa65SigningKey::from_seed(&pqc_seed);
        scrub_bytes(&mut pqc_seed);
        let mldsa65_vk = mldsa65_sk.verifying_key();

        let ed25519_key_id = format!(
            "colimaui-ed25519-{}",
            &hex_encode(&blake3_hash(ed25519_vk.as_bytes()))[..12]
        );
        let mldsa65_key_id = format!(
            "colimaui-mldsa65-{}",
            &hex_encode(&blake3_hash(mldsa65_vk.as_bytes()))[..12]
        );

        let chain_commitment = compute_chain_commitment(&tenant_salt, CHAIN_STORAGE_KEY);
        let chain_commitment_hex = hex_encode(&chain_commitment);

        let db_path = dir.join("gap_audit.db");
        let conn = open_audit_db(&db_path)?;

        Ok(Self {
            issuer: DEFAULT_ISSUER.to_owned(),
            ed25519_key_id,
            mldsa65_key_id,
            ed25519_sk,
            ed25519_vk,
            mldsa65_sk,
            mldsa65_vk,
            tenant_salt,
            chain_commitment,
            chain_commitment_hex,
            db_path,
            conn: Mutex::new(conn),
        })
    }

    /// Returns the W3C VC v2.0 issuer DID (`did:web:localhost:colima-ui`).
    #[must_use]
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// Returns the deterministic Ed25519 key identifier.
    #[must_use]
    pub fn ed25519_key_id(&self) -> &str {
        &self.ed25519_key_id
    }

    /// Returns the deterministic FIPS 204 ML-DSA-65 key identifier.
    #[must_use]
    pub fn mldsa65_key_id(&self) -> &str {
        &self.mldsa65_key_id
    }

    /// Returns a copy of the gateway's Ed25519 verifying key for `gap-approval-v2` verification (`CUA-006`).
    #[must_use]
    pub fn ed25519_verifying_key(&self) -> Ed25519VerifyingKey {
        self.ed25519_vk.clone()
    }

    /// Returns the number of persisted audit records in `gap_audit_log`.
    #[must_use]
    pub fn receipt_count(&self) -> u64 {
        let Ok(conn) = self.conn.lock() else {
            return 0;
        };
        conn.query_row("SELECT COUNT(*) FROM gap_audit_log", [], |row| {
            row.get::<_, i64>(0)
        })
        .ok()
        .and_then(|cnt| u64::try_from(cnt).ok())
        .unwrap_or(0)
    }

    /// Redacts inputs, appends a BLAKE3 hash-chained record, computes an epoch Merkle anchor,
    /// and signs a hybrid (`eddsa-jcs-2022` + `mldsa65-jcs-2026`) W3C VC v2.0 execution receipt.
    pub fn issue_hybrid_receipt(
        &self,
        input: ReceiptSignInput,
    ) -> Result<StoredReceiptSummary, String> {
        let clean_request_id = redact_for_receipt_str(&input.request_id);
        if clean_request_id.trim().is_empty() {
            return Err("request_id must be non-empty".to_owned());
        }
        let clean_operation = redact_for_receipt_str(&input.operation_name);
        if clean_operation.trim().is_empty() {
            return Err("operation_name must be non-empty".to_owned());
        }

        let clean_args = redact_json_value(&input.args_json);
        let clean_result = redact_json_value(&input.result_json);
        let args_jval = serde_to_gap_json(&clean_args);
        let result_jval = serde_to_gap_json(&clean_result);

        let args_hash_bytes =
            canonical_receipt_args_hash(&clean_operation, &args_jval).map_err(gap_err)?;
        let args_hash = hex_encode(&args_hash_bytes);

        let result_hash_bytes =
            canonical_receipt_result_hash(&result_jval, None).map_err(gap_err)?;
        let result_hash = hex_encode(&result_hash_bytes);
        let entity_hash = result_hash.clone();

        let actor_chain = sanitize_actor_chain(&input.actor_chain, &self.tenant_salt);
        let approval_proof_ref = input
            .approval_proof_ref
            .map(|appr| sanitize_approval_proof_ref(appr, &self.tenant_salt));

        let branches =
            sanitize_branch_bindings(input.branches, &clean_operation, &input.branch_set_hash);

        let now_ts = Timestamp::try_from(SystemTime::now()).unwrap_or(Timestamp::UNIX_EPOCH);
        let created_at = now_ts.to_string();
        let decision_str = input.decision.as_str();

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "GAP audit database lock poisoned".to_owned())?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| format!("failed to begin audit transaction: {e}"))?;

        let prev_tip: Option<(i64, String)> = tx
            .query_row(
                "SELECT seq, record_hash FROM gap_audit_log ORDER BY seq DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("failed to query audit chain tip: {e}"))?;

        let (prev_hash, new_seq) = match prev_tip {
            Some((prev_seq_i64, prev_hash)) => {
                let prev_seq = u64::try_from(prev_seq_i64)
                    .map_err(|_| "corrupt negative audit sequence number".to_owned())?;
                let next_seq = prev_seq
                    .checked_add(1)
                    .ok_or_else(|| "audit sequence overflow".to_owned())?;
                (prev_hash, next_seq)
            }
            None => ("0".repeat(64), 1_u64),
        };

        let record_preimage = format!(
            "{new_seq}|{prev_hash}|{clean_request_id}|{clean_operation}|{decision_str}|{entity_hash}|{created_at}"
        );
        let new_record_hash_bytes = blake3_hash(record_preimage.as_bytes());
        let new_record_hash = hex_encode(&new_record_hash_bytes);

        let (epoch_start_seq, epoch_leaves) =
            collect_epoch_leaves(&tx, new_seq, new_record_hash_bytes)?;
        let (epoch_root, inclusion) =
            build_merkle_inclusion(&epoch_leaves, epoch_leaves.len() - 1).map_err(gap_err)?;

        let anchor = AuditAnchorV2::sign(
            now_ts,
            self.chain_commitment,
            None,
            epoch_root,
            epoch_start_seq,
            new_record_hash_bytes,
            new_seq,
            &self.ed25519_key_id,
            &self.ed25519_sk,
        )
        .map_err(gap_err)?;
        let anchor_proof = AnchorProof::new(anchor, inclusion);

        let unsigned = UnsignedExecutionReceipt {
            id: None,
            issuer: self.issuer.clone(),
            valid_from: now_ts,
            credential_subject: ReceiptCredentialSubject {
                id: format!("urn:gap:exec:{clean_request_id}"),
                audit_chain_commitment: self.chain_commitment_hex.clone(),
                request_id: clean_request_id,
                snapshot_generation: input.snapshot_generation,
                branch_set_hash: input.branch_set_hash,
                plan_hash: input.plan_hash,
                policy_version_u64: input.policy_version_u64,
                policy_version_hex: input.policy_version_hex,
                decision: input.decision,
                actor_chain,
                approval_proof_ref,
                branches,
                args_hash,
                result_hash,
                taint_summary: Some(input.taint_summary),
                audit_seq: new_seq,
                audit_prev_hash: prev_hash.clone(),
                audit_record_hash: new_record_hash.clone(),
                anchor_proof: Some(anchor_proof),
                sub_receipts: None,
            },
        };

        let ed_vm = format!("{}#{}", self.issuer, self.ed25519_key_id);
        let pqc_vm = format!("{}#{}", self.issuer, self.mldsa65_key_id);
        let hybrid = sign_execution_receipt_hybrid(
            unsigned,
            &self.ed25519_sk,
            &self.mldsa65_sk,
            &ed_vm,
            &pqc_vm,
            now_ts,
            None,
        )
        .map_err(gap_err)?;

        let receipt_gap_val = hybrid.to_json_value().map_err(gap_err)?;
        let receipt_json_str = to_rfc8785_jcs(&receipt_gap_val).map_err(gap_err)?;
        let receipt_serde_val = gap_to_serde_json(&receipt_gap_val);

        let summary = build_summary_from_receipt(
            &hybrid.classical,
            clean_operation,
            new_seq,
            new_record_hash,
            created_at,
            receipt_serde_val,
        );

        let stored_actor_chain_json =
            serde_json::to_string(&hybrid.classical.credential_subject.actor_chain)
                .map_err(|e| format!("failed to serialize actor_chain: {e}"))?;
        let seq_i64 = i64::try_from(new_seq)
            .map_err(|_| "audit sequence exceeds SQLite INTEGER range".to_owned())?;

        tx.execute(
            "INSERT INTO gap_audit_log (
                seq, prev_hash, record_hash, request_id, operation, decision,
                actor_chain_json, entity_hash, created_at, receipt_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                seq_i64,
                prev_hash,
                summary.audit_record_hash,
                summary.request_id,
                summary.operation,
                summary.decision,
                stored_actor_chain_json,
                entity_hash,
                summary.created_at,
                receipt_json_str,
            ],
        )
        .map_err(|e| format!("failed to insert GAP audit record: {e}"))?;

        tx.commit()
            .map_err(|e| format!("failed to commit GAP audit transaction: {e}"))?;

        Ok(summary)
    }

    /// Offline verification of a W3C VC v2.0 receipt (`eddsa-jcs-2022`, optional/required `mldsa65-jcs-2026`,
    /// `AuditAnchorV2` Merkle inclusion, and optional expected policy version).
    #[must_use]
    pub fn verify_receipt_json(
        &self,
        receipt_json: &str,
        require_pqc: bool,
        expected_policy_version: Option<&str>,
    ) -> ReceiptVerifyReport {
        let root_val = match JsonValue::parse(receipt_json) {
            Ok(v) => v,
            Err(err) => {
                return ReceiptVerifyReport {
                    valid: false,
                    classical_valid: false,
                    pqc_valid: None,
                    anchor_valid: None,
                    receipt_id: None,
                    policy_version_hex: None,
                    audit_seq: None,
                    error: Some(format!("invalid receipt JSON: {}", err.message())),
                };
            }
        };

        let meta = extract_receipt_meta(&root_val);
        let opts = PqcReceiptVerifyOptions {
            base: ReceiptVerifyOptions {
                anchor: None,
                require_anchor: false,
                expected_spec_hash: None,
                expected_policy_version: expected_policy_version.map(str::to_owned),
                allow_base64url_multibase: false,
            },
            pqc_pubkey: Some(self.mldsa65_vk.clone()),
            require_pqc,
        };

        match verify_execution_receipt_pqc_json(receipt_json, Some(&self.ed25519_vk), &opts) {
            Ok((ed_info, pqc_proof)) => {
                let classical_valid = meta.has_classical && ed_info.is_some();
                let pqc_valid = if meta.has_pqc {
                    Some(pqc_proof.is_some())
                } else {
                    None
                };
                let anchor_valid = if meta.has_anchor {
                    Some(verify_anchor_status(
                        &root_val,
                        ed_info.as_ref().map(|info| info.anchor_verified),
                        &self.ed25519_vk,
                    ))
                } else {
                    None
                };
                let valid = anchor_valid.unwrap_or(true);
                let error = if valid {
                    None
                } else {
                    Some("anchorProof verification failed".to_owned())
                };

                ReceiptVerifyReport {
                    valid,
                    classical_valid,
                    pqc_valid,
                    anchor_valid,
                    receipt_id: ed_info
                        .as_ref()
                        .map(|i| i.receipt.id.clone())
                        .or(meta.receipt_id),
                    policy_version_hex: ed_info
                        .as_ref()
                        .map(|i| i.receipt.credential_subject.policy_version_hex.clone())
                        .or(meta.policy_version_hex),
                    audit_seq: ed_info
                        .as_ref()
                        .map(|i| i.receipt.credential_subject.audit_seq)
                        .or(meta.audit_seq),
                    error,
                }
            }
            Err(err) => {
                let classical_res =
                    verify_execution_receipt_json(receipt_json, &self.ed25519_vk, &opts.base);
                let classical_valid = meta.has_classical && classical_res.is_ok();
                let pqc_valid = if meta.has_pqc {
                    Some(
                        verify_execution_receipt_mldsa65_json(receipt_json, &self.mldsa65_vk)
                            .is_ok(),
                    )
                } else if require_pqc {
                    Some(false)
                } else {
                    None
                };
                let anchor_valid = if meta.has_anchor {
                    Some(verify_anchor_status(
                        &root_val,
                        classical_res.as_ref().ok().map(|info| info.anchor_verified),
                        &self.ed25519_vk,
                    ))
                } else {
                    None
                };

                ReceiptVerifyReport {
                    valid: false,
                    classical_valid,
                    pqc_valid,
                    anchor_valid,
                    receipt_id: meta.receipt_id,
                    policy_version_hex: meta.policy_version_hex,
                    audit_seq: meta.audit_seq,
                    error: Some(err.message),
                }
            }
        }
    }

    /// Lists up to `limit` most recent stored execution receipts, newest first.
    pub fn list_receipts(&self, limit: usize) -> Result<Vec<StoredReceiptSummary>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let capped = i64::try_from(limit.min(MAX_QUERY_LIMIT)).unwrap_or(MAX_QUERY_LIMIT as i64);
        let conn = self
            .conn
            .lock()
            .map_err(|_| "GAP audit database lock poisoned".to_owned())?;
        let mut stmt = conn
            .prepare(
                "SELECT seq, record_hash, request_id, operation, decision, created_at, receipt_json
                 FROM gap_audit_log
                 ORDER BY seq DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("failed to prepare receipt list query: {e}"))?;

        let rows = stmt
            .query_map(params![capped], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .map_err(|e| format!("failed to list receipts: {e}"))?;

        let mut out = Vec::new();
        for row in rows {
            let (seq_i64, record_hash, request_id, operation, decision, created_at, raw_json) =
                row.map_err(|e| format!("failed to read receipt row: {e}"))?;
            out.push(summary_from_db_row(
                seq_i64,
                record_hash,
                request_id,
                operation,
                decision,
                created_at,
                &raw_json,
            )?);
        }
        Ok(out)
    }

    /// Fetches a single receipt by VC `id` (`urn:uuid:...`) or `request_id`.
    pub fn get_receipt(&self, id: &str) -> Result<Option<StoredReceiptSummary>, String> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| "GAP audit database lock poisoned".to_owned())?;
        let row: Option<(i64, String, String, String, String, String, String)> = conn
            .query_row(
                "SELECT seq, record_hash, request_id, operation, decision, created_at, receipt_json
                 FROM gap_audit_log
                 WHERE json_extract(receipt_json, '$.id') = ?1 OR request_id = ?1
                 ORDER BY seq DESC
                 LIMIT 1",
                params![trimmed],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("failed to fetch receipt `{trimmed}`: {e}"))?;

        match row {
            Some((seq_i64, record_hash, request_id, operation, decision, created_at, raw_json)) => {
                Ok(Some(summary_from_db_row(
                    seq_i64,
                    record_hash,
                    request_id,
                    operation,
                    decision,
                    created_at,
                    &raw_json,
                )?))
            }
            None => Ok(None),
        }
    }

    /// Exports the gateway's Ed25519 (OKP) and ML-DSA-65 (AKP) public keys as JWKs and a JWKS set.
    #[must_use]
    pub fn export_pubkeys(&self) -> GatewayPubkeyExport {
        let ed_raw = encode_ed25519_jwk(&self.ed25519_vk, Some(&self.ed25519_key_id));
        let pqc_raw = encode_mldsa65_jwk(&self.mldsa65_vk, Some(&self.mldsa65_key_id));
        let ed25519_jwk: serde_json::Value =
            serde_json::from_str(&ed_raw).unwrap_or(serde_json::Value::Null);
        let mldsa65_jwk: serde_json::Value =
            serde_json::from_str(&pqc_raw).unwrap_or(serde_json::Value::Null);
        let jwks = serde_json::json!({
            "keys": [ed25519_jwk, mldsa65_jwk]
        });
        GatewayPubkeyExport {
            issuer: self.issuer.clone(),
            ed25519_key_id: self.ed25519_key_id.clone(),
            mldsa65_key_id: self.mldsa65_key_id.clone(),
            ed25519_jwk,
            mldsa65_jwk,
            jwks,
        }
    }

    /// Exports up to `limit` audit records as W3C `PROV-O` JSON-LD (`@context` + `@graph`).
    pub fn export_provo_jsonld(&self, limit: usize) -> Result<serde_json::Value, String> {
        let mut records = Vec::new();
        if limit > 0 {
            let capped =
                i64::try_from(limit.min(MAX_QUERY_LIMIT)).unwrap_or(MAX_QUERY_LIMIT as i64);
            let conn = self
                .conn
                .lock()
                .map_err(|_| "GAP audit database lock poisoned".to_owned())?;
            let mut stmt = conn
                .prepare(
                    "SELECT seq, record_hash, request_id, operation, decision, actor_chain_json, entity_hash, created_at
                     FROM gap_audit_log
                     ORDER BY seq DESC
                     LIMIT ?1",
                )
                .map_err(|e| format!("failed to prepare PROV-O query: {e}"))?;

            let rows = stmt
                .query_map(params![capped], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                    ))
                })
                .map_err(|e| format!("failed to query audit records for PROV-O: {e}"))?;

            for row in rows {
                let (
                    seq_i64,
                    record_hash_hex,
                    request_id,
                    operation,
                    decision,
                    actor_chain_json,
                    entity_hash_hex,
                    created_at,
                ) = row.map_err(|e| format!("failed to read PROV-O row: {e}"))?;

                let seq = u64::try_from(seq_i64)
                    .map_err(|_| "corrupt negative sequence in audit log".to_owned())?;
                let ts = created_at
                    .parse::<Timestamp>()
                    .unwrap_or(Timestamp::UNIX_EPOCH);
                let actor_chain: Vec<String> =
                    serde_json::from_str(&actor_chain_json).unwrap_or_default();

                records.push(ProvAuditRecord {
                    chain_id: "colimaui".to_owned(),
                    seq,
                    ts,
                    actor_chain,
                    action: operation,
                    resource: format!("urn:gap:exec:{request_id}"),
                    decision,
                    entity_hash_hex,
                    record_hash_hex,
                });
            }
            records.reverse();
        }

        let raw = export_prov_jsonld(&records);
        serde_json::from_str(&raw).map_err(|e| format!("failed to parse PROV-O JSON-LD: {e}"))
    }

    /// Signs a domain-separated Ed25519 approval proof binding `(approval_id, operation, args_hash,
    /// idempotency_key, policy_version_hex)` and returns its 64-char lowercase hex BLAKE3 digest.
    pub fn sign_approval_proof(
        &self,
        approval_id: &str,
        operation: &str,
        args_hash: &str,
        idempotency_key: &str,
        policy_version_hex: &str,
    ) -> Result<String, String> {
        let clean_approval_id = redact_for_receipt_str(approval_id);
        let clean_operation = redact_for_receipt_str(operation);
        let clean_idempotency = redact_for_receipt_str(idempotency_key);
        if clean_approval_id.trim().is_empty()
            || clean_operation.trim().is_empty()
            || args_hash.trim().is_empty()
            || policy_version_hex.trim().is_empty()
        {
            return Err(
                "approval_id, operation, args_hash, and policy_version_hex must be non-empty"
                    .to_owned(),
            );
        }

        let mut obj = BTreeMap::new();
        obj.insert(
            "approvalId".to_owned(),
            JsonValue::String(clean_approval_id),
        );
        obj.insert(
            "argsHash".to_owned(),
            JsonValue::String(args_hash.to_owned()),
        );
        obj.insert(
            "idempotencyKey".to_owned(),
            JsonValue::String(clean_idempotency),
        );
        obj.insert(
            "keyId".to_owned(),
            JsonValue::String(self.ed25519_key_id.clone()),
        );
        obj.insert("operation".to_owned(), JsonValue::String(clean_operation));
        obj.insert(
            "policyVersionHex".to_owned(),
            JsonValue::String(policy_version_hex.to_owned()),
        );

        let canonical = to_rfc8785_jcs(&JsonValue::Object(obj)).map_err(gap_err)?;
        let mut msg = Vec::with_capacity(16 + canonical.len());
        msg.extend_from_slice(b"gap.approval.v1:");
        msg.extend_from_slice(canonical.as_bytes());
        let sig = self.ed25519_sk.sign(&msg).map_err(gap_err)?;

        let mut proof_bytes = Vec::with_capacity(msg.len() + sig.len());
        proof_bytes.extend_from_slice(&msg);
        proof_bytes.extend_from_slice(&sig);
        Ok(hex_encode(&blake3_hash(&proof_bytes)))
    }

    /// Signs `payload` using RFC 8785 JCS canonicalization and Ed25519 detached JWS (`b64: true`).
    pub fn sign_detached_jws_jcs(
        &self,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let mut header_map = BTreeMap::new();
        header_map.insert("alg".to_owned(), JsonValue::String("EdDSA".to_owned()));
        header_map.insert("b64".to_owned(), JsonValue::Bool(true));
        header_map.insert(
            "kid".to_owned(),
            JsonValue::String(self.ed25519_key_id.clone()),
        );
        let header_jcs = to_rfc8785_jcs(&JsonValue::Object(header_map)).map_err(gap_err)?;
        let protected = base64url_encode(header_jcs.as_bytes());

        let payload_jval = serde_to_gap_json(payload);
        let payload_jcs = to_rfc8785_jcs(&payload_jval).map_err(gap_err)?;
        let payload_b64 = base64url_encode(payload_jcs.as_bytes());

        let signing_input = format!("{protected}.{payload_b64}");
        let sig = self
            .ed25519_sk
            .sign(signing_input.as_bytes())
            .map_err(gap_err)?;

        Ok(serde_json::json!({
            "protected": protected,
            "signature": base64url_encode(&sig),
            "header": {
                "kid": self.ed25519_key_id,
                "jcs": "rfc8785"
            }
        }))
    }
}

fn default_base_dir() -> PathBuf {
    if is_test_environment() {
        std::env::temp_dir().join(format!("cui-test-gap-sec-{}", std::process::id()))
    } else {
        app_data_dir()
    }
}

fn gap_keys_dir(base_dir: &Path) -> PathBuf {
    base_dir.join("gap_keys")
}

fn gap_err(err: GapError) -> String {
    err.to_string()
}

fn scrub_bytes(buf: &mut [u8; SEED_LEN]) {
    for b in buf.iter_mut() {
        *b = 0;
    }
    std::hint::black_box(buf);
}

struct KeyMaterial {
    ed_seed: [u8; SEED_LEN],
    pqc_seed: [u8; SEED_LEN],
    tenant_salt: [u8; SEED_LEN],
}

fn load_or_create_key_material(keys_dir: &Path) -> Result<KeyMaterial, String> {
    let _guard = KEY_INIT_LOCK
        .lock()
        .map_err(|_| "GAP key initialization lock poisoned".to_owned())?;
    let ed_seed = load_or_create_seed(&keys_dir.join("ed25519.seed"))?;
    let pqc_seed = load_or_create_seed(&keys_dir.join("mldsa65.seed"))?;
    let tenant_salt = load_or_create_seed(&keys_dir.join("tenant.salt"))?;
    Ok(KeyMaterial {
        ed_seed,
        pqc_seed,
        tenant_salt,
    })
}

fn load_or_create_seed(path: &Path) -> Result<[u8; SEED_LEN], String> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!(
                "refusing non-regular key file at {}",
                path.display()
            ));
        }
        set_private_file_permissions(path);
        let bytes = std::fs::read(path)
            .map_err(|e| format!("failed to read key file {}: {e}", path.display()))?;
        let arr: [u8; SEED_LEN] = bytes.try_into().map_err(|_| {
            format!(
                "invalid key seed length in {} (expected 32 bytes)",
                path.display()
            )
        })?;
        return Ok(arr);
    }

    let seed: [u8; SEED_LEN] = rand::random::<[u8; SEED_LEN]>();
    write_private_file(path, &seed)
        .map_err(|e| format!("failed to write key file {}: {e}", path.display()))?;
    set_private_file_permissions(path);
    Ok(seed)
}

fn open_audit_db(db_path: &Path) -> Result<Connection, String> {
    let conn =
        Connection::open(db_path).map_err(|e| format!("failed to open gap_audit.db: {e}"))?;
    set_private_file_permissions(db_path);
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA busy_timeout=5000;",
    )
    .map_err(|e| format!("failed to configure gap_audit.db pragmas: {e}"))?;
    set_private_file_permissions(db_path);
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gap_audit_log (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            prev_hash TEXT NOT NULL,
            record_hash TEXT NOT NULL,
            request_id TEXT NOT NULL,
            operation TEXT NOT NULL,
            decision TEXT NOT NULL,
            actor_chain_json TEXT NOT NULL,
            entity_hash TEXT NOT NULL,
            created_at TEXT NOT NULL,
            receipt_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_gap_audit_request_id ON gap_audit_log(request_id);",
    )
    .map_err(|e| format!("failed to initialize gap_audit_log schema: {e}"))?;
    Ok(conn)
}

fn collect_epoch_leaves(
    tx: &rusqlite::Transaction<'_>,
    new_seq: u64,
    new_record_hash: [u8; 32],
) -> Result<(u64, Vec<[u8; 32]>), String> {
    let epoch_base_seq = ((new_seq - 1) / EPOCH_WINDOW_SIZE) * EPOCH_WINDOW_SIZE + 1;
    let epoch_base_i64 = i64::try_from(epoch_base_seq)
        .map_err(|_| "epoch_start_seq exceeds SQLite INTEGER range".to_owned())?;

    let mut stmt = tx
        .prepare("SELECT seq, record_hash FROM gap_audit_log WHERE seq >= ?1 ORDER BY seq ASC")
        .map_err(|e| format!("failed to query epoch leaves: {e}"))?;
    let rows = stmt
        .query_map(params![epoch_base_i64], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("failed to iterate epoch leaves: {e}"))?;

    let mut prior: Vec<(u64, [u8; 32])> = Vec::new();
    for row in rows {
        let (seq_i64, hash_hex) = row.map_err(|e| format!("failed to read epoch leaf: {e}"))?;
        let seq = u64::try_from(seq_i64)
            .map_err(|_| "corrupt negative sequence in epoch leaves".to_owned())?;
        let digest = decode_lower_hex_32(&hash_hex).map_err(gap_err)?;
        prior.push((seq, digest));
    }

    // Keep only the maximal contiguous suffix leading immediately into `new_seq`, so
    // `leaf_index == audit_seq - epoch_start_seq` and `tree_size == head_seq - epoch_start_seq + 1`.
    let mut contiguous_rev: Vec<[u8; 32]> = Vec::with_capacity(prior.len() + 1);
    let mut expected_prev = new_seq - 1;
    let mut actual_start_seq = new_seq;
    for (seq, digest) in prior.into_iter().rev() {
        if seq == expected_prev {
            contiguous_rev.push(digest);
            actual_start_seq = seq;
            expected_prev = seq.saturating_sub(1);
        } else {
            break;
        }
    }
    contiguous_rev.reverse();
    contiguous_rev.push(new_record_hash);
    Ok((actual_start_seq, contiguous_rev))
}

fn redact_for_receipt_str(raw: &str) -> String {
    let step1 = redact(raw);
    let redactor = Redactor::new();
    let step2 = redactor.redact_text(&step1);
    let step3 = step2.replace("determining_policies", "<redacted-policy-ref>");
    let step4 = scrub_dotless_emails(&step3);
    redactor.redact_text(&step4)
}

fn scrub_dotless_emails(raw: &str) -> String {
    if !raw.contains('@') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut pos = 0;
    for (idx, ch) in raw.char_indices() {
        if ch.is_whitespace() {
            if pos < idx {
                append_scrubbed_token(&raw[pos..idx], &mut out);
            }
            out.push(ch);
            pos = idx + ch.len_utf8();
        }
    }
    if pos < raw.len() {
        append_scrubbed_token(&raw[pos..], &mut out);
    }
    out
}

fn append_scrubbed_token(tok: &str, out: &mut String) {
    if let Some(at_idx) = tok.find('@') {
        let left = &tok[..at_idx];
        let right = &tok[at_idx + 1..];
        let clean_left = left.trim_start_matches(['"', '\'', '(', '[', '{', '<']);
        let clean_right = right.trim_end_matches(['"', '\'', ')', ']', '}', '>', ',', ';', '.']);
        let already_masked = (clean_left == "***" && clean_right == "***")
            || left.ends_with("://***")
            || left.ends_with("://***:***")
            || left.ends_with("<redacted>");
        if !already_masked && !left.is_empty() && !right.is_empty() {
            out.push_str("***@***");
            return;
        }
    }
    out.push_str(tok);
}

fn is_sensitive_json_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "idempotency_key"
            | "idempotencykey"
            | "key_id"
            | "keyid"
            | "public_key"
            | "publickey"
            | "verifying_key"
            | "verifyingkey"
    ) {
        return false;
    }
    lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("passphrase")
        || lower.contains("requirepass")
        || lower.contains("secret")
        || lower.contains("token")
        || lower.contains("apikey")
        || lower.contains("api_key")
        || lower.contains("api-key")
        || lower.contains("private_key")
        || lower.contains("private-key")
        || lower.contains("access_key")
        || lower.contains("access-key")
        || lower.contains("credential")
        || lower.contains("authorization")
        || lower.contains("cookie")
        || lower == "salt"
        || lower.ends_with("_salt")
        || lower == "dsn"
        || lower.ends_with("_dsn")
        || lower == "key"
}

fn mask_sensitive_value(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Null => serde_json::Value::Null,
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(mask_sensitive_value).collect())
        }
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                out.insert(redact_for_receipt_str(k), mask_sensitive_value(v));
            }
            serde_json::Value::Object(out)
        }
        _ => serde_json::Value::String("<redacted>".to_owned()),
    }
}

fn redact_json_value(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(s) => serde_json::Value::String(redact_for_receipt_str(s)),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(redact_json_value).collect())
        }
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                let clean_k = redact_for_receipt_str(k);
                if is_sensitive_json_key(k) {
                    out.insert(clean_k, mask_sensitive_value(v));
                } else {
                    out.insert(clean_k, redact_json_value(v));
                }
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            value.clone()
        }
    }
}

fn serde_to_gap_json(value: &serde_json::Value) -> JsonValue {
    match value {
        serde_json::Value::Null => JsonValue::Null,
        serde_json::Value::Bool(b) => JsonValue::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                JsonValue::Int(i)
            } else if let Some(u) = n.as_u64() {
                if let Ok(i) = i64::try_from(u) {
                    JsonValue::Int(i)
                } else {
                    let f = u as f64;
                    if f.is_finite() {
                        JsonValue::Float(f)
                    } else {
                        JsonValue::Null
                    }
                }
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() {
                    JsonValue::Float(f)
                } else {
                    JsonValue::Null
                }
            } else {
                JsonValue::Null
            }
        }
        serde_json::Value::String(s) => JsonValue::String(s.clone()),
        serde_json::Value::Array(items) => {
            JsonValue::Array(items.iter().map(serde_to_gap_json).collect())
        }
        serde_json::Value::Object(map) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                out.insert(k.clone(), serde_to_gap_json(v));
            }
            JsonValue::Object(out)
        }
    }
}

fn gap_to_serde_json(value: &JsonValue) -> serde_json::Value {
    match value {
        JsonValue::Null => serde_json::Value::Null,
        JsonValue::Bool(b) => serde_json::Value::Bool(*b),
        JsonValue::Int(i) => serde_json::Value::Number((*i).into()),
        JsonValue::Float(f) => serde_json::Number::from_f64(*f)
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
        JsonValue::String(s) => serde_json::Value::String(s.clone()),
        JsonValue::Array(items) => {
            serde_json::Value::Array(items.iter().map(gap_to_serde_json).collect())
        }
        JsonValue::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                out.insert(k.clone(), gap_to_serde_json(v));
            }
            serde_json::Value::Object(out)
        }
    }
}

fn pseudonymize_actor(raw: &str, tenant_salt: &[u8; 32]) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return pseudonymize_actor_id(ActorPrincipalKind::Service, "colima-ui", tenant_salt);
    }
    if trimmed.starts_with("agent:") && !trimmed.contains('@') {
        let scrubbed = redact_for_receipt_str(trimmed);
        return pseudonymize_actor_id(ActorPrincipalKind::Agent, &scrubbed, tenant_salt);
    }
    if trimmed.starts_with("service:") && !trimmed.contains('@') {
        let scrubbed = redact_for_receipt_str(trimmed);
        return pseudonymize_actor_id(ActorPrincipalKind::Service, &scrubbed, tenant_salt);
    }
    pseudonymize_actor_id(ActorPrincipalKind::Human, trimmed, tenant_salt)
}

fn sanitize_actor_chain(raw_actors: &[String], tenant_salt: &[u8; 32]) -> Vec<String> {
    if raw_actors.is_empty() {
        return vec![pseudonymize_actor_id(
            ActorPrincipalKind::Service,
            "colima-ui",
            tenant_salt,
        )];
    }
    raw_actors
        .iter()
        .map(|a| pseudonymize_actor(a, tenant_salt))
        .collect()
}

fn sanitize_approval_proof_ref(
    mut appr: ApprovalProofRef,
    tenant_salt: &[u8; 32],
) -> ApprovalProofRef {
    appr.approval_id = redact_for_receipt_str(&appr.approval_id);
    appr.decided_by = pseudonymize_actor(&appr.decided_by, tenant_salt);
    let redacted_ts = redact_for_receipt_str(&appr.decided_at);
    let normalized_ts = redacted_ts
        .strip_suffix("+00:00")
        .map_or(redacted_ts.clone(), |prefix| format!("{prefix}Z"));
    appr.decided_at = if normalized_ts.parse::<Timestamp>().is_ok() {
        normalized_ts
    } else {
        Timestamp::try_from(SystemTime::now())
            .unwrap_or(Timestamp::UNIX_EPOCH)
            .to_string()
    };
    appr
}

fn sanitize_branch_bindings(
    branches: Vec<ReceiptBranchBinding>,
    operation_name: &str,
    branch_set_hash: &str,
) -> Vec<ReceiptBranchBinding> {
    if branches.is_empty() {
        let branch_id = operation_name
            .split('.')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("gap");
        let fallback_hex = if is_lower_hex_64(branch_set_hash) {
            branch_set_hash.to_owned()
        } else {
            hex_encode(&blake3_hash(branch_id.as_bytes()))
        };
        let op_desc_hex = hex_encode(&blake3_hash(operation_name.as_bytes()));
        return vec![ReceiptBranchBinding {
            branch_uid: format!("urn:gap:branch:{branch_id}"),
            branch_id: branch_id.to_owned(),
            trust_tier: "T0".to_owned(),
            spec_hash: fallback_hex.clone(),
            pinned_desc_hash: fallback_hex,
            operation_id: operation_name.to_owned(),
            operation_desc_hash: op_desc_hex,
        }];
    }

    branches
        .into_iter()
        .map(|mut b| {
            b.branch_uid = redact_for_receipt_str(&b.branch_uid);
            b.branch_id = redact_for_receipt_str(&b.branch_id);
            b.trust_tier = redact_for_receipt_str(&b.trust_tier);
            b.operation_id = redact_for_receipt_str(&b.operation_id);
            b
        })
        .collect()
}

fn build_summary_from_receipt(
    receipt: &ExecutionReceipt,
    operation: String,
    audit_seq: u64,
    audit_record_hash: String,
    created_at: String,
    receipt_json: serde_json::Value,
) -> StoredReceiptSummary {
    let cryptosuites = extract_cryptosuites(&receipt_json);
    StoredReceiptSummary {
        id: receipt.id.clone(),
        request_id: receipt.credential_subject.request_id.clone(),
        operation,
        decision: receipt.credential_subject.decision.as_str().to_owned(),
        audit_seq,
        audit_record_hash,
        created_at,
        cryptosuites,
        has_anchor: receipt.credential_subject.anchor_proof.is_some(),
        receipt_json,
    }
}

fn summary_from_db_row(
    seq_i64: i64,
    record_hash: String,
    request_id: String,
    operation: String,
    decision: String,
    created_at: String,
    raw_json: &str,
) -> Result<StoredReceiptSummary, String> {
    let audit_seq = u64::try_from(seq_i64)
        .map_err(|_| "corrupt negative sequence number in gap_audit_log".to_owned())?;
    let receipt_json: serde_json::Value = serde_json::from_str(raw_json)
        .map_err(|e| format!("corrupt receipt JSON at seq {audit_seq}: {e}"))?;
    let id = receipt_json
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let cryptosuites = extract_cryptosuites(&receipt_json);
    let has_anchor = receipt_json
        .get("credentialSubject")
        .and_then(|cs| cs.get("anchorProof"))
        .is_some_and(|ap| !ap.is_null());

    Ok(StoredReceiptSummary {
        id,
        request_id,
        operation,
        decision,
        audit_seq,
        audit_record_hash: record_hash,
        created_at,
        cryptosuites,
        has_anchor,
        receipt_json,
    })
}

fn extract_cryptosuites(receipt_json: &serde_json::Value) -> Vec<String> {
    match receipt_json.get("proof") {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                item.get("cryptosuite")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .collect(),
        Some(serde_json::Value::Object(obj)) => obj
            .get("cryptosuite")
            .and_then(serde_json::Value::as_str)
            .map_or_else(Vec::new, |s| vec![s.to_owned()]),
        _ => Vec::new(),
    }
}

struct ParsedReceiptMeta {
    receipt_id: Option<String>,
    policy_version_hex: Option<String>,
    audit_seq: Option<u64>,
    has_classical: bool,
    has_pqc: bool,
    has_anchor: bool,
}

fn extract_receipt_meta(root: &JsonValue) -> ParsedReceiptMeta {
    let receipt_id = root.get_str("id").map(str::to_owned);
    let cs = root.get("credentialSubject");
    let policy_version_hex = cs
        .and_then(|v| v.get_str("policyVersionHex"))
        .map(str::to_owned);
    let audit_seq = cs
        .and_then(|v| v.get_str("auditSeq"))
        .and_then(|s| s.parse::<u64>().ok());
    let has_anchor = cs
        .and_then(|v| v.get("anchorProof"))
        .is_some_and(|v| !matches!(v, JsonValue::Null));

    let has_suite = |suite: &str| match root.get("proof") {
        Some(JsonValue::Object(_)) => {
            root.get("proof").and_then(|p| p.get_str("cryptosuite")) == Some(suite)
        }
        Some(JsonValue::Array(arr)) => arr.iter().any(|p| p.get_str("cryptosuite") == Some(suite)),
        _ => false,
    };

    ParsedReceiptMeta {
        receipt_id,
        policy_version_hex,
        audit_seq,
        has_classical: has_suite(EDDSA_JCS_2022_CRYPTOSUITE),
        has_pqc: has_suite(MLDSA65_JCS_2026_CRYPTOSUITE),
        has_anchor,
    }
}

fn verify_anchor_status(
    root: &JsonValue,
    classical_anchor_verified: Option<bool>,
    ed_vk: &Ed25519VerifyingKey,
) -> bool {
    if let Some(verified) = classical_anchor_verified {
        return verified;
    }
    let Some(cs) = root.get("credentialSubject") else {
        return false;
    };
    let Some(ap_val) = cs.get("anchorProof") else {
        return false;
    };
    let Ok(ap) = AnchorProof::from_json_value(ap_val) else {
        return false;
    };
    let Some(chain_comm_hex) = cs.get_str("auditChainCommitment") else {
        return false;
    };
    let Ok(chain_comm) = decode_lower_hex_32(chain_comm_hex) else {
        return false;
    };
    let Some(record_hash_hex) = cs.get_str("auditRecordHash") else {
        return false;
    };
    let Ok(record_hash) = decode_lower_hex_32(record_hash_hex) else {
        return false;
    };
    let Some(audit_seq) = cs.get_str("auditSeq").and_then(|s| s.parse::<u64>().ok()) else {
        return false;
    };
    ap.verify(ed_vk, &chain_comm, audit_seq, &record_hash)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gap_sec::authn::crypto::base64url_decode;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    fn make_temp_dir(label: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cui-gap-receipts-test-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn hex_tag(label: &[u8]) -> String {
        hex_encode(&blake3_hash(label))
    }

    fn sample_input(
        request_id: &str,
        args: serde_json::Value,
        res: serde_json::Value,
    ) -> ReceiptSignInput {
        let spec_hash = hex_tag(b"colima-spec-v1");
        let desc_hash = hex_tag(b"colima-desc-v1");
        let op_hash = hex_tag(b"colima-op-v1");
        ReceiptSignInput {
            request_id: request_id.to_owned(),
            snapshot_generation: 1,
            branch_set_hash: hex_tag(b"colima-branch-set-v1"),
            plan_hash: hex_tag(b"colima-plan-v1"),
            policy_version_hex: hex_tag(b"colima-policy-v1"),
            policy_version_u64: 1,
            decision: ReceiptDecision::Allow,
            actor_chain: vec!["alice@example.com".to_owned(), "agent:gap-cli".to_owned()],
            approval_proof_ref: None,
            branches: vec![ReceiptBranchBinding {
                branch_uid: "01930000-0000-7000-8000-000000000001".to_owned(),
                branch_id: "docker".to_owned(),
                trust_tier: "T0".to_owned(),
                spec_hash,
                pinned_desc_hash: desc_hash,
                operation_id: "docker.containers".to_owned(),
                operation_desc_hash: op_hash,
            }],
            operation_name: "docker.containers".to_owned(),
            args_json: args,
            result_json: res,
            taint_summary: TaintSummary::default(),
        }
    }

    #[test]
    fn hybrid_receipt_issue_verify_and_anchor_roundtrip() {
        let dir = make_temp_dir("hybrid-roundtrip");
        let store = GapReceiptStore::new_in_dir(&dir).expect("init store");
        assert_eq!(store.issuer(), "did:web:localhost:colima-ui");
        assert!(store.ed25519_key_id().starts_with("colimaui-ed25519-"));
        assert!(store.mldsa65_key_id().starts_with("colimaui-mldsa65-"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let keys_mode = std::fs::metadata(dir.join("gap_keys"))
                .expect("keys dir")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(keys_mode, 0o700);
            for fname in ["ed25519.seed", "mldsa65.seed", "tenant.salt"] {
                let mode = std::fs::metadata(dir.join("gap_keys").join(fname))
                    .expect(fname)
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o600);
            }
        }

        let input = sample_input(
            "req-roundtrip-1",
            serde_json::json!({"all": true}),
            serde_json::json!({"containers": ["web-1"]}),
        );
        let policy_hex = input.policy_version_hex.clone();

        let stored = store.issue_hybrid_receipt(input).expect("issue receipt");
        assert_eq!(stored.audit_seq, 1);
        assert!(stored.has_anchor);
        assert_eq!(
            stored.cryptosuites,
            vec![
                EDDSA_JCS_2022_CRYPTOSUITE.to_owned(),
                MLDSA65_JCS_2026_CRYPTOSUITE.to_owned(),
            ]
        );
        assert!(stored.receipt_json["credentialSubject"]["anchorProof"]
            .as_object()
            .is_some());
        assert_eq!(store.receipt_count(), 1);

        let raw = serde_json::to_string(&stored.receipt_json).expect("serialize");
        let report = store.verify_receipt_json(&raw, true, Some(&policy_hex));
        assert!(
            report.valid,
            "expected valid report, got: {:?}",
            report.error
        );
        assert!(report.classical_valid);
        assert_eq!(report.pqc_valid, Some(true));
        assert_eq!(report.anchor_valid, Some(true));
        assert_eq!(report.receipt_id.as_deref(), Some(stored.id.as_str()));
        assert_eq!(
            report.policy_version_hex.as_deref(),
            Some(policy_hex.as_str())
        );
        assert_eq!(report.audit_seq, Some(1));

        // Verify list_receipts and get_receipt
        let listed = store.list_receipts(10).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, stored.id);
        let fetched = store.get_receipt(&stored.id).expect("get").expect("some");
        assert_eq!(fetched.audit_seq, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_result_hash_and_pqc_proof_fail_verification() {
        let dir = make_temp_dir("tamper");
        let store = GapReceiptStore::new_in_dir(&dir).expect("init store");
        let input = sample_input(
            "req-tamper-1",
            serde_json::json!({"vm": "default"}),
            serde_json::json!({"ok": true}),
        );
        let policy_hex = input.policy_version_hex.clone();
        let stored = store.issue_hybrid_receipt(input).expect("issue receipt");

        // 1. Mutate 1 char in credentialSubject.resultHash
        let mut tampered_res = stored.receipt_json.clone();
        let orig_res = tampered_res["credentialSubject"]["resultHash"]
            .as_str()
            .expect("resultHash")
            .to_owned();
        let flipped_first = if orig_res.starts_with('a') { 'b' } else { 'a' };
        let new_res = format!("{flipped_first}{}", &orig_res[1..]);
        tampered_res["credentialSubject"]["resultHash"] = serde_json::Value::String(new_res);
        let raw_res_tampered = serde_json::to_string(&tampered_res).expect("serialize");
        let report_res = store.verify_receipt_json(&raw_res_tampered, true, Some(&policy_hex));
        assert!(!report_res.valid);
        assert!(!report_res.classical_valid);
        assert_eq!(report_res.pqc_valid, Some(false));
        assert!(report_res.error.is_some());

        // 2. Mutate 1 char in PQC proofValue
        let mut tampered_pqc = stored.receipt_json.clone();
        let proofs = tampered_pqc["proof"].as_array_mut().expect("proof array");
        let pqc_entry = proofs
            .iter_mut()
            .find(|p| p["cryptosuite"] == MLDSA65_JCS_2026_CRYPTOSUITE)
            .expect("pqc proof");
        let orig_pv = pqc_entry["proofValue"]
            .as_str()
            .expect("proofValue")
            .to_owned();
        let mut chars: Vec<char> = orig_pv.chars().collect();
        let last_idx = chars.len() - 1;
        chars[last_idx] = if chars[last_idx] == 'A' { 'B' } else { 'A' };
        pqc_entry["proofValue"] = serde_json::Value::String(chars.into_iter().collect());
        let raw_pqc_tampered = serde_json::to_string(&tampered_pqc).expect("serialize");
        let report_pqc = store.verify_receipt_json(&raw_pqc_tampered, true, Some(&policy_hex));
        assert!(!report_pqc.valid);
        assert!(report_pqc.classical_valid);
        assert_eq!(report_pqc.pqc_valid, Some(false));
        assert!(report_pqc
            .error
            .as_deref()
            .is_some_and(|e| e.contains("ML-DSA-65") || e.contains("mldsa65")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_provo_jsonld_emits_context_and_prov_graph() {
        let dir = make_temp_dir("provo");
        let store = GapReceiptStore::new_in_dir(&dir).expect("init store");
        let input = sample_input(
            "req-provo-1",
            serde_json::json!({"stack": "app"}),
            serde_json::json!({"status": "running"}),
        );
        store.issue_hybrid_receipt(input).expect("issue receipt");

        let provo = store.export_provo_jsonld(10).expect("export provo");
        assert!(provo["@context"]["prov"].as_str().is_some());
        let graph = provo["@graph"].as_array().expect("@graph array");
        assert!(graph.iter().any(|n| n["@type"] == "prov:Activity"));
        assert!(graph.iter().any(|n| n["@type"] == "prov:Agent"));
        assert!(graph.iter().any(|n| n["@type"] == "prov:Entity"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sign_detached_jws_jcs_verifies_against_exported_jwk() {
        let dir = make_temp_dir("jws");
        let store = GapReceiptStore::new_in_dir(&dir).expect("init store");
        let payload = serde_json::json!({
            "name": "ColimaUI GAP",
            "protocolVersion": "1.0",
            "capabilities": { "streaming": true }
        });

        let jws = store
            .sign_detached_jws_jcs(&payload)
            .expect("sign detached jws");
        let protected = jws["protected"].as_str().expect("protected");
        let signature_b64 = jws["signature"].as_str().expect("signature");
        assert_eq!(jws["header"]["kid"], store.ed25519_key_id());
        assert_eq!(jws["header"]["jcs"], "rfc8785");

        let pubkeys = store.export_pubkeys();
        let ed_jwk_str = serde_json::to_string(&pubkeys.ed25519_jwk).expect("jwk json");
        let vk = gap_sec::audit::decode_ed25519_jwk(&ed_jwk_str).expect("decode ed25519 jwk");

        let payload_jcs = to_rfc8785_jcs(&serde_to_gap_json(&payload)).expect("payload jcs");
        let payload_b64 = base64url_encode(payload_jcs.as_bytes());
        let signing_input = format!("{protected}.{payload_b64}");
        let sig_bytes = base64url_decode(signature_b64).expect("decode sig");
        vk.verify(signing_input.as_bytes(), &sig_bytes)
            .expect("JWS signature must verify against exported Ed25519 JWK");

        // Also ensure approval proof signing emits valid 64-hex digest.
        let appr_hex = store
            .sign_approval_proof(
                "appr-1",
                "docker.containerRemove",
                &hex_tag(b"args"),
                "idem-1",
                &hex_tag(b"pol"),
            )
            .expect("sign approval proof");
        assert!(is_lower_hex_64(&appr_hex));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redacts_secrets_and_pseudonymizes_actors_before_signing() {
        let dir = make_temp_dir("redact");
        let store = GapReceiptStore::new_in_dir(&dir).expect("init store");
        let secret_api_key = "sk-ant-testsecretkey1234567890abcdef";
        let secret_pw = "SuperSecretDbPassword99";
        let secret_gh = "ghp_secretGitHubToken1234567890abcd";
        let raw_email = "sensitive.operator@example.com";

        let mut input = sample_input(
            &format!("req-Bearer {secret_api_key} {raw_email}"),
            serde_json::json!({
                "api_key": secret_api_key,
                "cmd": format!("POSTGRES_PASSWORD={secret_pw} psql"),
            }),
            serde_json::json!({
                "stdout": format!("token={secret_gh}"),
                "determining_policies": ["internal-rule-1"],
            }),
        );
        input.actor_chain = vec![raw_email.to_owned(), "agent:helper-1".to_owned()];

        let stored = store
            .issue_hybrid_receipt(input)
            .expect("issue redacted receipt");
        let raw = serde_json::to_string(&stored.receipt_json).expect("serialize");

        assert!(!raw.contains(secret_api_key), "API key leaked: {raw}");
        assert!(!raw.contains(secret_pw), "password leaked: {raw}");
        assert!(!raw.contains(secret_gh), "github token leaked: {raw}");
        assert!(!raw.contains(raw_email), "raw email leaked: {raw}");
        assert!(
            !raw.contains("determining_policies"),
            "SEC-023 oracle leaked: {raw}"
        );

        let actors = stored.receipt_json["credentialSubject"]["actorChain"]
            .as_array()
            .expect("actorChain");
        assert!(
            actors[0]
                .as_str()
                .is_some_and(|s| s.starts_with("human:sha256:")),
            "human actor should be pseudonymized: {:?}",
            actors[0]
        );
        assert_eq!(actors[1].as_str(), Some("agent:helper-1"));

        let report = store.verify_receipt_json(&raw, true, None);
        assert!(
            report.valid,
            "redacted receipt should verify: {:?}",
            report.error
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_record_hash_chain_and_epoch_boundary_verify_cleanly() {
        let dir = make_temp_dir("epoch");
        let store = GapReceiptStore::new_in_dir(&dir).expect("init store");
        // Test sequential hash chaining and epoch boundary across 66 records (epoch 1: 1..=64, epoch 2: 65..=66).
        let mut prev_hash = "0".repeat(64);
        for seq in 1..=66_u64 {
            let mut input = sample_input(
                &format!("req-seq-{seq}"),
                serde_json::json!({"seq": seq}),
                serde_json::json!({"ok": true, "seq": seq}),
            );
            input.decision = if seq % 2 == 0 {
                ReceiptDecision::Allow
            } else {
                ReceiptDecision::PartialAllow
            };
            let stored = store.issue_hybrid_receipt(input).expect("issue receipt");
            assert_eq!(stored.audit_seq, seq);
            assert_eq!(
                stored.receipt_json["credentialSubject"]["auditPrevHash"].as_str(),
                Some(prev_hash.as_str())
            );
            prev_hash = stored.audit_record_hash.clone();

            // Verify at boundaries (1, 2, 63, 64, 65, 66)
            if matches!(seq, 1 | 2 | 63 | 64 | 65 | 66) {
                let raw = serde_json::to_string(&stored.receipt_json).expect("serialize");
                let report = store.verify_receipt_json(&raw, true, None);
                assert!(
                    report.valid,
                    "epoch boundary seq={seq} failed verification: {:?}",
                    report.error
                );
                assert_eq!(report.anchor_valid, Some(true));
            }
        }
        assert_eq!(store.receipt_count(), 66);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reopen_store_preserves_keys_and_hash_chain_continuity() {
        let dir = make_temp_dir("reopen");
        let first_id;
        let first_hash;
        let ed_kid;
        let pqc_kid;
        {
            let store = GapReceiptStore::new_in_dir(&dir).expect("init store");
            ed_kid = store.ed25519_key_id().to_owned();
            pqc_kid = store.mldsa65_key_id().to_owned();
            let s1 = store
                .issue_hybrid_receipt(sample_input(
                    "req-reopen-1",
                    serde_json::json!({"n": u64::MAX}),
                    serde_json::json!({"ok": true}),
                ))
                .expect("issue #1");
            first_id = s1.id;
            first_hash = s1.audit_record_hash;
        }

        let reopened = GapReceiptStore::new_in_dir(&dir).expect("reopen store");
        assert_eq!(reopened.ed25519_key_id(), ed_kid);
        assert_eq!(reopened.mldsa65_key_id(), pqc_kid);
        assert_eq!(reopened.receipt_count(), 1);

        let approval_sig_hex = reopened
            .sign_approval_proof(
                "appr-reopen-2",
                "docker.containerRemove",
                &hex_tag(b"args-2"),
                "idem-2",
                &hex_tag(b"colima-policy-v1"),
            )
            .expect("sign approval");
        let mut input2 = sample_input(
            "req-reopen-2",
            serde_json::json!({"container": "c1"}),
            serde_json::json!({"removed": true}),
        );
        input2.approval_proof_ref = Some(ApprovalProofRef {
            approval_id: "appr-reopen-2".to_owned(),
            decided_by: "reviewer@example.com".to_owned(),
            decided_at: "2026-12-06T22:00:00Z".to_owned(),
            approval_signature_hash: approval_sig_hex,
        });

        let s2 = reopened.issue_hybrid_receipt(input2).expect("issue #2");
        assert_eq!(s2.audit_seq, 2);
        assert_eq!(
            s2.receipt_json["credentialSubject"]["auditPrevHash"].as_str(),
            Some(first_hash.as_str())
        );

        let raw1 = serde_json::to_string(
            &reopened
                .get_receipt(&first_id)
                .expect("get #1")
                .expect("some")
                .receipt_json,
        )
        .expect("serialize #1");
        let raw2 = serde_json::to_string(&s2.receipt_json).expect("serialize #2");
        assert!(reopened.verify_receipt_json(&raw1, true, None).valid);
        assert!(reopened.verify_receipt_json(&raw2, true, None).valid);

        // Wrong expected policy version fails cleanly.
        let wrong_pol = reopened.verify_receipt_json(&raw2, true, Some(&hex_tag(b"wrong-policy")));
        assert!(!wrong_pol.valid);
        assert!(wrong_pol.error.is_some());

        // Tampered anchorProof fails cleanly with anchor_valid == Some(false).
        let mut tampered_anchor = s2.receipt_json.clone();
        let orig_root = tampered_anchor["credentialSubject"]["anchorProof"]["anchor"]
            ["epochMerkleRootHex"]
            .as_str()
            .expect("root")
            .to_owned();
        let flip = if orig_root.starts_with('0') { '1' } else { '0' };
        tampered_anchor["credentialSubject"]["anchorProof"]["anchor"]["epochMerkleRootHex"] =
            serde_json::Value::String(format!("{flip}{}", &orig_root[1..]));
        let raw_anchor_bad = serde_json::to_string(&tampered_anchor).expect("serialize");
        let report_anchor = reopened.verify_receipt_json(&raw_anchor_bad, true, None);
        assert!(!report_anchor.valid);
        assert_eq!(report_anchor.anchor_valid, Some(false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_store_isolates_to_temp_and_debug_omits_secrets() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<GapReceiptStore>();

        let store = GapReceiptStore::new_default().expect("default test store");
        assert!(
            store.db_path.starts_with(std::env::temp_dir()),
            "test environment must isolate gap_audit.db into temp_dir, got {:?}",
            store.db_path
        );
        let debug_str = format!("{store:?}");
        assert!(debug_str.contains("GapReceiptStore"));
        assert!(!debug_str.contains("tenant_salt"));
        assert!(!debug_str.contains("ed25519_sk"));
    }
}
