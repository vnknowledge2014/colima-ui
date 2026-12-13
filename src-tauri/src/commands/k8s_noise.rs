//! `kubectl` noise stripping and structured JSON boundary extraction (`Podbag P1`).
//!
//! Cloud exec credential plugins (GKE `gke-gcloud-auth-plugin`, AWS `eks get-token`,
//! OpenShift `oc`, klog verbosity warnings) frequently prepend warning lines to stdout/stderr
//! that otherwise break JSON parsing and obscure real error diagnostics.

/// Return `true` when a single output line is benign `kubectl`/klog/auth-plugin noise.
pub fn is_kubectl_noise_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with("WARNING:")
        || trimmed.starts_with("Warning:")
        || trimmed.starts_with("Flag --short has been deprecated")
        || trimmed.starts_with("Unable to use a TTY")
        || trimmed.starts_with("couldn't get current server API group list")
        || (trimmed.starts_with('I') || trimmed.starts_with('W')) && is_klog_prefix(trimmed)
        || trimmed.contains("gke-gcloud-auth-plugin") && trimmed.contains("WARNING")
    {
        return true;
    }
    false
}

fn is_klog_prefix(trimmed: &str) -> bool {
    // klog format: `[IW]MMDD HH:MM:SS.uuuuuu ...`
    let bytes = trimmed.as_bytes();
    bytes.len() >= 14
        && matches!(bytes[0], b'I' | b'W')
        && bytes[1..5].iter().all(u8::is_ascii_digit)
        && bytes[5] == b' '
        && bytes[8] == b':'
        && bytes[11] == b':'
}

/// Remove benign `kubectl`/klog/plugin warning lines while preserving meaningful content.
pub fn strip_kubectl_noise(raw: &str) -> String {
    let kept: Vec<&str> = raw
        .lines()
        .filter(|line| !is_kubectl_noise_line(line))
        .collect();
    kept.join("\n").trim().to_owned()
}

/// Extract the JSON object/array slice when leading warning/log lines precede JSON stdout.
pub fn extract_json_payload(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return trimmed;
    }
    for (idx, line) in raw.char_indices() {
        if (line == '{' || line == '[') && (idx == 0 || raw.as_bytes()[idx - 1] == b'\n') {
            return raw[idx..].trim();
        }
    }
    if let Some(pos) = raw.find('{').into_iter().chain(raw.find('[')).min() {
        return raw[pos..].trim();
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_klog_and_plugin_warnings_while_preserving_errors() {
        let noisy = "\
W1214 02:10:01.123456   12345 warnings.go:70] spec.template.spec.affinity: deprecated
WARNING: gke-gcloud-auth-plugin is deprecated, use gcloud components
Flag --short has been deprecated
Unable to use a TTY - input is not a terminal or the right kind of file
error: namespaces \"missing\" not found
";
        assert_eq!(
            strip_kubectl_noise(noisy),
            "error: namespaces \"missing\" not found"
        );
    }

    #[test]
    fn extracts_json_after_leading_auth_plugin_warnings() {
        let noisy_json = "\
WARNING: Using legacy kubeconfig auth provider
I1214 02:11:02.000100     999 loader.go:372] Config loaded from file
{\"apiVersion\":\"v1\",\"items\":[{\"metadata\":{\"name\":\"pod-1\"}}]}
";
        let payload = extract_json_payload(noisy_json);
        let parsed: serde_json::Value = serde_json::from_str(payload).expect("valid json");
        assert_eq!(parsed["items"][0]["metadata"]["name"], "pod-1");
    }
}
