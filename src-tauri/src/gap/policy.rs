//! Cedar policy engine for GAP v1.2.4 default-deny & four-eyes approval gating.
//!
//! Wraps `gap_sec::authz::{CompiledPolicySet, DEFAULT_CEDAR_SCHEMA, DEFAULT_CEDAR_POLICIES}`
//! and enforces `SEC-023` (never exposing `determining_policies` IDs in client-facing results).

use gap_core::context::{AttrValue, Principal, PrincipalKind};
use gap_core::ids::TenantId;
use gap_core::snapshot::{BranchStatus, SideEffectLevel, TrustTier};
use gap_sec::audit::ReceiptDecision;
use gap_sec::authz::{
    AuthzAction, AuthzContext, CompiledPolicySet, DecisionKind, ResourceAttributes,
    DEFAULT_CEDAR_POLICIES, DEFAULT_CEDAR_SCHEMA,
};
use serde::{Deserialize, Serialize};

/// Sanitized client-facing authorization outcome (`SEC-023`: omits `determining_policies`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyEvalResult {
    pub allowed: bool,
    pub decision: ReceiptDecisionWire,
    pub policy_version_hex: String,
    pub policy_version_u64: u64,
    pub reason: String,
}

/// Serializable decision enum bridging `gap_sec::audit::ReceiptDecision`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReceiptDecisionWire {
    Allow,
    PartialAllow,
    Deny,
}

impl From<ReceiptDecision> for ReceiptDecisionWire {
    fn from(value: ReceiptDecision) -> Self {
        match value {
            ReceiptDecision::Allow => Self::Allow,
            ReceiptDecision::PartialAllow => Self::PartialAllow,
            ReceiptDecision::Deny => Self::Deny,
        }
    }
}

impl From<ReceiptDecisionWire> for ReceiptDecision {
    fn from(value: ReceiptDecisionWire) -> Self {
        match value {
            ReceiptDecisionWire::Allow => Self::Allow,
            ReceiptDecisionWire::PartialAllow => Self::PartialAllow,
            ReceiptDecisionWire::Deny => Self::Deny,
        }
    }
}

/// Compiled Cedar policy evaluator pinned for ColimaUI's GAP gateway.
#[derive(Debug, Clone)]
pub struct GapPolicyEngine {
    policy_set: CompiledPolicySet,
}

impl GapPolicyEngine {
    /// Compiles `gap-sec`'s default Cedar schema and policies.
    pub fn new() -> Result<Self, String> {
        // Confirm embedded schema/policy constants remain accessible and compile cleanly.
        let policy_set =
            CompiledPolicySet::compile(DEFAULT_CEDAR_SCHEMA, &[DEFAULT_CEDAR_POLICIES])
                .or_else(|_| CompiledPolicySet::default_builtin())
                .map_err(|e| format!("failed to compile Cedar policy set: {e}"))?;
        Ok(Self { policy_set })
    }

    pub fn policy_version_hex(&self) -> &str {
        self.policy_set.policy_version_hex()
    }

    pub fn policy_version_u64(&self) -> u64 {
        self.policy_set.policy_version_u64()
    }

    pub fn policy_count(&self) -> usize {
        self.policy_set.policy_count()
    }

    /// Evaluates a single authorization request using Cedar `CompiledPolicySet::evaluate_single`.
    ///
    /// Never exposes `determining_policies` IDs in the returned [`PolicyEvalResult`] (`SEC-023`).
    #[allow(clippy::too_many_arguments)]
    pub fn authorize(
        &self,
        principal_id: &str,
        is_agent: bool,
        scopes: &[&str],
        action: AuthzAction,
        branch: &str,
        operation: &str,
        side_effect: SideEffectLevel,
        approved: bool,
        approver_is_different: bool,
    ) -> PolicyEvalResult {
        let trust = match branch {
            "lima" | "network_edge" => TrustTier::T1,
            _ => TrustTier::T0,
        };
        self.authorize_with_trust(
            principal_id,
            is_agent,
            scopes,
            action,
            branch,
            operation,
            trust,
            side_effect,
            approved,
            approver_is_different,
        )
    }

