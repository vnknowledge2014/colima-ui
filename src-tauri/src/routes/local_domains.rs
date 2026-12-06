use axum::{body::Bytes, http::StatusCode, response::Json};
use serde::Deserialize;

use crate::api_server::*;
use crate::commands::local_domains;
use crate::commands::local_tls::CaStatus;

#[derive(Deserialize, Default)]
pub struct StartLocalDomainsBody {
    #[serde(default, alias = "httpPort")]
    pub http_port: Option<u16>,
    #[serde(default, alias = "httpsPort")]
    pub https_port: Option<u16>,
    #[serde(default, alias = "tlsEnabled")]
    pub tls_enabled: Option<bool>,
}

pub async fn api_local_domains_status(
) -> (StatusCode, Json<ApiResponse<local_domains::LocalDomainsStatus>>) {
    match local_domains::get_local_domains_status().await {
        Ok(status) => ok(status),
        Err(e) => err(e),
    }
}

pub async fn api_local_domains_list(
) -> (StatusCode, Json<ApiResponse<Vec<local_domains::DomainRoute>>>) {
    match local_domains::list_local_domains().await {
        Ok(routes) => ok(routes),
        Err(e) => err(e),
    }
}

pub async fn api_local_domains_start(
    body: Bytes,
) -> (StatusCode, Json<ApiResponse<local_domains::LocalDomainsStatus>>) {
    let parsed: StartLocalDomainsBody = if body.is_empty() {
        StartLocalDomainsBody::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiResponse {
                        success: false,
                        data: None,
                        error: Some(crate::error::ColimaError::from(format!(
                            "Invalid start proxy payload: {e}"
                        ))),
                    }),
                );
            }
        }
    };
    match local_domains::start_local_domains_proxy(
        parsed.http_port,
        parsed.https_port,
        parsed.tls_enabled,
    )
    .await
    {
        Ok(status) => ok(status),
        Err(e) => err(e),
    }
}

pub async fn api_local_domains_stop(
) -> (StatusCode, Json<ApiResponse<local_domains::LocalDomainsStatus>>) {
    match local_domains::stop_local_domains_proxy().await {
        Ok(status) => ok(status),
        Err(e) => err(e),
    }
}

pub async fn api_local_domains_refresh(
) -> (StatusCode, Json<ApiResponse<Vec<local_domains::DomainRoute>>>) {
    match local_domains::refresh_local_domains().await {
        Ok(routes) => ok(routes),
        Err(e) => err(e),
    }
}

pub async fn api_local_ca_status() -> (StatusCode, Json<ApiResponse<CaStatus>>) {
    match local_domains::get_local_ca_status().await {
        Ok(status) => ok(status),
        Err(e) => err(e),
    }
}

pub async fn api_local_ca_init() -> (StatusCode, Json<ApiResponse<CaStatus>>) {
    match local_domains::init_local_ca().await {
        Ok(status) => ok(status),
        Err(e) => err(e),
    }
}

pub async fn api_local_ca_install() -> (StatusCode, Json<ApiResponse<CaStatus>>) {
    match local_domains::install_local_ca().await {
        Ok(status) => ok(status),
        Err(e) => err(e),
    }
}

pub async fn api_local_ca_uninstall() -> (StatusCode, Json<ApiResponse<CaStatus>>) {
    match local_domains::uninstall_local_ca().await {
        Ok(status) => ok(status),
        Err(e) => err(e),
    }
}
