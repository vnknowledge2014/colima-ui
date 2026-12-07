//! A2A v1.0 `AgentCard` (`/.well-known/agent-card.json`) and JWKS (`/.well-known/gap-jwks.json`)
//! generator for ColimaUI's GraphProtocol (`GAP v1.2.4`) gateway.
//!
//! Computes an inline detached JWS signature over the canonical RFC 8785 JCS representation of
//! the unsigned card using `GapReceiptStore::sign_detached_jws_jcs`.

use serde_json::{json, Map, Value};

use crate::gap::gateway;

/// Canonical A2A protocol version advertised on the v1.0 `AgentCard`.
pub const A2A_V1_PROTOCOL_VERSION: &str = "1.0";

const FALLBACK_BRANCHES: [(&str, &str, &str); 8] = [
    ("vm", "Colima & Lima VM lifecycle", "t0"),
    (
        "docker",
        "Containers, Images, Volumes, Networks & Container FS",
        "t0",
    ),
    (
        "compose",
        "Compose stacks, diagnostics & reversible YAML autofixes",
        "t0",
    ),
    ("k8s", "Kubernetes & Kind clusters", "t0"),
    ("lima", "Linux VM instances & templates", "t1"),
    (
        "security",
        "Trivy scans, SBOM, rules, posture, Falco & Detonation",
        "t0",
    ),
    (
        "network_edge",
        "*.colima.localhost local domains, share tunnels & watch bridges",
        "t1",
    ),
    (
        "knowledge",
        "Knowledge Bank FTS5 memories & Help articles",
        "t0",
    ),
];

fn skills_from_metagraph(metagraph: &Value) -> Vec<Value> {
    if let Some(branches) = metagraph.get("branches").and_then(Value::as_array) {
        let mut skills = Vec::with_capacity(branches.len());
        for b in branches {
            let trust = b.get("trust").and_then(Value::as_str).unwrap_or("T0");
            if trust.eq_ignore_ascii_case("T2") {
                continue;
            }
            let Some(id) = b.get("id").and_then(Value::as_str) else {
                continue;
            };
            let synopsis = b
                .get("synopsis")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("ColimaUI GAP branch");
            let protocol = b
                .get("protocol")
                .and_then(Value::as_str)
                .unwrap_or("native")
                .to_ascii_lowercase();
            let trust_tag = trust.to_ascii_lowercase();

            skills.push(json!({
                "id": format!("branch.{id}"),
                "name": format!("Branch {id}"),
                "description": synopsis,
                "tags": ["gap", "branch", protocol, trust_tag],
            }));
        }
        if !skills.is_empty() {
            return skills;
        }
    }

    FALLBACK_BRANCHES
        .iter()
        .map(|(id, synopsis, trust)| {
            json!({
                "id": format!("branch.{id}"),
                "name": format!("Branch {id}"),
                "description": synopsis,
                "tags": ["gap", "branch", "native", trust],
            })
        })
        .collect()
}

/// Constructs the unsigned A2A v1.0 `AgentCard` JSON object before JWS signing.
pub fn build_unsigned_agent_card_v1(
    snapshot_generation: u64,
    issuer: &str,
    ed25519_key_id: &str,
    mldsa65_key_id: &str,
    policy_version_hex: &str,
    metagraph: &Value,
) -> Value {
    let version = format!("{}+gap.gen{snapshot_generation}", env!("CARGO_PKG_VERSION"));
    let skills = skills_from_metagraph(metagraph);

    json!({
        "name": "ColimaUI GAP v1.2.4 Supergraph Gateway",
        "description": "Local-first GraphProtocol (GAP v1.2.4) gateway for Colima VMs, Docker workloads, Compose stacks, Kubernetes/Kind clusters, Lima VMs, container security, local domains, and knowledge.",
        "version": version,
        "protocolVersion": A2A_V1_PROTOCOL_VERSION,
        "supportedInterfaces": [
            {
                "protocolBinding": "HTTP+JSON",
                "url": "http://127.0.0.1:11420/graphql",
                "protocolVersion": "1.0"
            },
            {
                "protocolBinding": "JSONRPC",
                "url": "http://127.0.0.1:11420/a2a",
                "protocolVersion": "1.0"
            },
            {
                "protocolBinding": "MCP",
                "url": "http://127.0.0.1:11420/mcp/gap",
                "protocolVersion": "2026-07-28"
            },
            {
                "protocolBinding": "AG-UI",
                "url": "http://127.0.0.1:11420/ag-ui",
                "protocolVersion": "1.0"
            }
        ],
        "capabilities": {
            "streaming": true,
            "pushNotifications": false,
            "extendedAgentCard": false,
            "stateTransitionHistory": true,
            "extensions": [
                {
                    "uri": "https://gap-protocol.org/ext/execution-receipt/v1",
                    "description": "W3C VC v2.0 hybrid Ed25519 + ML-DSA-65 execution receipts with BLAKE3 audit anchoring",
                    "required": false
                },
                {
                    "uri": "https://gap-protocol.org/ext/trace/v1",
                    "description": "GAP loop detection and hop-limit trace propagation",
                    "required": false
                }
            ]
        },
        "defaultInputModes": ["application/json", "text/plain"],
        "defaultOutputModes": ["application/json", "text/plain", "text/event-stream"],
        "skills": skills,
        "securitySchemes": {
            "bearerAuth": {
                "type": "http",
                "scheme": "bearer"
            }
        },
        "provider": {
            "organization": "ColimaUI",
            "url": "https://github.com/vnknowledge2014/colima-ui"
        },
        "metadata": {
            "issuer": issuer,
            "snapshotGeneration": snapshot_generation,
            "policyVersionHex": policy_version_hex,
            "ed25519KeyId": ed25519_key_id,
            "mldsa65KeyId": mldsa65_key_id,
            "pqcAlgorithm": "ML-DSA-65"
        }
    })
}

