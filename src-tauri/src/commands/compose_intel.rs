//! Compose stack intelligence: service role classification, resolved config JSON
//! parsing (`docker compose config --format json`), and YAML fallback inspection.
//!
//! Used both by `compose_services::declared_services` (upgrading topology and
//! service discovery with full Compose interpolation/overrides when the CLI is
//! available) and by the `inspect_compose_stack_intel` Tauri/API command to
//! enrich Compose project views with role badges and dependency edges.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Upper bound on a compose YAML file read by the fallback parser.
const MAX_COMPOSE_BYTES: u64 = 2 * 1024 * 1024;

/// Tight wall-clock timeout for `docker compose ... config --format json`.
const COMPOSE_JSON_TIMEOUT: Duration = Duration::from_secs(5);

/// Semantic infrastructure role inferred for a Compose service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRole {
    Database,
    Cache,
    Queue,
    Proxy,
    Search,
    Monitoring,
    Storage,
    Frontend,
    Backend,
    AiMl,
    Worker,
    Other,
}

impl ServiceRole {
    /// Stable lowercase wire identifier for badges and filtering.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Database => "database",
            Self::Cache => "cache",
            Self::Queue => "queue",
            Self::Proxy => "proxy",
            Self::Search => "search",
            Self::Monitoring => "monitoring",
            Self::Storage => "storage",
            Self::Frontend => "frontend",
            Self::Backend => "backend",
            Self::AiMl => "ai_ml",
            Self::Worker => "worker",
            Self::Other => "other",
        }
    }
}

/// Enriched metadata for one service in a Compose stack.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComposeServiceIntel {
    pub name: String,
    pub image: String,
    pub role: ServiceRole,
    pub tech_label: String,
    pub depends_on: Vec<String>,
    pub ports: Vec<String>,
    pub volumes: Vec<String>,
    pub profiles: Vec<String>,
    /// `"docker-compose-json"` or `"yaml-fallback"`.
    pub resolved_via: String,
}

/// Directed `from -> to` dependency edge between two services in a stack.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComposeDependencyEdge {
    pub from: String,
    pub to: String,
}

/// Full stack intelligence payload returned by `inspect_compose_stack_intel`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComposeStackIntel {
    pub project_name: String,
    pub services: Vec<ComposeServiceIntel>,
    pub dependency_edges: Vec<ComposeDependencyEdge>,
    /// `"docker-compose-json"` or `"yaml-fallback"`.
    pub resolved_via: String,
    pub warnings: Vec<String>,
}

/// Strip digest and tag from an OCI image reference while keeping the repository path.
fn normalize_image_repo(image: &str) -> String {
    let trimmed = image.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return String::new();
    }
    let without_digest = trimmed.split('@').next().unwrap_or(&trimmed);
    // Only strip `:tag` if it appears after the final `/` (so `localhost:5000/pg` keeps port).
    match without_digest.rsplit_once('/') {
        Some((prefix, leaf)) => {
            let clean_leaf = leaf.split(':').next().unwrap_or(leaf);
            format!("{prefix}/{clean_leaf}")
        }
        None => without_digest
            .split(':')
            .next()
            .unwrap_or(without_digest)
            .to_string(),
    }
}

/// Check whether `haystack` contains `needle` as a token-bounded segment
/// (delimited by start/end, `/`, `-`, `_`, `.`, or digits at boundaries).
fn has_token(haystack: &str, needle: &str) -> bool {
    if haystack.is_empty() || needle.is_empty() {
        return false;
    }
    if haystack == needle {
        return true;
    }
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part == needle)
}

/// Extract container/target port numbers from compose port specifications.
fn extract_target_ports(ports: &[String]) -> Vec<u16> {
    let mut out = Vec::new();
    for spec in ports {
        let base = spec.split('/').next().unwrap_or(spec).trim();
        if base.is_empty() {
            continue;
        }
        // In `host_ip:published:target` or `published:target` or `target`,
        // the last colon-separated segment is the container target port.
        let last = base.rsplit(':').next().unwrap_or(base);
        let first_in_range = last.split('-').next().unwrap_or(last);
        if let Ok(port) = first_in_range.parse::<u16>() {
            out.push(port);
        }
    }
    out
}

