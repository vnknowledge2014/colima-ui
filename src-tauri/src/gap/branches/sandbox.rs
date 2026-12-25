//! `sandbox` NGC branch (`TrustTier::T0`): Git-backed AI coding sandboxes,
//! unified diff/patch export & clean host-repo application, and Scoped MCP configs.

use gap_core::error::{NgcErrorCode, NgcErrorInfo};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, Event, MutateRequest, MutateResponse, QueryRequest,
    QueryResponse, SideEffectHint, SubscribeRequest,
};
use serde_json::Value;

use super::{
    BranchOpSpec, MutationCache, arg_bool, arg_opt_str, arg_req_str, arg_str, arg_vec_str,
    build_describe_response, extract_raw_map, normalize_branch_op, payload_map, query_one,
    to_ngc_err,
};
use crate::commands::sandbox;

pub(crate) const TYPES_SDL: &str = r#"
type SandboxPayload {
  ok: Boolean!
  data: JSON
}
"#;

pub(crate) const OPS: &[BranchOpSpec] = &[
    // Queries
    BranchOpSpec::query(
        "sandboxList",
        "SandboxPayload!",
        "List isolated Git-backed AI coding sandboxes and live container statuses.",
    ),
    BranchOpSpec::query(
        "sandboxBranches",
        "SandboxPayload!",
        "List local Git branches and HEAD commit for a target repository.",
    ),
    BranchOpSpec::query(
        "sandboxDiff",
        "SandboxPayload!",
        "Compute unified diff and line statistics inside a sandbox workspace.",
    )
    .with_schema(r#"{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}"#)
    .with_example("Inspect diff for agent-fix sandbox", "{ sandboxDiff(input: { name: \"agent-fix\" }) { ok data } }"),
    BranchOpSpec::query(
        "sandboxMcpConfig",
        "SandboxPayload!",
        "Generate a Scoped MCP JSON configuration pinned to a single sandbox or repository.",
    ),
    // Mutations
    BranchOpSpec::mutation(
        "sandboxCreate",
        SideEffectHint::SeNone,
        "SandboxPayload!",
        "Create an isolated Git archive sandbox workspace and hardened container.",
    )
    .with_schema(r#"{"type":"object","properties":{"name":{"type":"string"},"repoPath":{"type":"string"},"gitRef":{"type":"string"},"baseImage":{"type":"string"},"allowNetwork":{"type":"boolean"}},"required":["name","repoPath"]}"#)
    .with_example("Create an isolated coding sandbox", "mutation { sandboxCreate(input: { name: \"agent-fix\", repoPath: \".\", gitRef: \"HEAD\" }) { ok data } }"),
    BranchOpSpec::mutation(
        "sandboxExec",
        SideEffectHint::SeNone,
        "SandboxPayload!",
        "Run a fixed-argv command inside a sandbox container mounted at /workspace.",
    ),
    BranchOpSpec::mutation(
        "sandboxExportPatch",
        SideEffectHint::SeNone,
        "SandboxPayload!",
        "Export a bounded unified Git patch and SHA-256 digest from a sandbox workspace.",
    ),
    BranchOpSpec::mutation(
        "sandboxApplyPatch",
        SideEffectHint::SeNone,
        "SandboxPayload!",
        "Dry-run check or cleanly apply a sandbox unified patch onto its host repository.",
    ),
    BranchOpSpec::mutation(
        "sandboxRemove",
        SideEffectHint::SeIrreversible,
        "SandboxPayload!",
        "Permanently remove a sandbox container and its isolated workspace directory.",
    )
    .with_schema(r#"{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}"#),
];

#[derive(Debug, Default)]
pub struct SandboxConnector {
    cache: MutationCache,
}

impl SandboxConnector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Connector for SandboxConnector {
    async fn describe(&self, req: DescribeRequest, _scope: CallScope) -> NgcResult<DescribeResponse> {
        Ok(build_describe_response(
            &req,
            "sandbox",
            TYPES_SDL,
            OPS,
            &["Sandbox", "GitBranch", "SandboxPatch", "ScopedMcpConfig"],
            &["CLONED_FROM", "MOUNTS_WORKSPACE", "APPLIES_PATCH_TO"],
            "Git-backed AI coding sandboxes, patch export/apply & Scoped MCP",
        ))
    }

    async fn query(&self, req: QueryRequest, _scope: CallScope) -> NgcResult<BoxStream<QueryResponse>> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let op = normalize_branch_op("sandbox", &req.operation);
        let data: Value = match op {
            "sandboxList" => serde_json::to_value(
                sandbox::sandbox_list().await.map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "sandboxBranches" => {
                let repo = arg_req_str(&raw, &["repo", "repoPath", "repo_path"], "repo")?;
                serde_json::to_value(
                    sandbox::sandbox_branches(&repo).await.map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "sandboxDiff" => {
                let id = arg_req_str(&raw, &["id", "sandboxId", "sandbox_id"], "id")?;
                serde_json::to_value(
                    sandbox::sandbox_diff(&id).await.map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "sandboxMcpConfig" => {
                let scope = arg_str(&raw, &["scope"], "sandbox");
                let target = arg_req_str(&raw, &["target", "id", "repo"], "target")?;
                serde_json::to_value(
                    sandbox::sandbox_mcp_config(&scope, &target)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            other => {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("Unknown sandbox query operation: {other}"),
                ));
            }
        };
        Ok(query_one(payload_map(data)?))
    }

    async fn mutate(&self, req: MutateRequest, _scope: CallScope) -> NgcResult<MutateResponse> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let raw_owned = raw.clone();
        let op = normalize_branch_op("sandbox", &req.operation).to_owned();

        self.cache
            .run_idempotent("sandbox", &req, &raw, move || async move {
                let raw = raw_owned;
                let data: Value = match op.as_str() {
                    "sandboxCreate" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let repo = arg_req_str(&raw, &["repo", "repoPath", "repo_path"], "repo")?;
                        let reference =
                            arg_opt_str(&raw, &["reference", "branch", "ref"]).map(str::to_owned);
                        let image = arg_opt_str(&raw, &["image"]).map(str::to_owned);
                        let allow_network =
                            arg_bool(&raw, &["allowNetwork", "allow_network"], false);
                        let workspace_only =
                            arg_bool(&raw, &["workspaceOnly", "workspace_only"], false);
                        serde_json::to_value(
                            sandbox::sandbox_create(
                                name,
                                repo,
                                reference,
                                image,
                                allow_network,
                                workspace_only,
                            )
                            .await
                            .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "sandboxExec" => {
                        let id = arg_req_str(&raw, &["id", "sandboxId", "sandbox_id"], "id")?;
                        let argv = arg_vec_str(&raw, &["argv", "cmd", "command"]);
                        serde_json::to_value(
                            sandbox::sandbox_exec(&id, argv).await.map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "sandboxExportPatch" => {
                        let id = arg_req_str(&raw, &["id", "sandboxId", "sandbox_id"], "id")?;
                        let output_path =
                            arg_opt_str(&raw, &["outputPath", "output_path", "output"]);
                        serde_json::to_value(
                            sandbox::sandbox_export_patch(&id, output_path)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "sandboxApplyPatch" => {
                        let id = arg_req_str(&raw, &["id", "sandboxId", "sandbox_id"], "id")?;
                        let repo = arg_opt_str(&raw, &["repo", "repoPath", "repo_path"]);
                        let dry_run = arg_bool(&raw, &["dryRun", "dry_run"], true);
                        serde_json::to_value(
                            sandbox::sandbox_apply_patch(&id, repo, dry_run)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "sandboxRemove" => {
                        let id = arg_req_str(&raw, &["id", "sandboxId", "sandbox_id"], "id")?;
                        sandbox::sandbox_remove(&id).await.map_err(to_ngc_err)?
                    }
                    other => {
                        return Err(NgcErrorInfo::new(
                            NgcErrorCode::NotFound,
                            format!("Unknown sandbox mutation operation: {other}"),
                        ));
                    }
                };
                payload_map(data)
            })
            .await
    }

    async fn subscribe(&self, req: SubscribeRequest, _scope: CallScope) -> NgcResult<BoxStream<Event>> {
        Err(NgcErrorInfo::new(
            NgcErrorCode::NotFound,
            format!("sandbox branch does not expose subscription `{}`", req.operation),
        ))
    }
}
