use serde::{Deserialize, Serialize};

/// AI Model info from `colima model list`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiModel {
    pub name: String,
    pub size: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub parameters: String,
    #[serde(default)]
    pub quantization: String,
}

fn validate_runner(runner: &Option<String>) -> Result<(), String> {
    if let Some(ref r) = runner {
        if !r.is_empty() && !crate::validation::is_valid_resource_name(r) {
            return Err(format!("Invalid model runner: {:?}", r));
        }
    }
    Ok(())
}

fn validate_model_name(model_name: &str) -> Result<(), String> {
    if !crate::validation::is_valid_image_ref(model_name) {
        return Err(format!("Invalid model name: {:?}", model_name));
    }
    Ok(())
}

/// List available AI models
#[tauri::command]
pub async fn list_models(profile: String, runner: Option<String>) -> Result<Vec<AiModel>, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile)
        .map_err(crate::error::ColimaError::validation)?;
    validate_runner(&runner).map_err(crate::error::ColimaError::validation)?;

    crate::helpers::run_blocking(move || {
        let mut args = vec!["model".to_string(), "list".to_string()];
        if profile != "default" && !profile.is_empty() {
            args.push("--profile".to_string());
            args.push(profile);
        }
        if let Some(ref r) = runner {
            if !r.is_empty() {
                args.push("--runner".to_string());
                args.push(r.clone());
            }
        }

        let output = crate::commands::colima::colima_cmd()
            .args(&args)
            .output()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "'colima' is not installed. Install with: brew install colima".to_string()
                } else {
                    format!("Failed to list models: {}", e)
                }
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("not supported") || stderr.contains("not available") {
                return Ok(vec![]);
            }
            if stderr.contains("krunkit") || stderr.contains("vm-type") {
                return Err("GPU support requires krunkit. Install with: brew tap slp/krunkit && brew install krunkit\nThen restart: colima start --runtime docker --vm-type krunkit".to_string());
            }
            return Err(format!("colima model list failed: {}", stderr));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        if let Ok(models) = serde_json::from_str::<Vec<AiModel>>(&stdout) {
            return Ok(models);
        }

        let models: Vec<AiModel> = stdout
            .lines()
            .skip(1)
            .filter(|l| !l.trim().is_empty() && !l.starts_with("---"))
            .map(|line| {
                let parts: Vec<&str> = line.split_whitespace().collect();
                AiModel {
                    name: parts.first().unwrap_or(&"unknown").to_string(),
                    size: parts.get(1).unwrap_or(&"").to_string(),
                    format: parts.get(2).unwrap_or(&"").to_string(),
                    family: parts.get(3).unwrap_or(&"").to_string(),
                    parameters: parts.get(4).unwrap_or(&"").to_string(),
                    quantization: parts.get(5).unwrap_or(&"").to_string(),
                }
            })
            .collect();

        Ok(models)
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

/// Pull/download a model
#[tauri::command]
pub async fn pull_model(profile: String, model_name: String, runner: Option<String>) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile)
        .map_err(crate::error::ColimaError::validation)?;
    validate_model_name(&model_name).map_err(crate::error::ColimaError::validation)?;
    validate_runner(&runner).map_err(crate::error::ColimaError::validation)?;

    crate::helpers::run_blocking(move || {
        let mut args = vec!["model".to_string(), "pull".to_string()];
        if profile != "default" && !profile.is_empty() {
            args.push("--profile".to_string());
            args.push(profile);
        }
        if let Some(ref r) = runner {
            if !r.is_empty() {
                args.push("--runner".to_string());
                args.push(r.clone());
            }
        }
        args.push("--".to_string());
        args.push(model_name.clone());

        let output = crate::commands::colima::colima_cmd()
            .args(&args)
            .output()
            .map_err(|e| format!("Failed to pull model: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "model pull failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        Ok(format!("Model '{}' pulled successfully", model_name))
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

/// Serve a model
#[tauri::command]
pub async fn serve_model(profile: String, model_name: String, port: u16, runner: Option<String>) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile)
        .map_err(crate::error::ColimaError::validation)?;
    validate_model_name(&model_name).map_err(crate::error::ColimaError::validation)?;
    validate_runner(&runner).map_err(crate::error::ColimaError::validation)?;

    crate::helpers::run_blocking(move || {
        let mut args = vec![
            "model".to_string(),
            "serve".to_string(),
            "--port".to_string(),
            port.to_string(),
        ];
        if profile != "default" && !profile.is_empty() {
            args.push("--profile".to_string());
            args.push(profile);
        }
        if let Some(ref r) = runner {
            if !r.is_empty() {
                args.push("--runner".to_string());
                args.push(r.clone());
            }
        }
        args.push("--".to_string());
        args.push(model_name.clone());

        let output = crate::commands::colima::colima_cmd()
            .args(&args)
            .output()
            .map_err(|e| format!("Failed to serve model: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "model serve failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        Ok(format!("Model '{}' serving on port {}", model_name, port))
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

/// Delete a model
#[tauri::command]
pub async fn delete_model(profile: String, model_name: String, runner: Option<String>) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile)
        .map_err(crate::error::ColimaError::validation)?;
    validate_model_name(&model_name).map_err(crate::error::ColimaError::validation)?;
    validate_runner(&runner).map_err(crate::error::ColimaError::validation)?;

    crate::helpers::run_blocking(move || {
        let mut args = vec!["model".to_string(), "delete".to_string()];
        if profile != "default" && !profile.is_empty() {
            args.push("--profile".to_string());
            args.push(profile);
        }
        if let Some(ref r) = runner {
            if !r.is_empty() {
                args.push("--runner".to_string());
                args.push(r.clone());
            }
        }
        args.push("--".to_string());
        args.push(model_name.clone());

        let output = crate::commands::colima::colima_cmd()
            .args(&args)
            .output()
            .map_err(|e| format!("Failed to delete model: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "model delete failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        Ok(format!("Model '{}' deleted", model_name))
    })
    .await
    .map_err(crate::error::ColimaError::from)
}