/// Classify a Compose service's role and primary technology label from its
/// service name, container image, and published/exposed port mappings.
pub fn classify_service_role(name: &str, image: &str, ports: &[String]) -> (ServiceRole, String) {
    let repo = normalize_image_repo(image);
    let leaf = repo.rsplit('/').next().unwrap_or(&repo);
    let name_l = name.trim().to_ascii_lowercase();

    // Monitoring exporters (e.g. `prom/mysqld-exporter`, `redis_exporter`) must
    // match Monitoring before their target technology name matches Database/Cache.
    if leaf.contains("exporter") || repo.contains("exporter") {
        return (ServiceRole::Monitoring, "Metrics Exporter".to_string());
    }

    // Specific Monitoring / Observability (check sub-products like loki/tempo/promtail before grafana).
    const MONITORING_IMAGE_RULES: &[(&str, &str)] = &[
        ("prometheus", "Prometheus"),
        ("loki", "Loki"),
        ("promtail", "Promtail"),
        ("tempo", "Tempo"),
        ("jaeger", "Jaeger"),
        ("opentelemetry", "OpenTelemetry"),
        ("otel", "OpenTelemetry"),
        ("alertmanager", "Alertmanager"),
        ("zipkin", "Zipkin"),
        ("cadvisor", "cAdvisor"),
        ("victoriametrics", "VictoriaMetrics"),
        ("datadog", "Datadog"),
        ("sentry", "Sentry"),
        ("grafana", "Grafana"),
    ];
    for (pat, label) in MONITORING_IMAGE_RULES {
        if repo.contains(pat) {
            return (ServiceRole::Monitoring, (*label).to_string());
        }
    }

    // AI / ML inference and model runners (check open-webui before generic web/ui checks).
    const AIML_IMAGE_RULES: &[(&str, &str)] = &[
        ("ollama", "Ollama"),
        ("vllm", "vLLM"),
        ("tritonserver", "Triton"),
        ("triton", "Triton"),
        ("litellm", "LiteLLM"),
        ("open-webui", "Open WebUI"),
        ("text-generation-inference", "TGI"),
        ("localai", "LocalAI"),
        ("comfyui", "ComfyUI"),
        ("llama.cpp", "llama.cpp"),
    ];
    for (pat, label) in AIML_IMAGE_RULES {
        if repo.contains(pat) {
            return (ServiceRole::AiMl, (*label).to_string());
        }
    }

    // PostgREST is a REST API backend sitting in front of Postgres — check before `postgres`.
    if repo.contains("postgrest") {
        return (ServiceRole::Backend, "PostgREST".to_string());
    }

    // Databases.
    const DB_IMAGE_RULES: &[(&str, &str)] = &[
        ("postgres", "PostgreSQL"),
        ("postgis", "PostGIS"),
        ("timescaledb", "TimescaleDB"),
        ("pgvector", "PostgreSQL"),
        ("cockroach", "CockroachDB"),
        ("mysql", "MySQL"),
        ("percona", "MySQL"),
        ("mariadb", "MariaDB"),
        ("mongodb", "MongoDB"),
        ("mongo", "MongoDB"),
        ("clickhouse", "ClickHouse"),
        ("surrealdb", "SurrealDB"),
        ("cassandra", "Cassandra"),
        ("scylla", "ScyllaDB"),
        ("neo4j", "Neo4j"),
        ("influxdb", "InfluxDB"),
        ("couchdb", "CouchDB"),
        ("dynamodb", "DynamoDB"),
    ];
    for (pat, label) in DB_IMAGE_RULES {
        if leaf.contains(pat) || repo.contains(pat) {
            return (ServiceRole::Database, (*label).to_string());
        }
    }

    // Caches / In-memory stores.
    const CACHE_IMAGE_RULES: &[(&str, &str)] = &[
        ("redis", "Redis"),
        ("valkey", "Valkey"),
        ("memcached", "Memcached"),
        ("dragonfly", "Dragonfly"),
        ("keydb", "KeyDB"),
        ("garnet", "Garnet"),
    ];
    for (pat, label) in CACHE_IMAGE_RULES {
        if leaf.contains(pat) || repo.contains(pat) {
            return (ServiceRole::Cache, (*label).to_string());
        }
    }

    // Queues / Brokers / Streaming.
    const QUEUE_IMAGE_RULES: &[(&str, &str)] = &[
        ("rabbitmq", "RabbitMQ"),
        ("redpanda", "Redpanda"),
        ("kafka", "Kafka"),
        ("nats", "NATS"),
        ("pulsar", "Pulsar"),
        ("activemq", "ActiveMQ"),
        ("mosquitto", "MQTT"),
        ("emqx", "EMQX"),
        ("zookeeper", "ZooKeeper"),
    ];
    for (pat, label) in QUEUE_IMAGE_RULES {
        if leaf.contains(pat) || repo.contains(pat) {
            return (ServiceRole::Queue, (*label).to_string());
        }
    }

    // Proxies / Gateways / Ingress.
    const PROXY_IMAGE_RULES: &[(&str, &str)] = &[
        ("nginx", "Nginx"),
        ("caddy", "Caddy"),
        ("traefik", "Traefik"),
        ("haproxy", "HAProxy"),
        ("envoy", "Envoy"),
        ("kong", "Kong"),
        ("apisix", "APISIX"),
        ("varnish", "Varnish"),
    ];
    for (pat, label) in PROXY_IMAGE_RULES {
        if leaf.contains(pat) || repo.contains(pat) {
            return (ServiceRole::Proxy, (*label).to_string());
        }
    }

    // Search & Vector Engines.
    const SEARCH_IMAGE_RULES: &[(&str, &str)] = &[
        ("elasticsearch", "Elasticsearch"),
        ("opensearch", "OpenSearch"),
        ("meilisearch", "Meilisearch"),
        ("qdrant", "Qdrant"),
        ("typesense", "Typesense"),
        ("milvus", "Milvus"),
        ("weaviate", "Weaviate"),
        ("chroma", "ChromaDB"),
        ("solr", "Solr"),
    ];
    for (pat, label) in SEARCH_IMAGE_RULES {
        if leaf.contains(pat) || repo.contains(pat) {
            return (ServiceRole::Search, (*label).to_string());
        }
    }

    // Object Storage / Local Cloud Emulation / Registry.
    const STORAGE_IMAGE_RULES: &[(&str, &str)] = &[
        ("minio", "MinIO"),
        ("localstack", "LocalStack"),
        ("seaweedfs", "SeaweedFS"),
        ("garage", "Garage"),
    ];
    for (pat, label) in STORAGE_IMAGE_RULES {
        if leaf.contains(pat) || repo.contains(pat) {
            return (ServiceRole::Storage, (*label).to_string());
        }
    }
    if leaf == "registry" || repo.ends_with("/registry") {
        return (ServiceRole::Storage, "Registry".to_string());
    }

    // Frontend frameworks in image name.
    const FRONTEND_IMAGE_RULES: &[(&str, &str)] = &[
        ("nextjs", "Next.js"),
        ("sveltekit", "SvelteKit"),
        ("svelte", "Svelte"),
        ("vite", "Vite"),
        ("react", "React"),
        ("nuxt", "Nuxt"),
        ("vue", "Vue"),
        ("angular", "Angular"),
        ("astro", "Astro"),
        ("remix", "Remix"),
        ("storybook", "Storybook"),
    ];
    for (pat, label) in FRONTEND_IMAGE_RULES {
        if leaf.contains(pat) || repo.contains(pat) {
            return (ServiceRole::Frontend, (*label).to_string());
        }
    }
    if has_token(leaf, "next") {
        return (ServiceRole::Frontend, "Next.js".to_string());
    }

    // Worker / Workflow runtimes.
    const WORKER_IMAGE_RULES: &[(&str, &str)] = &[
        ("celery", "Celery"),
        ("sidekiq", "Sidekiq"),
        ("temporal", "Temporal"),
        ("prefect", "Prefect"),
        ("airflow", "Airflow"),
    ];
    for (pat, label) in WORKER_IMAGE_RULES {
        if repo.contains(pat) {
            return (ServiceRole::Worker, (*label).to_string());
        }
    }

    // Name-based heuristics when image is custom/built locally (e.g. `node:20`, `my-app:dev`, or empty).
    if has_token(&name_l, "frontend")
        || has_token(&name_l, "webapp")
        || has_token(&name_l, "webui")
        || has_token(&name_l, "client")
        || has_token(&name_l, "ui")
        || name_l == "web"
        || name_l.starts_with("web-")
        || name_l.ends_with("-web")
    {
        let tech = if repo.contains("node") {
            "Node.js"
        } else if repo.contains("bun") {
            "Bun"
        } else {
            "Frontend"
        };
        return (ServiceRole::Frontend, tech.to_string());
    }

    if has_token(&name_l, "worker")
        || has_token(&name_l, "consumer")
        || has_token(&name_l, "scheduler")
        || has_token(&name_l, "cron")
        || has_token(&name_l, "celery")
        || has_token(&name_l, "sidekiq")
    {
        return (ServiceRole::Worker, "Worker".to_string());
    }

    // Backend frameworks / runtimes.
    const BACKEND_IMAGE_RULES: &[(&str, &str)] = &[
        ("fastapi", "FastAPI"),
        ("django", "Django"),
        ("flask", "Flask"),
        ("uvicorn", "Uvicorn"),
        ("gunicorn", "Gunicorn"),
        ("spring", "Spring"),
        ("rails", "Rails"),
        ("laravel", "Laravel"),
        ("nestjs", "NestJS"),
        ("express", "Express"),
        ("hasura", "Hasura"),
        ("keycloak", "Keycloak"),
        ("authentik", "Authentik"),
        ("pocketbase", "PocketBase"),
        ("dotnet", ".NET"),
        ("golang", "Go"),
        ("python", "Python"),
        ("node", "Node.js"),
        ("rust", "Rust"),
        ("ruby", "Ruby"),
        ("php", "PHP"),
        ("bun", "Bun"),
        ("deno", "Deno"),
        ("openjdk", "Java"),
    ];
    for (pat, label) in BACKEND_IMAGE_RULES {
        if has_token(leaf, pat) || repo.contains(pat) {
            return (ServiceRole::Backend, (*label).to_string());
        }
    }

    if has_token(&name_l, "api")
        || has_token(&name_l, "backend")
        || has_token(&name_l, "server")
        || has_token(&name_l, "auth")
        || has_token(&name_l, "graphql")
        || has_token(&name_l, "grpc")
    {
        return (ServiceRole::Backend, "Backend".to_string());
    }

    // Port-based fallback for custom/build-only services with well-known ports.
    for port in extract_target_ports(ports) {
        match port {
            5432 => return (ServiceRole::Database, "PostgreSQL".to_string()),
            3306 => return (ServiceRole::Database, "MySQL".to_string()),
            27017 => return (ServiceRole::Database, "MongoDB".to_string()),
            6379 => return (ServiceRole::Cache, "Redis".to_string()),
            5672 | 15672 => return (ServiceRole::Queue, "RabbitMQ".to_string()),
            9092 => return (ServiceRole::Queue, "Kafka".to_string()),
            9200 => return (ServiceRole::Search, "Elasticsearch".to_string()),
            9090 => return (ServiceRole::Monitoring, "Prometheus".to_string()),
            11434 => return (ServiceRole::AiMl, "Ollama".to_string()),
            5173 | 4200 | 4321 => return (ServiceRole::Frontend, "Frontend".to_string()),
            8080 | 8000 | 8081 | 4000 | 5000 => return (ServiceRole::Backend, "Backend".to_string()),
            _ => {}
        }
    }

    (ServiceRole::Other, "Other".to_string())
}