/// Builds the signed A2A v1.0 `AgentCard` served at `GET /.well-known/agent-card.json`.
pub fn build_signed_agent_card_v1() -> Value {
    let Ok(gw) = gateway() else {
        return build_unsigned_agent_card_v1(
            1,
            "did:web:localhost:colima-ui",
            "unavailable",
            "unavailable",
            "0x0",
            &json!({}),
        );
    };

    let status = gw.status();
    let metagraph = gw.metagraph_json();
    let mut card = build_unsigned_agent_card_v1(
        status.snapshot_generation,
        &status.issuer,
        &status.ed25519_key_id,
        &status.mldsa65_key_id,
        &status.policy_version_hex,
        &metagraph,
    );

    let sig_res = gw.receipts.sign_detached_jws_jcs(&card);
    if let (Ok(sig), Some(obj)) = (sig_res, card.as_object_mut()) {
        obj.insert("signatures".to_owned(), Value::Array(vec![sig]));
    }

    card
}

/// Builds the public JWK Set served at `GET /.well-known/gap-jwks.json`.
pub fn build_jwks_v1() -> Value {
    match gateway() {
        Ok(gw) => gw.receipts.export_pubkeys().jwks,
        Err(e) => {
            let mut obj = Map::new();
            obj.insert("keys".to_owned(), Value::Array(Vec::new()));
            obj.insert("error".to_owned(), json!(crate::redact::redact(&e)));
            Value::Object(obj)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsigned_agent_card_v1_satisfies_a2a_v1_structure_and_budget() {
        let card = build_unsigned_agent_card_v1(
            1,
            "did:web:localhost:colima-ui",
            "colimaui-ed25519-test",
            "colimaui-mldsa65-test",
            "0x1234",
            &json!({}),
        );

        assert_eq!(card.get("protocolVersion"), Some(&json!("1.0")));
        let desc = card
            .get("description")
            .and_then(Value::as_str)
            .expect("description");
        let desc_tokens = desc.len().saturating_mul(5).div_ceil(18);
        assert!(desc_tokens <= 120, "description tokens {desc_tokens} > 120");

        let ifaces = card
            .get("supportedInterfaces")
            .and_then(Value::as_array)
            .expect("supportedInterfaces");
        assert_eq!(ifaces.len(), 4);
        assert_eq!(ifaces[0].get("protocolBinding"), Some(&json!("HTTP+JSON")));
        assert_eq!(ifaces[1].get("protocolBinding"), Some(&json!("JSONRPC")));
        assert_eq!(ifaces[2].get("protocolBinding"), Some(&json!("MCP")));
        assert_eq!(ifaces[3].get("protocolBinding"), Some(&json!("AG-UI")));

        let skills = card
            .get("skills")
            .and_then(Value::as_array)
            .expect("skills");
        assert_eq!(skills.len(), 8);
        assert_eq!(
            card.pointer("/securitySchemes/bearerAuth/scheme"),
            Some(&json!("bearer"))
        );
        assert_eq!(card.pointer("/capabilities/streaming"), Some(&json!(true)));
    }
}
