use axum::{
    extract::Query,
    http::StatusCode,
    response::Json,
};
use crate::api_server::*;
use crate::commands::compose;
use crate::commands::compose_autofix;
use crate::commands::compose_autofix_apply;
use crate::commands::compose_diagnose;
use crate::routes::payloads::*;

pub async fn api_list_compose() -> (StatusCode, Json<ApiResponse<Vec<compose::ComposeProject>>>) {
    match compose::list_compose_projects().await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_up(
    Json(body): Json<ComposeUpBody>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match compose::compose_up(body.project_dir, body.detach).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_down(
    Json(body): Json<ComposeProjectBody>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match compose::compose_down(body.project_name).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_restart(
    Json(body): Json<ComposeProjectBody>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match compose::compose_restart(body.project_name).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_stop(
    Json(body): Json<ComposeProjectBody>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match compose::compose_stop(body.project_name).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_start(
    Json(body): Json<ComposeProjectBody>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match compose::compose_start(body.project_name).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_logs(
    Query(q): Query<ComposeLogsQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match compose::compose_logs(q.project_name, q.lines).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_diagnose(
    Json(body): Json<ComposeDiagnoseBody>,
) -> (StatusCode, Json<ApiResponse<compose_diagnose::ComposeDiagnosis>>) {
    match compose_diagnose::compose_diagnose(body.file_path).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_autofix_propose(
    Json(body): Json<ComposeDiagnoseBody>,
) -> (StatusCode, Json<ApiResponse<compose_autofix::AutofixProposal>>) {
    match compose_autofix::compose_autofix_propose(body.file_path).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_autofix_apply(
    Json(body): Json<ComposeAutofixApplyBody>,
) -> (StatusCode, Json<ApiResponse<compose_autofix_apply::FixRecord>>) {
    match compose_autofix_apply::compose_autofix_apply(
        body.file_path,
        body.new_content,
        body.explanation,
        body.declared_removals,
    )
    .await
    {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_autofix_undo(
    Json(body): Json<ComposeAutofixUndoBody>,
) -> (StatusCode, Json<ApiResponse<compose_autofix_apply::FixRecord>>) {
    match compose_autofix_apply::compose_autofix_undo(body.fix_id).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_autofix_history(
) -> (StatusCode, Json<ApiResponse<Vec<compose_autofix_apply::FixRecord>>>) {
    match compose_autofix_apply::compose_autofix_history().await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_compose_ps(
    Query(q): Query<ComposePsQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match compose::compose_ps(q.project_name).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}

#[derive(serde::Deserialize)]
pub struct ComposeIntelBody {
    #[serde(alias = "projectName")]
    pub project_name: String,
    #[serde(alias = "configFiles", default)]
    pub config_files: Vec<String>,
}

pub async fn api_compose_intel(
    Json(body): Json<ComposeIntelBody>,
) -> (StatusCode, Json<ApiResponse<crate::commands::compose_intel::ComposeStackIntel>>) {
    match crate::commands::compose_intel::inspect_compose_stack_intel(
        body.project_name,
        body.config_files,
    )
    .await
    {
        Ok(intel) => ok(intel),
        Err(e) => err(e),
    }
}