/// Validate a Compose config file path before reading it or passing it to `-f`.
pub(crate) fn is_valid_compose_config_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_control())
        || crate::validation::contains_shell_injection(trimmed)
    {
        return false;
    }
    let Ok(meta) = std::fs::metadata(trimmed) else {
        return false;
    };
    meta.is_file() && meta.len() <= MAX_COMPOSE_BYTES
}

/// Format a JSON port entry (`string` or `docker compose config --format json` object).
fn format_json_port(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let obj = val.as_object()?;
    let target = obj.get("target").and_then(json_scalar_to_string)?;
    let published = obj
        .get("published")
        .and_then(json_scalar_to_string)
        .filter(|s| !s.is_empty());
    let host_ip = obj
        .get("host_ip")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let protocol = obj
        .get("protocol")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("tcp"));

    let mut out = match (host_ip, published) {
        (Some(ip), Some(pub_port)) => format!("{ip}:{pub_port}:{target}"),
        (None, Some(pub_port)) => format!("{pub_port}:{target}"),
        _ => target,
    };
    if let Some(proto) = protocol {
        out.push('/');
        out.push_str(proto);
    }
    Some(out)
}

fn json_scalar_to_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.trim().to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Format a JSON volume entry (`string` or `docker compose config --format json` object).
fn format_json_volume(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let obj = val.as_object()?;
    let source = obj
        .get("source")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let target = obj
        .get("target")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let read_only = obj
        .get("read_only")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut out = match (source, target) {
        (Some(src), Some(dst)) => format!("{src}:{dst}"),
        (None, Some(dst)) => dst.to_string(),
        (Some(src), None) => src.to_string(),
        (None, None) => return None,
    };
    if read_only {
        out.push_str(":ro");
    }
    Some(out)
}

