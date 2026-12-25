//! `net` NGC branch (`TrustTier::T1`): Local Domains (`*.colima.localhost`),
//! Constrained Root CA, and metered Public Share Tunnels (`cloudflared` / `tailscale`).

use gap_core::error::NgcErrorInfo;
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, MutateRequest, MutateResponse, QueryRequest, QueryResponse,
    SideEffectHint,
};
use serde_json::Value;

use super::{
    BranchOpSpec, MutationCache, arg_opt_str, arg_req_str, arg_u16, build_describe_response,
    deserialize_input, extract_input, extract_raw_map, normalize_branch_op, payload_map, query_one,
    to_ngc_err,
};
use crate::commands::{local_domains, share_tunnel};

pub(crate) const TYPES_SDL: &str = r#"
type NetPayload {
  ok: Boolean!
  data: JSON
}
"#;

pub(crate) const OPS: &[BranchOpSpec] = &[
    BranchOpSpec::query("localDomainsStatus", "NetPayload!", "Inspect *.colima.localhost HTTP/HTTPS proxy status."),
    BranchOpSpec::query("localDomainsList", "NetPayload!", "List discovered *.colima.localhost container proxy routes."),
    BranchOpSpec::query("localCaStatus", "NetPayload!", "Inspect Constrained Local Root CA trust status."),
    BranchOpSpec::query("shareProviders", "NetPayload!", "Detect installed public tunnel providers (cloudflared, tailscale)."),
    BranchOpSpec::query("shareList", "NetPayload!", "List active metered public share tunnels."),
    BranchOpSpec::mutation_reversible("localDomainsStart", "localDomainsStop", "NetPayload!", "Start the *.colima.localhost reverse proxy."),
    BranchOpSpec::mutation("localDomainsStop", SideEffectHint::SeNone, "NetPayload!", "Stop the *.colima.localhost reverse proxy."),
    BranchOpSpec::mutation("localDomainsRefresh", SideEffectHint::SeNone, "NetPayload!", "Refresh *.colima.localhost container routing table."),
    BranchOpSpec::mutation("localCaInit", SideEffectHint::SeNone, "NetPayload!", "Initialize constrained *.colima.localhost root CA."),
    BranchOpSpec::mutation("localCaInstall", SideEffectHint::SeNone, "NetPayload!", "Install *.colima.localhost root CA into macOS trust store."),
    BranchOpSpec::mutation("localCaUninstall", SideEffectHint::SeIrreversible, "NetPayload!", "Uninstall *.colima.localhost root CA from trust store."),
    BranchOpSpec::mutation_reversible("shareStart", "shareStop", "NetPayload!", "Start a metered public share tunnel for a container port.")
        .with_schema(r#"{"type":"object","properties":{"provider":{"type":"string","enum":["cloudflared","tailscale"]},"port":{"type":"integer","minimum":1,"maximum":65535}},"required":["port"]}"#)
        .with_example("Share port 3000 via cloudflared", "mutation { shareStart(input: { provider: \"cloudflared\", port: 3000 }) { ok data } }"),
    BranchOpSpec::mutation("shareStop", SideEffectHint::SeNone, "NetPayload!", "Stop a running public share tunnel.")
        .with_schema(r#"{"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}"#),
];

#[derive(Debug, Default)]
pub struct NetConnector {
    cache: MutationCache,
}

impl NetConnector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Connector for NetConnector {
    async fn describe(&self, req: DescribeRequest, _scope: CallScope) -> NgcResult<DescribeResponse> {
        Ok(build_describe_response(
            &req,
            "net",
            TYPES_SDL,
            OPS,
            &["DomainRoute", "LocalCA", "ShareTunnel"],
            &["ROUTES_TO", "EXPOSES", "TRUSTED_BY"],
            "Local .localhost domains, constrained TLS CA, and share tunnels",
        ))
    }

    async fn query(&self, req: QueryRequest, _scope: CallScope) -> NgcResult<BoxStream<QueryResponse>> {
        let op = normalize_branch_op("net", &req.operation);
        let val: Value = match op {
            "localDomainsStatus" => {
                serde_json::to_value(local_domains::get_local_domains_status().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "localDomainsList" => {
                serde_json::to_value(local_domains::list_local_domains().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "localCaStatus" => {
                serde_json::to_value(local_domains::get_local_ca_status().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "shareProviders" => {
                serde_json::to_value(share_tunnel::detect_share_providers().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "shareList" => {
                serde_json::to_value(share_tunnel::list_share_tunnels().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            other => {
                return Err(NgcErrorInfo::new(
                    gap_core::error::NgcErrorCode::NotFound,
                    format!("Unknown net query operation: {other}"),
                ));
            }
        };
        Ok(query_one(payload_map(val)?))
    }

    async fn mutate(&self, req: MutateRequest, _scope: CallScope) -> NgcResult<MutateResponse> {
        let input = extract_input(req.arguments.as_ref());
        let raw = extract_raw_map(req.arguments.as_ref());
        let input_owned = input;
        let raw_owned = raw.clone();
        let op = normalize_branch_op("net", &req.operation).to_owned();

        self.cache
            .run_idempotent("net", &req, &raw, move || async move {
                let input = input_owned;
                let raw = raw_owned;
                let data: Value = match op.as_str() {
                    "localDomainsStart" => {
                        let http_port = arg_u16(&raw, &["httpPort", "http_port"]);
                        let https_port = arg_u16(&raw, &["httpsPort", "https_port"]);
                        let tls_enabled = input
                            .get("tlsEnabled")
                            .or_else(|| input.get("tls_enabled"))
                            .and_then(Value::as_bool);
                        serde_json::to_value(
                            local_domains::start_local_domains_proxy(http_port, https_port, tls_enabled)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "localDomainsStop" => serde_json::to_value(
                        local_domains::stop_local_domains_proxy().await.map_err(to_ngc_err)?,
                    )
                    .map_err(to_ngc_err)?,
                    "localDomainsRefresh" => serde_json::to_value(
                        local_domains::refresh_local_domains().await.map_err(to_ngc_err)?,
                    )
                    .map_err(to_ngc_err)?,
                    "localCaInit" => {
                        serde_json::to_value(local_domains::init_local_ca().await.map_err(to_ngc_err)?)
                            .map_err(to_ngc_err)?
                    }
                    "localCaInstall" => serde_json::to_value(
                        local_domains::install_local_ca().await.map_err(to_ngc_err)?,
                    )
                    .map_err(to_ngc_err)?,
                    "localCaUninstall" => serde_json::to_value(
                        local_domains::uninstall_local_ca().await.map_err(to_ngc_err)?,
                    )
                    .map_err(to_ngc_err)?,
                    "shareStart" => {
                        #[derive(serde::Deserialize)]
                        #[serde(rename_all = "camelCase")]
                        struct StartShareInput {
                            provider: share_tunnel::ShareProviderKind,
                            #[serde(alias = "container_id")]
                            container_id: String,
                            #[serde(default, alias = "container_name")]
                            container_name: String,
                            #[serde(alias = "target_port")]
                            target_port: u16,
                        }
                        let args: StartShareInput = deserialize_input(&raw)?;
                        serde_json::to_value(
                            share_tunnel::start_share_tunnel(
                                args.provider,
                                args.container_id,
                                args.container_name,
                                args.target_port,
                            )
                            .await
                            .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "shareStop" => {
                        let tunnel_id = arg_opt_str(&raw, &["tunnelId", "tunnel_id", "id"])
                            .map_or_else(
                                || {
                                    arg_req_str(&raw, &["tunnelId", "tunnel_id", "id"], "tunnelId")
                                        .unwrap_or_default()
                                },
                                str::to_owned,
                            );
                        if tunnel_id.is_empty() {
                            return Err(to_ngc_err("Missing required field `tunnelId`"));
                        }
                        serde_json::to_value(
                            share_tunnel::stop_share_tunnel(tunnel_id).await.map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    other => {
                        return Err(NgcErrorInfo::new(
                            gap_core::error::NgcErrorCode::NotFound,
                            format!("Unknown net mutation operation: {other}"),
                        ));
                    }
                };
                payload_map(data)
            })
            .await
    }
}
