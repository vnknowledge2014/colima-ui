use axum::{
    extract::Query,
    http::StatusCode,
    response::Json,
};

use crate::api_server::*;
use crate::commands::containers;
use crate::routes::payloads::*;

/// List containers — delegates to Tauri command (CLI fallback path, no Bollard)
pub async fn api_list_containers(
    Query(q): Query<ContainerQuery>,
) -> (StatusCode, Json<ApiResponse<Vec<serde_json::Value>>>) {
    let all = q.all;
    match containers::list_containers_cli(all).await {
        Ok(list) => ok(list),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_start_container(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::start_container(q.container_id).await {
        Ok(msg) => ok(msg),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_stop_container(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::stop_container(q.container_id).await {
        Ok(msg) => ok(msg),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_restart_container(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::restart_container(q.container_id).await {
        Ok(msg) => ok(msg),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_remove_container(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::remove_container(q.container_id, q.force).await {
        Ok(msg) => ok(msg),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_container_logs(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::container_logs(q.container_id, q.lines).await {
        Ok(logs) => ok(logs),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_inspect_container(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::inspect_container(q.container_id).await {
        Ok(info) => ok(info),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_container_stats(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::container_stats(q.container_id).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_all_container_stats() -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::all_container_stats().await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_container_top(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::container_top(q.container_id).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_container_exec(
    Json(body): Json<ContainerExecBody>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    // Validation now happens inside command function
    match containers::container_exec(body.container_id, body.command).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_run_container(
    Json(body): Json<RunContainerBody>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    // Validation now happens inside command function
    match containers::run_container(
        body.image,
        body.name,
        body.ports,
        body.env_vars,
        body.volumes,
        body.detach,
        body.remove_on_exit,
        body.extra_args,
    )
    .await
    {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_rename_container(
    Json(body): Json<RenameContainerBody>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::rename_container(body.container_id, body.new_name).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_pause_container(
    Query(q): Query<ContainerIdQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::pause_container(q.container_id).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_unpause_container(
    Query(q): Query<OptionalContainerIdQuery>,
    body: axum::body::Bytes,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let from_query = q
        .container_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let container_id = match from_query {
        Some(id) => id,
        None => {
            if body.is_empty() {
                return err("Missing containerId".to_string());
            }
            match serde_json::from_slice::<OptionalContainerIdBody>(&body) {
                Ok(parsed) => match parsed
                    .container_id
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                {
                    Some(id) => id,
                    None => return err("Missing containerId".to_string()),
                },
                Err(e) => return err(format!("Invalid unpause payload: {}", e)),
            }
        }
    };
    match containers::unpause_container(container_id).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}

#[derive(serde::Deserialize)]
pub struct ContainerDiagnoseQuery {
    #[serde(alias = "containerId", alias = "id")]
    pub container_id: String,
}

pub async fn api_diagnose_container(
    Query(q): Query<ContainerDiagnoseQuery>,
) -> (StatusCode, Json<ApiResponse<crate::commands::container_diagnose::StoppedDiagnosis>>) {
    match crate::commands::container_diagnose::diagnose_stopped_container(q.container_id).await {
        Ok(diag) => ok(diag),
        Err(e) => err(e),
    }
}

#[derive(serde::Deserialize)]
pub struct ImageNeedsQuery {
    #[serde(alias = "imageName")]
    pub image: String,
}

pub async fn api_inspect_image_needs(
    Query(q): Query<ImageNeedsQuery>,
) -> (StatusCode, Json<ApiResponse<crate::commands::image_needs::ImageNeedsReport>>) {
    match crate::commands::image_needs::inspect_image_needs(q.image).await {
        Ok(report) => ok(report),
        Err(e) => err(e),
    }
}