fn parse_json_depends_on(val: Option<&serde_json::Value>) -> Vec<String> {
    match val {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
            .map(str::to_string)
            .collect(),
        Some(serde_json::Value::Object(map)) => {
            let mut keys: Vec<String> = map.keys().cloned().collect();
            keys.sort();
            keys
        }
        _ => Vec::new(),
    }
}

fn parse_json_string_list(val: Option<&serde_json::Value>) -> Vec<String> {
    match val {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// Parse the output of `docker compose config --format json` into enriched service metadata.
pub fn parse_compose_config_json(
    project_name: &str,
    json_str: &str,
) -> Result<Vec<ComposeServiceIntel>, String> {
    let parsed: serde_json::Value = serde_json::from_str(json_str)
        .map_err(|e| format!("Invalid compose config JSON for '{}': {}", project_name, e))?;

    let root = parsed
        .as_object()
        .ok_or_else(|| format!("Compose config JSON for '{}' is not an object", project_name))?;

    let Some(services_val) = root.get("services") else {
        return Ok(Vec::new());
    };
    if services_val.is_null() {
        return Ok(Vec::new());
    }
    let services_map = services_val.as_object().ok_or_else(|| {
        format!(
            "Compose config JSON 'services' for '{}' is not an object",
            project_name
        )
    })?;

    let mut ordered: BTreeMap<&str, &serde_json::Value> = BTreeMap::new();
    for (name, spec) in services_map {
        ordered.insert(name.as_str(), spec);
    }

    let mut out = Vec::with_capacity(ordered.len());
    for (name, spec) in ordered {
        let image = spec
            .get("image")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let depends_on = parse_json_depends_on(spec.get("depends_on"));
        let ports: Vec<String> = spec
            .get("ports")
            .and_then(|v| v.as_array())
            .map_or_else(Vec::new, |arr| arr.iter().filter_map(format_json_port).collect());
        let volumes: Vec<String> = spec
            .get("volumes")
            .and_then(|v| v.as_array())
            .map_or_else(Vec::new, |arr| arr.iter().filter_map(format_json_volume).collect());
        let profiles = parse_json_string_list(spec.get("profiles"));
        let (role, tech_label) = classify_service_role(name, &image, &ports);

        out.push(ComposeServiceIntel {
            name: name.to_string(),
            image,
            role,
            tech_label,
            depends_on,
            ports,
            volumes,
            profiles,
            resolved_via: "docker-compose-json".to_string(),
        });
    }

    Ok(out)
}

/// Run `docker compose --profile * -f <file1> ... config --format json` with `DOCKER_HOST`
/// and a tight timeout, returning `Some(stdout)` on success or `None` when validation fails
/// or the CLI/daemon is unavailable.
pub fn resolve_compose_project_json(config_files: &[&str]) -> Option<String> {
    if config_files.is_empty() {
        return None;
    }
    for path in config_files {
        if !is_valid_compose_config_path(path) {
            return None;
        }
    }

    let docker_bin = crate::path_util::resolve_binary("docker");
    let mut cmd = Command::new(docker_bin);
    crate::path_util::apply_path_to_cmd(&mut cmd);
    if let Some((host, _)) = crate::path_util::detect_docker_host() {
        cmd.env("DOCKER_HOST", host);
    }

    cmd.arg("compose").arg("--profile").arg("*");
    for path in config_files {
        cmd.arg("-f").arg(path.trim());
    }
    cmd.arg("config").arg("--format").arg("json");
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    run_command_with_timeout(cmd, COMPOSE_JSON_TIMEOUT)
}

fn run_command_with_timeout(mut cmd: Command, timeout: Duration) -> Option<String> {
    let mut child = cmd.spawn().ok()?;
    let stdout_pipe = child.stdout.take()?;
    let stderr_pipe = child.stderr.take()?;

    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut reader = stdout_pipe;
        let _ = reader.read_to_end(&mut buf);
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut reader = stderr_pipe;
        let _ = reader.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let _stderr_bytes = stderr_handle.join().unwrap_or_default();

    let status = status?;
    if !status.success() {
        return None;
    }
    let text = String::from_utf8(stdout_bytes).ok()?;
    (!text.trim().is_empty()).then_some(text)
}

// ===== YAML fallback parser =====

#[derive(Debug, Deserialize)]
struct FallbackComposeFile {
    #[serde(default)]
    services: BTreeMap<String, FallbackServiceSpec>,
}

#[derive(Debug, Clone, Deserialize)]
struct FallbackServiceSpec {
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    depends_on: Option<serde_norway::Value>,
    #[serde(default)]
    ports: Option<Vec<serde_norway::Value>>,
    #[serde(default)]
    volumes: Option<Vec<serde_norway::Value>>,
    #[serde(default)]
    profiles: Option<Vec<String>>,
}

fn parse_yaml_depends_on(value: Option<&serde_norway::Value>) -> Vec<String> {
    match value {
        Some(serde_norway::Value::Sequence(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
            .map(str::to_string)
            .collect(),
        Some(serde_norway::Value::Mapping(map)) => {
            let mut keys: Vec<String> = map
                .keys()
                .filter_map(|k| k.as_str().map(str::trim).filter(|s| !s.is_empty()))
                .map(str::to_string)
                .collect();
            keys.sort();
            keys
        }
        _ => Vec::new(),
    }
}

fn yaml_scalar_to_string(v: &serde_norway::Value) -> Option<String> {
    match v {
        serde_norway::Value::String(s) => Some(s.trim().to_string()),
        serde_norway::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn format_yaml_port(v: &serde_norway::Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let map = v.as_mapping()?;
    let target = map
        .get(serde_norway::Value::String("target".into()))
        .and_then(yaml_scalar_to_string)?;
    let published = map
        .get(serde_norway::Value::String("published".into()))
        .and_then(yaml_scalar_to_string)
        .filter(|s| !s.is_empty());
    let host_ip = map
        .get(serde_norway::Value::String("host_ip".into()))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let protocol = map
        .get(serde_norway::Value::String("protocol".into()))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("tcp"));

    let mut out = match (host_ip, published) {
        (Some(ip), Some(pub_port)) => format!("{ip}:{pub_port}:{target}"),
        (None, Some(pub_port)) => format!("{pub_port}:{target}"),
        _ => target,
    };
    if let Some(proto) = protocol {
        out.push('/');
        out.push_str(proto);
    }
    Some(out)
}

fn format_yaml_volume(v: &serde_norway::Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let map = v.as_mapping()?;
    let source = map
        .get(serde_norway::Value::String("source".into()))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let target = map
        .get(serde_norway::Value::String("target".into()))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let read_only = map
        .get(serde_norway::Value::String("read_only".into()))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut out = match (source, target) {
        (Some(src), Some(dst)) => format!("{src}:{dst}"),
        (None, Some(dst)) => dst.to_string(),
        (Some(src), None) => src.to_string(),
        (None, None) => return None,
    };
    if read_only {
        out.push_str(":ro");
    }
    Some(out)
}

fn parse_yaml_file_services(path: &str) -> Option<BTreeMap<String, FallbackServiceSpec>> {
    if !is_valid_compose_config_path(path) {
        return None;
    }
    let raw = std::fs::read_to_string(path.trim()).ok()?;
    let parsed: FallbackComposeFile = serde_norway::from_str(&raw).ok()?;
    Some(parsed.services)
}

fn build_dependency_edges(services: &[ComposeServiceIntel]) -> Vec<ComposeDependencyEdge> {
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut edges = Vec::new();
    for svc in services {
        for dep in &svc.depends_on {
            if seen.insert((svc.name.clone(), dep.clone())) {
                edges.push(ComposeDependencyEdge {
                    from: svc.name.clone(),
                    to: dep.clone(),
                });
            }
        }
    }
    edges
}

/// Inspect a Compose stack using `docker compose config --format json` when available,
/// falling back cleanly to direct YAML parsing when the CLI/daemon is unavailable.
pub fn inspect_stack_with_resolver<F>(
    project_name: &str,
    config_files: &[String],
    resolver: F,
) -> ComposeStackIntel
where
    F: FnOnce(&[&str]) -> Option<String>,
{
    let refs: Vec<&str> = config_files
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    let resolved = if !refs.is_empty() && refs.iter().all(|p| is_valid_compose_config_path(p)) {
        resolver(&refs).and_then(|json_stdout| parse_compose_config_json(project_name, &json_stdout).ok())
    } else {
        None
    };
    if let Some(services) = resolved {
        let dependency_edges = build_dependency_edges(&services);
        return ComposeStackIntel {
            project_name: project_name.to_string(),
            services,
            dependency_edges,
            resolved_via: "docker-compose-json".to_string(),
            warnings: Vec::new(),
        };
    }

    // YAML fallback path.
    let mut merged: BTreeMap<String, FallbackServiceSpec> = BTreeMap::new();
    let mut warnings = Vec::new();

    for path in &refs {
        match parse_yaml_file_services(path) {
            Some(entries) => {
                for (name, spec) in entries {
                    merged
                        .entry(name)
                        .and_modify(|existing| {
                            if spec.image.is_some() {
                                existing.image = spec.image.clone();
                            }
                            if spec.depends_on.is_some() {
                                existing.depends_on = spec.depends_on.clone();
                            }
                            if spec.ports.is_some() {
                                existing.ports = spec.ports.clone();
                            }
                            if spec.volumes.is_some() {
                                existing.volumes = spec.volumes.clone();
                            }
                            if spec.profiles.is_some() {
                                existing.profiles = spec.profiles.clone();
                            }
                        })
                        .or_insert(spec);
                }
            }
            None => warnings.push(format!(
                "compose file unreadable for project '{}': {}",
                project_name, path
            )),
        }
    }

    let mut services = Vec::with_capacity(merged.len());
    for (name, spec) in merged {
        let image = spec.image.unwrap_or_default().trim().to_string();
        let depends_on = parse_yaml_depends_on(spec.depends_on.as_ref());
        let ports: Vec<String> = spec
            .ports
            .unwrap_or_default()
            .iter()
            .filter_map(format_yaml_port)
            .collect();
        let volumes: Vec<String> = spec
            .volumes
            .unwrap_or_default()
            .iter()
            .filter_map(format_yaml_volume)
            .collect();
        let profiles: Vec<String> = spec
            .profiles
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        let (role, tech_label) = classify_service_role(&name, &image, &ports);

        services.push(ComposeServiceIntel {
            name,
            image,
            role,
            tech_label,
            depends_on,
            ports,
            volumes,
            profiles,
            resolved_via: "yaml-fallback".to_string(),
        });
    }

    let dependency_edges = build_dependency_edges(&services);
    ComposeStackIntel {
        project_name: project_name.to_string(),
        services,
        dependency_edges,
        resolved_via: "yaml-fallback".to_string(),
        warnings,
    }
}

/// Inspect a Compose stack: resolves roles, tech badges, dependency edges, and
/// resolution provenance (`docker-compose-json` vs `yaml-fallback`).
#[tauri::command]
pub async fn inspect_compose_stack_intel(
    project_name: String,
    config_files: Vec<String>,
) -> Result<ComposeStackIntel, String> {
    if project_name.trim().is_empty()
        || project_name.starts_with('-')
        || project_name.chars().any(|c| c.is_control())
        || crate::validation::contains_shell_injection(&project_name)
    {
        return Err(format!("Invalid compose project name: {:?}", project_name));
    }
    for path in &config_files {
        if path.trim().starts_with('-')
            || path.chars().any(|c| c.is_control())
            || crate::validation::contains_shell_injection(path)
        {
            return Err(format!("Invalid compose config path: {:?}", path));
        }
    }

    crate::helpers::run_blocking(move || {
        Ok(inspect_stack_with_resolver(
            &project_name,
            &config_files,
            resolve_compose_project_json,
        ))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_compose_dir(suffix: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cui-compose-intel-{}-{}-{}",
            suffix,
            std::process::id(),
            crate::path_util::random_hex_u64()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_compose(dir: &std::path::Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(body.as_bytes()).unwrap();
        path.to_string_lossy().to_string()
    }

    #[test]
    fn classify_identifies_all_infrastructure_roles() {
        let cases: &[(&str, &str, &[&str], ServiceRole, &str)] = &[
            ("db", "postgres:16-alpine", &[], ServiceRole::Database, "PostgreSQL"),
            ("mysql", "bitnami/mysql:8.0", &[], ServiceRole::Database, "MySQL"),
            ("mariadb", "mariadb:11", &[], ServiceRole::Database, "MariaDB"),
            ("mongo", "mongo:7", &[], ServiceRole::Database, "MongoDB"),
            ("analytics", "clickhouse/clickhouse-server:24", &[], ServiceRole::Database, "ClickHouse"),
            ("cache", "redis:7-alpine", &[], ServiceRole::Cache, "Redis"),
            ("valkey", "valkey/valkey:8", &[], ServiceRole::Cache, "Valkey"),
            ("mem", "memcached:1.6", &[], ServiceRole::Cache, "Memcached"),
            ("broker", "rabbitmq:3-management", &[], ServiceRole::Queue, "RabbitMQ"),
            ("stream", "confluentinc/cp-kafka:7.6.0", &[], ServiceRole::Queue, "Kafka"),
            ("nats", "nats:2.10", &[], ServiceRole::Queue, "NATS"),
            ("rp", "redpandadata/redpanda:latest", &[], ServiceRole::Queue, "Redpanda"),
            ("ingress", "nginx:1.25-alpine", &[], ServiceRole::Proxy, "Nginx"),
            ("proxy", "caddy:2", &[], ServiceRole::Proxy, "Caddy"),
            ("lb", "traefik:v3.0", &[], ServiceRole::Proxy, "Traefik"),
            ("edge", "haproxy:2.9", &[], ServiceRole::Proxy, "HAProxy"),
            ("mesh", "envoyproxy/envoy:v1.29", &[], ServiceRole::Proxy, "Envoy"),
            ("search", "docker.elastic.co/elasticsearch/elasticsearch:8.12.0", &[], ServiceRole::Search, "Elasticsearch"),
            ("os", "opensearchproject/opensearch:2", &[], ServiceRole::Search, "OpenSearch"),
            ("meili", "getmeili/meilisearch:v1.7", &[], ServiceRole::Search, "Meilisearch"),
            ("vec", "qdrant/qdrant:latest", &[], ServiceRole::Search, "Qdrant"),
            ("prom", "prom/prometheus:latest", &[], ServiceRole::Monitoring, "Prometheus"),
            ("dash", "grafana/grafana:10.4.0", &[], ServiceRole::Monitoring, "Grafana"),
            ("logs", "grafana/loki:3.0.0", &[], ServiceRole::Monitoring, "Loki"),
            ("trace", "jaegertracing/all-in-one:1.56", &[], ServiceRole::Monitoring, "Jaeger"),
            ("otel", "otel/opentelemetry-collector:0.98.0", &[], ServiceRole::Monitoring, "OpenTelemetry"),
            ("s3", "minio/minio:latest", &[], ServiceRole::Storage, "MinIO"),
            ("aws", "localstack/localstack:3", &[], ServiceRole::Storage, "LocalStack"),
            ("llm", "ollama/ollama:latest", &[], ServiceRole::AiMl, "Ollama"),
            ("infer", "vllm/vllm-openai:latest", &[], ServiceRole::AiMl, "vLLM"),
            ("triton", "nvcr.io/nvidia/tritonserver:24.03-py3", &[], ServiceRole::AiMl, "Triton"),
            ("ui", "myorg/nextjs-portal:1.0", &[], ServiceRole::Frontend, "Next.js"),
            ("frontend", "node:20-alpine", &["5173:5173"], ServiceRole::Frontend, "Node.js"),
            ("api", "python:3.12-slim", &["8000:8000"], ServiceRole::Backend, "Python"),
            ("jobs", "myorg/celery-worker:1.0", &[], ServiceRole::Worker, "Celery"),
            ("misc", "busybox:latest", &[], ServiceRole::Other, "Other"),
        ];

        for (name, image, ports, expected_role, expected_label) in cases {
            let port_vec: Vec<String> = ports.iter().map(|s| (*s).to_string()).collect();
            let (role, label) = classify_service_role(name, image, &port_vec);
            assert_eq!(
                role, *expected_role,
                "name={name} image={image} expected role {:?}, got {:?} ({label})",
                expected_role, role
            );
            assert_eq!(label, *expected_label, "name={name} image={image}");
        }
    }

    #[test]
    fn classify_exporters_and_port_fallbacks_accurately() {
        let (role, _) = classify_service_role("pg_exporter", "prometheuscommunity/postgres-exporter", &[]);
        assert_eq!(role, ServiceRole::Monitoring);

        let (role, _) = classify_service_role("rest", "postgrest/postgrest:v12", &[]);
        assert_eq!(role, ServiceRole::Backend);

        let (role, label) = classify_service_role("custom-store", "", &["127.0.0.1:5432:5432/tcp".to_string()]);
        assert_eq!(role, ServiceRole::Database);
        assert_eq!(label, "PostgreSQL");
    }

    #[test]
    fn parse_compose_config_json_handles_list_depends_on_and_string_ports_volumes() {
        let json = r#"{
            "name": "shop",
            "services": {
                "api": {
                    "image": "node:20-alpine",
                    "depends_on": ["db", "cache"],
                    "ports": ["8080:80", "127.0.0.1:8443:443/tcp"],
                    "volumes": ["./src:/app", "uploads:/data:ro"],
                    "profiles": ["dev"]
                },
                "db": {
                    "image": "postgres:16"
                },
                "cache": {
                    "image": "redis:7"
                }
            }
        }"#;

        let services = parse_compose_config_json("shop", json).expect("valid json");
        assert_eq!(services.len(), 3);
        let api = services.iter().find(|s| s.name == "api").unwrap();
        assert_eq!(api.image, "node:20-alpine");
        assert_eq!(api.role, ServiceRole::Backend);
        assert_eq!(api.depends_on, vec!["db", "cache"]);
        assert_eq!(api.ports, vec!["8080:80", "127.0.0.1:8443:443/tcp"]);
        assert_eq!(api.volumes, vec!["./src:/app", "uploads:/data:ro"]);
        assert_eq!(api.profiles, vec!["dev"]);
        assert_eq!(api.resolved_via, "docker-compose-json");
    }

    #[test]
    fn parse_compose_config_json_handles_long_depends_on_and_object_ports_volumes() {
        let json = r#"{
            "name": "stack",
            "services": {
                "web": {
                    "image": "nginx:1.25",
                    "depends_on": {
                        "api": { "condition": "service_healthy", "required": true },
                        "search": { "condition": "service_started" }
                    },
                    "ports": [
                        { "mode": "ingress", "target": 80, "published": "8080", "protocol": "tcp" },
                        { "host_ip": "127.0.0.1", "target": 53, "published": 5353, "protocol": "udp" },
                        { "target": 9000 }
                    ],
                    "volumes": [
                        { "type": "volume", "source": "static_vol", "target": "/usr/share/nginx/html", "read_only": true },
                        { "type": "tmpfs", "target": "/tmp" }
                    ],
                    "profiles": ["prod", "edge"]
                }
            }
        }"#;

        let services = parse_compose_config_json("stack", json).expect("valid object forms");
        assert_eq!(services.len(), 1);
        let web = &services[0];
        assert_eq!(web.role, ServiceRole::Proxy);
        assert_eq!(web.tech_label, "Nginx");
        assert_eq!(web.depends_on, vec!["api", "search"]);
        assert_eq!(
            web.ports,
            vec!["8080:80", "127.0.0.1:5353:53/udp", "9000"]
        );
        assert_eq!(
            web.volumes,
            vec!["static_vol:/usr/share/nginx/html:ro", "/tmp"]
        );
        assert_eq!(web.profiles, vec!["prod", "edge"]);
    }

    #[test]
    fn parse_compose_config_json_rejects_malformed_or_non_object_json() {
        assert!(parse_compose_config_json("bad", "{not json").is_err());
        assert!(parse_compose_config_json("bad", "[]").is_err());
        assert!(parse_compose_config_json("bad", r#"{"services": "oops"}"#).is_err());
        assert!(parse_compose_config_json("empty", "{}").unwrap().is_empty());
    }

    #[test]
    fn resolve_compose_project_json_rejects_flags_shell_injection_and_missing_files() {
        assert!(resolve_compose_project_json(&[]).is_none());
        assert!(resolve_compose_project_json(&["--version"]).is_none());
        assert!(resolve_compose_project_json(&["-f"]).is_none());
        assert!(resolve_compose_project_json(&["compose.yml; id"]).is_none());
        assert!(resolve_compose_project_json(&["/tmp/foo$(whoami).yml"]).is_none());
        assert!(resolve_compose_project_json(&["../escape/compose.yml"]).is_none());
        assert!(resolve_compose_project_json(&["/nonexistent/path/compose.yml"]).is_none());

        let dir = temp_compose_dir("dir-check");
        assert!(!is_valid_compose_config_path(&dir.to_string_lossy()));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn inspect_stack_uses_json_resolver_when_available() {
        let dir = temp_compose_dir("json-pref");
        let file = write_compose(&dir, "compose.yml", "services:\n  db:\n    image: postgres:16\n");
        let json = r#"{
            "name": "demo",
            "services": {
                "api": { "image": "node:20", "depends_on": { "db": { "condition": "service_healthy" } } },
                "db": { "image": "postgres:16" }
            }
        }"#;

        let stack = inspect_stack_with_resolver("demo", &[file], |_| Some(json.to_string()));
        assert_eq!(stack.resolved_via, "docker-compose-json");
        assert!(stack.warnings.is_empty());
        assert_eq!(stack.services.len(), 2);
        assert_eq!(
            stack.dependency_edges,
            vec![ComposeDependencyEdge {
                from: "api".to_string(),
                to: "db".to_string(),
            }]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn inspect_stack_falls_back_to_yaml_when_cli_unavailable() {
        let dir = temp_compose_dir("yaml-fallback");
        let base = write_compose(
            &dir,
            "compose.yml",
            "services:\n  web:\n    image: nginx:1.25\n    ports:\n      - \"8080:80\"\n    depends_on:\n      db:\n        condition: service_healthy\n    profiles: [web]\n  db:\n    image: postgres:16\n    volumes:\n      - pgdata:/var/lib/postgresql/data:ro\n",
        );

        let stack = inspect_stack_with_resolver("shop", &[base], |_| None);
        assert_eq!(stack.resolved_via, "yaml-fallback");
        assert!(stack.warnings.is_empty());
        assert_eq!(stack.services.len(), 2);

        let web = stack.services.iter().find(|s| s.name == "web").unwrap();
        assert_eq!(web.role, ServiceRole::Proxy);
        assert_eq!(web.tech_label, "Nginx");
        assert_eq!(web.ports, vec!["8080:80"]);
        assert_eq!(web.depends_on, vec!["db"]);
        assert_eq!(web.profiles, vec!["web"]);
        assert_eq!(web.resolved_via, "yaml-fallback");

        let db = stack.services.iter().find(|s| s.name == "db").unwrap();
        assert_eq!(db.role, ServiceRole::Database);
        assert_eq!(db.volumes, vec!["pgdata:/var/lib/postgresql/data:ro"]);
        assert_eq!(
            stack.dependency_edges,
            vec![ComposeDependencyEdge {
                from: "web".to_string(),
                to: "db".to_string(),
            }]
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn inspect_stack_yaml_fallback_merges_override_and_warns_on_missing_file() {
        let dir = temp_compose_dir("yaml-override");
        let base = write_compose(
            &dir,
            "base.yml",
            "services:\n  cache:\n    image: redis:6\n    ports:\n      - target: 6379\n        published: 6379\n",
        );
        let over = write_compose(
            &dir,
            "over.yml",
            "services:\n  cache:\n    image: valkey/valkey:8\n",
        );
        let missing = dir.join("missing.yml").to_string_lossy().to_string();

        let stack = inspect_stack_with_resolver("cache-stack", &[base, over, missing], |_| None);
        assert_eq!(stack.resolved_via, "yaml-fallback");
        assert_eq!(stack.warnings.len(), 1);
        assert_eq!(stack.services.len(), 1);
        assert_eq!(stack.services[0].image, "valkey/valkey:8");
        assert_eq!(stack.services[0].role, ServiceRole::Cache);
        assert_eq!(stack.services[0].tech_label, "Valkey");
        assert_eq!(stack.services[0].ports, vec!["6379:6379"]);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn service_role_as_str_matches_expected_wire_names() {
        assert_eq!(ServiceRole::Database.as_str(), "database");
        assert_eq!(ServiceRole::AiMl.as_str(), "ai_ml");
        assert_eq!(ServiceRole::Other.as_str(), "other");
    }
}