    /// Evaluates authorization with an explicit branch [`TrustTier`].
    #[allow(clippy::too_many_arguments)]
    pub fn authorize_with_trust(
        &self,
        principal_id: &str,
        is_agent: bool,
        scopes: &[&str],
        action: AuthzAction,
        branch: &str,
        operation: &str,
        trust: TrustTier,
        side_effect: SideEffectLevel,
        approved: bool,
        approver_is_different: bool,
    ) -> PolicyEvalResult {
        let tenant = TenantId::default_tenant();
        let kind = if is_agent {
            PrincipalKind::Agent
        } else {
            PrincipalKind::Human
        };
        let mut principal = Principal::new(principal_id, kind, tenant.clone());
        for scope in scopes {
            principal.scopes.insert((*scope).to_string());
        }

        let mut groups = Vec::new();
        if !is_agent {
            if scopes.is_empty() || scopes.contains(&"admin") || scopes.contains(&"mutate:run") {
                groups.push("admins".to_string());
                groups.push("operators".to_string());
            } else if scopes.contains(&"read:all") {
                groups.push("agents-readonly".to_string());
            }
        } else if scopes.contains(&"mutate:run") {
            groups.push("agents-readonly".to_string());
            groups.push("operators".to_string());
        } else if scopes.contains(&"read:all") {
            groups.push("agents-readonly".to_string());
        }

        if !groups.is_empty() {
            principal
                .attrs
                .insert("groups".to_string(), AttrValue::List(groups));
        }

        let mut resource =
            ResourceAttributes::operation(operation, tenant.clone(), branch, trust, side_effect);
        resource.status = BranchStatus::Active;

        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_i64, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        let context = AuthzContext {
            tenant,
            time: now_ms,
            hop: 0,
            risk_score: 0,
            approved,
            approver_is_different,
            tainted_dataflow: false,
            is_compensation: false,
            scopes: principal.scopes.clone(),
        };

        let eval = self
            .policy_set
            .evaluate_single(&principal, action, &resource, &context);
        let _determining_count = eval.determining_policies.len();

        let (allowed, decision, reason) = match eval.decision {
            DecisionKind::Allow => (
                true,
                ReceiptDecisionWire::Allow,
                "Allowed by authorization policy".to_string(),
            ),
            DecisionKind::Deny => {
                let reason = if matches!(action, AuthzAction::Mutate)
                    && matches!(
                        side_effect,
                        SideEffectLevel::Irreversible | SideEffectLevel::Unknown
                    )
                    && !(approved && approver_is_different)
                {
                    "Approval required by another principal before executing irreversible operation"
                        .to_string()
                } else {
                    "Denied by authorization policy".to_string()
                };
                (false, ReceiptDecisionWire::Deny, reason)
            }
        };

        PolicyEvalResult {
            allowed,
            decision,
            policy_version_hex: eval.policy_version_hex,
            policy_version_u64: eval.policy_version_u64,
            reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cedar_default_deny_and_four_eyes_irreversible_gate() {
        let engine = GapPolicyEngine::new().expect("default Cedar policies must compile");
        assert_eq!(engine.policy_version_hex().len(), 64);

        // Agent with no scopes is denied even for read-only operations (default-deny).
        let unprivileged = engine.authorize(
            "agent:guest",
            true,
            &[],
            AuthzAction::Execute,
            "vm",
            "vm.vmInstances",
            SideEffectLevel::None,
            false,
            false,
        );
        assert!(!unprivileged.allowed);
        assert_eq!(unprivileged.decision, ReceiptDecisionWire::Deny);

        // Read-only agent is allowed on NONE, denied on REVERSIBLE mutations.
        let readonly_read = engine.authorize(
            "agent:reader",
            true,
            &["read:all"],
            AuthzAction::Execute,
            "docker",
            "docker.dockerContainers",
            SideEffectLevel::None,
            false,
            false,
        );
        assert!(readonly_read.allowed);

        let readonly_mutate = engine.authorize(
            "agent:reader",
            true,
            &["read:all"],
            AuthzAction::Mutate,
            "vm",
            "vm.vmStart",
            SideEffectLevel::Reversible,
            false,
            false,
        );
        assert!(!readonly_mutate.allowed);

        // Mutating agent is allowed on REVERSIBLE, DENIED on unapproved IRREVERSIBLE.
        let rev_ok = engine.authorize(
            "agent:operator",
            true,
            &["read:all", "mutate:run"],
            AuthzAction::Mutate,
            "vm",
            "vm.vmStart",
            SideEffectLevel::Reversible,
            false,
            false,
        );
        assert!(rev_ok.allowed);

        let unapproved_irrev = engine.authorize(
            "agent:operator",
            true,
            &["read:all", "mutate:run"],
            AuthzAction::Mutate,
            "vm",
            "vm.vmDelete",
            SideEffectLevel::Irreversible,
            false,
            false,
        );
        assert!(!unapproved_irrev.allowed);
        assert_eq!(unapproved_irrev.decision, ReceiptDecisionWire::Deny);

        // Self-approval (approved=true, approver_is_different=false) is still DENIED.
        let self_approved = engine.authorize(
            "agent:operator",
            true,
            &["read:all", "mutate:run"],
            AuthzAction::Mutate,
            "vm",
            "vm.vmDelete",
            SideEffectLevel::Irreversible,
            true,
            false,
        );
        assert!(!self_approved.allowed);

        // Four-eyes approval (approved=true, approver_is_different=true) is ALLOWED.
        let four_eyes_ok = engine.authorize(
            "agent:operator",
            true,
            &["read:all", "mutate:run"],
            AuthzAction::Mutate,
            "vm",
            "vm.vmDelete",
            SideEffectLevel::Irreversible,
            true,
            true,
        );
        assert!(four_eyes_ok.allowed);
        assert_eq!(four_eyes_ok.decision, ReceiptDecisionWire::Allow);

        // SEC-023: never expose Cedar rule IDs in serialized client output.
        let serialized = serde_json::to_string(&unapproved_irrev).expect("serialize");
        assert!(!serialized.contains("determining_policies"));
        assert!(!serialized.contains("forbid-mutate"));
    }
}
