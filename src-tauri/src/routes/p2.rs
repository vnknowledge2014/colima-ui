use axum::{extract::Query, http::StatusCode, response::Json};
use serde::Deserialize;

use crate::api_server::{err, ok, ApiResponse};
use crate::commands::{container_fs, file_watch_bridge, secret_store, share_tunnel};
use crate::tls_roots::{self, TlsTrustSummary};

fn map_res<T: serde::Serialize>(res: Result<T, String>) -> (StatusCode, Json<ApiResponse<T>>) {
    match res {
        Ok(v) => ok(v),
        Err(e) => err(e),
    }
}

// ---------------------------------------------------------------------------
// P2.1: Merged TLS Trust Store
// ---------------------------------------------------------------------------

pub async fn api_tls_status() -> (StatusCode, Json<ApiResponse<TlsTrustSummary>>) {
    map_res(tls_roots::get_tls_trust_status().await)
}

// ---------------------------------------------------------------------------
// P2.2: OS Keychain Secret Storage
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct SaveSecretBody {
    pub provider: String,
    #[serde(alias = "apiKey")]
    pub api_key: String,
}

#[derive(Deserialize)]
pub struct DeleteSecretBody {
    pub provider: String,
}

pub async fn api_secrets_status(
) -> (StatusCode, Json<ApiResponse<secret_store::SecretStorageStatus>>) {
    map_res(secret_store::get_secret_storage_status().await)
}

pub async fn api_secrets_save(
    Json(body): Json<SaveSecretBody>,
) -> (StatusCode, Json<ApiResponse<secret_store::SecretStorageStatus>>) {
    map_res(secret_store::save_ai_secret(body.provider, body.api_key).await)
}

pub async fn api_secrets_delete(
    Json(body): Json<DeleteSecretBody>,
) -> (StatusCode, Json<ApiResponse<secret_store::SecretStorageStatus>>) {
    map_res(secret_store::delete_ai_secret(body.provider).await)
}

pub async fn api_secrets_migrate(
) -> (StatusCode, Json<ApiResponse<secret_store::SecretStorageStatus>>) {
    map_res(secret_store::migrate_ai_secrets_to_keychain().await)
}

// ---------------------------------------------------------------------------
// P2.3: Public Share Tunnels
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct StartShareTunnelBody {
    pub provider: share_tunnel::ShareProviderKind,
    #[serde(alias = "containerId")]
    pub container_id: String,
    #[serde(default, alias = "containerName")]
    pub container_name: String,
    #[serde(alias = "targetPort")]
    pub target_port: u16,
}

#[derive(Deserialize)]
pub struct StopShareTunnelBody {
    #[serde(alias = "tunnelId")]
    pub tunnel_id: String,
}

pub async fn api_share_providers(
) -> (StatusCode, Json<ApiResponse<Vec<share_tunnel::ShareProviderInfo>>>) {
    map_res(share_tunnel::detect_share_providers().await)
}

pub async fn api_share_list(
) -> (StatusCode, Json<ApiResponse<Vec<share_tunnel::ShareTunnelInfo>>>) {
    map_res(share_tunnel::list_share_tunnels().await)
}

pub async fn api_share_start(
    Json(body): Json<StartShareTunnelBody>,
) -> (StatusCode, Json<ApiResponse<share_tunnel::ShareTunnelInfo>>) {
    map_res(
        share_tunnel::start_share_tunnel(
            body.provider,
            body.container_id,
            body.container_name,
            body.target_port,
        )
        .await,
    )
}

pub async fn api_share_stop(
    Json(body): Json<StopShareTunnelBody>,
) -> (StatusCode, Json<ApiResponse<share_tunnel::ShareTunnelInfo>>) {
    map_res(share_tunnel::stop_share_tunnel(body.tunnel_id).await)
}

// ---------------------------------------------------------------------------
// P2.4: Host File Watch Bridge
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ContainerIdQuery {
    #[serde(alias = "containerId")]
    pub container_id: String,
}

#[derive(Deserialize)]
pub struct StartWatchBridgeBody {
    #[serde(alias = "containerId")]
    pub container_id: String,
    #[serde(alias = "hostPath")]
    pub host_path: String,
    #[serde(alias = "guestPath")]
    pub guest_path: String,
}

#[derive(Deserialize)]
pub struct StopWatchBridgeBody {
    #[serde(alias = "bridgeId")]
    pub bridge_id: String,
}

pub async fn api_watch_detect_mounts(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<Vec<file_watch_bridge::BindMountInfo>>>) {
    map_res(file_watch_bridge::detect_container_bind_mounts(q.container_id).await)
}

pub async fn api_watch_list(
) -> (StatusCode, Json<ApiResponse<Vec<file_watch_bridge::WatchBridgeStatus>>>) {
    map_res(file_watch_bridge::list_file_watch_bridges().await)
}

pub async fn api_watch_start(
    Json(body): Json<StartWatchBridgeBody>,
) -> (StatusCode, Json<ApiResponse<file_watch_bridge::WatchBridgeStatus>>) {
    map_res(
        file_watch_bridge::start_file_watch_bridge(
            body.container_id,
            body.host_path,
            body.guest_path,
        )
        .await,
    )
}

pub async fn api_watch_stop(
    Json(body): Json<StopWatchBridgeBody>,
) -> (StatusCode, Json<ApiResponse<file_watch_bridge::WatchBridgeStatus>>) {
    map_res(file_watch_bridge::stop_file_watch_bridge(body.bridge_id).await)
}

// ---------------------------------------------------------------------------
// P2.4: Read-Only Container Filesystem Explorer & Finder View
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ContainerFsQuery {
    #[serde(alias = "containerId")]
    pub container_id: String,
    #[serde(default = "default_root_path")]
    pub path: String,
}

fn default_root_path() -> String {
    "/".to_string()
}

#[derive(Deserialize)]
pub struct OpenContainerFsBody {
    #[serde(alias = "containerId")]
    pub container_id: String,
    #[serde(default = "default_root_path")]
    pub subpath: String,
}

pub async fn api_container_fs_browse(
    Query(q): Query<ContainerFsQuery>,
) -> (StatusCode, Json<ApiResponse<Vec<container_fs::ContainerFsEntry>>>) {
    map_res(container_fs::browse_container_fs(q.container_id, q.path).await)
}

pub async fn api_container_fs_preview(
    Query(q): Query<ContainerFsQuery>,
) -> (StatusCode, Json<ApiResponse<container_fs::ContainerFilePreview>>) {
    map_res(container_fs::preview_container_file(q.container_id, q.path).await)
}

pub async fn api_container_fs_open(
    Json(body): Json<OpenContainerFsBody>,
) -> (StatusCode, Json<ApiResponse<container_fs::ReadOnlyFsView>>) {
    map_res(container_fs::open_container_fs_readonly(body.container_id, body.subpath).await)
}

pub async fn api_container_fs_cleanup() -> (StatusCode, Json<ApiResponse<usize>>) {
    map_res(container_fs::cleanup_container_fs_views().await)
}
