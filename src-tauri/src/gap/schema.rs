//! Supergraph schema composition and type introspection for ColimaUI's GAP v1.2.4 engine.
//!
//! Composes [`COLIMA_BRANCH_SDL`] onto `gap-ql`'s built-in GAP schema via
//! [`gap_ql::compose_supergraph_sdl`], enforcing `GQL-004` reserved-name rules and
//! validating the resulting supergraph with `apollo-compiler`.

use std::collections::{BTreeSet, VecDeque};

use gap_ql::{compose_supergraph_sdl, Schema, Valid};
use serde_json::json;

/// ColimaUI native branch GraphQL SDL composed onto GAP built-ins.
///
/// Deliberately omits `gap`, `__search`, `__metaGraph`, `gapTaskEvents`, and any
/// identifier in `gap_core::ids::RESERVED_BUILTIN_TYPES` (`GQL-004`).
pub const COLIMA_BRANCH_SDL: &str = r#"
type ColimaVm {
  name: String!
  status: String!
  arch: String!
  cpus: Int!
  memoryGiB: Int!
  diskGiB: Int!
  runtime: String!
  address: String!
  kubernetes: Boolean!
}

type ColimaContainer {
  id: ID!
  name: String!
  image: String!
  status: String!
  state: String!
  ports: String!
  labels: JSON
  createdAt: String!
}

type ColimaImage {
  id: ID!
  repository: String!
  tag: String!
  size: String!
  createdAt: String!
}

type ColimaVolume {
  name: ID!
  driver: String!
  mountpoint: String!
  scope: String!
  labels: String!
}

type ColimaNetwork {
  id: ID!
  name: String!
  driver: String!
  scope: String!
  ipv6: String!
  internal: String!
  labels: String!
}

type ContainerFsEntrySummary {
  path: String!
  name: String!
  kind: String!
  sizeBytes: Int!
  mode: String!
}

type ComposeStack {
  name: ID!
  status: String!
  configFiles: String!
}

type ComposeDiagnosticSummary {
  filePath: String!
  valid: Boolean!
  errorSignature: String
  summary: String!
  triage: JSON
}

type K8sStatusSummary {
  reachable: Boolean!
  currentContext: String
  clusterInfo: String!
  namespaces: [String!]!
  nodeSummary: String
}

type K8sPodSummary {
  name: ID!
  namespace: String!
  status: String!
  ready: String!
  restarts: String!
  age: String!
  node: String!
}

type LimaInstanceSummary {
  name: ID!
  status: String!
  arch: String!
  cpus: String!
  memory: String!
  disk: String!
  dir: String!
}

type SecurityPostureSummary {
  ruleCount: Int!
  falcoInstalled: Boolean!
  falcoWatching: Boolean!
  activeDetonations: Int!
  recentScans: [JSON!]!
  rules: [JSON!]!
}

type SecurityScanSummary {
  scanId: String!
  imageRef: String!
  score: Int
  critical: Int!
  high: Int!
  medium: Int!
  low: Int!
  summary: String!
  details: JSON
}

type DetonationSessionSummary {
  id: ID!
  imageRef: String!
  status: String!
  summary: String!
  details: JSON
}

type LocalDomainSummary {
  hostname: String!
  containerId: String!
  containerName: String!
  composeProject: String
  composeService: String
  upstreamAddr: String!
  upstreamPort: Int!
  httpUrl: String!
  httpsUrl: String
  active: Boolean!
}

type ShareTunnelSummary {
  id: ID!
  provider: String!
  containerId: String!
  containerName: String!
  targetPort: Int!
  meterPort: Int!
  publicUrl: String
  status: String!
  requestsCount: Int!
  bytesIn: Int!
  bytesOut: Int!
}

type KnowledgeArticleSummary {
  slug: ID!
  locale: String!
  title: String!
  platform: String!
  excerpt: String
}

type KnowledgeMemorySummary {
  id: ID!
  memoryType: String!
  content: String!
  createdAt: Int!
}

type MutationOutcome {
  ok: Boolean!
  operation: String!
  target: String!
  dryRun: Boolean!
  message: String!
  details: JSON
}

type Query {
  vmInstances(profile: String): [ColimaVm!]! @cost(weight: 2, listSize: 16) @sideEffect(level: NONE, idempotent: true)
  dockerContainers(all: Boolean = true, first: Int = 50): [ColimaContainer!]! @cost(weight: 2, listSize: 50) @sideEffect(level: NONE, idempotent: true)
  dockerImages(first: Int = 50): [ColimaImage!]! @cost(weight: 2, listSize: 50) @sideEffect(level: NONE, idempotent: true)
  dockerVolumes(first: Int = 50): [ColimaVolume!]! @cost(weight: 2, listSize: 50) @sideEffect(level: NONE, idempotent: true)
  dockerNetworks(first: Int = 50): [ColimaNetwork!]! @cost(weight: 2, listSize: 50) @sideEffect(level: NONE, idempotent: true)
  containerFsBrowse(containerId: String!, path: String = "/"): [ContainerFsEntrySummary!]! @cost(weight: 3, listSize: 50) @sideEffect(level: NONE, idempotent: true)
  composeStacks(first: Int = 20): [ComposeStack!]! @cost(weight: 2, listSize: 20) @sideEffect(level: NONE, idempotent: true)
  composeDiagnose(filePath: String!): ComposeDiagnosticSummary! @cost(weight: 4) @sideEffect(level: NONE, idempotent: true)
  k8sStatus: K8sStatusSummary! @cost(weight: 3) @sideEffect(level: NONE, idempotent: true)
  k8sPods(namespace: String = "default", first: Int = 50): [K8sPodSummary!]! @cost(weight: 3, listSize: 50) @sideEffect(level: NONE, idempotent: true)
  limaInstances(first: Int = 16): [LimaInstanceSummary!]! @cost(weight: 2, listSize: 16) @sideEffect(level: NONE, idempotent: true)
  securityStatus: SecurityPostureSummary! @cost(weight: 2) @sideEffect(level: NONE, idempotent: true)
  securityScanImage(imageRef: String!, refresh: Boolean = false): SecurityScanSummary! @cost(weight: 10) @sideEffect(level: NONE, idempotent: true)
  detonationList(first: Int = 20): [DetonationSessionSummary!]! @cost(weight: 2, listSize: 20) @sideEffect(level: NONE, idempotent: true)
  localDomains(first: Int = 50): [LocalDomainSummary!]! @cost(weight: 2, listSize: 50) @sideEffect(level: NONE, idempotent: true)
  shareTunnels(first: Int = 20): [ShareTunnelSummary!]! @cost(weight: 2, listSize: 20) @sideEffect(level: NONE, idempotent: true)
  knowledgeArticles(query: String, locale: String = "en", first: Int = 20): [KnowledgeArticleSummary!]! @cost(weight: 1, listSize: 20) @sideEffect(level: NONE, idempotent: true)
  knowledgeMemories(query: String, first: Int = 20): [KnowledgeMemorySummary!]! @cost(weight: 1, listSize: 20) @sideEffect(level: NONE, idempotent: true)
}

type Mutation {
  vmStart(profile: String = "default", dryRun: Boolean = false): MutationOutcome! @cost(weight: 5) @sideEffect(level: REVERSIBLE, idempotent: true, dryRun: true)
  vmStop(profile: String = "default", force: Boolean = false, dryRun: Boolean = false): MutationOutcome! @cost(weight: 5) @sideEffect(level: REVERSIBLE, idempotent: true, dryRun: true)
  vmDelete(profile: String!, force: Boolean = false, dryRun: Boolean = false): MutationOutcome! @cost(weight: 10) @sideEffect(level: IRREVERSIBLE, idempotent: false, dryRun: true)
  containerAction(containerId: String!, action: String!, dryRun: Boolean = false): MutationOutcome! @cost(weight: 4) @sideEffect(level: REVERSIBLE, idempotent: false, dryRun: true)
  containerRemove(containerId: String!, force: Boolean = false, dryRun: Boolean = false): MutationOutcome! @cost(weight: 8) @sideEffect(level: IRREVERSIBLE, idempotent: false, dryRun: true)
  imagePrune(dryRun: Boolean = false): MutationOutcome! @cost(weight: 10) @sideEffect(level: IRREVERSIBLE, idempotent: false, dryRun: true)
  volumePrune(dryRun: Boolean = false): MutationOutcome! @cost(weight: 10) @sideEffect(level: IRREVERSIBLE, idempotent: false, dryRun: true)
  networkPrune(dryRun: Boolean = false): MutationOutcome! @cost(weight: 10) @sideEffect(level: IRREVERSIBLE, idempotent: false, dryRun: true)
  composeAction(projectName: String!, action: String!, dryRun: Boolean = false): MutationOutcome! @cost(weight: 5) @sideEffect(level: REVERSIBLE, idempotent: false, dryRun: true)
  k8sDelete(namespace: String = "default", pod: String, kindCluster: String, dryRun: Boolean = false): MutationOutcome! @cost(weight: 10) @sideEffect(level: IRREVERSIBLE, idempotent: false, dryRun: true)
  limaAction(name: String!, action: String!, dryRun: Boolean = false): MutationOutcome! @cost(weight: 5) @sideEffect(level: REVERSIBLE, idempotent: false, dryRun: true)
  localDomainsStart(httpPort: Int = 8080, httpsPort: Int = 8443, dryRun: Boolean = false): MutationOutcome! @cost(weight: 4) @sideEffect(level: REVERSIBLE, idempotent: true, dryRun: true)
}
"#;

/// Composes [`COLIMA_BRANCH_SDL`] onto `gap-ql`'s built-in schema and validates via `apollo-compiler`.
pub fn build_supergraph_schema() -> Result<Valid<Schema>, String> {
    compose_supergraph_sdl(&[COLIMA_BRANCH_SDL]).map_err(|e| e.to_string())
}

/// Renders the full validated supergraph SDL.
pub fn schema_sdl(schema: &Schema) -> String {
    schema.to_string()
}

/// Extracts SDL definitions for requested `types` up to `depth` referenced type hops.
///
/// Used by `gap_describe` and the `gap://schema/{type}` MCP resource.
pub fn describe_types(schema: &Schema, types: &[String], depth: usize) -> Vec<serde_json::Value> {
    let max_depth = depth.min(4);
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();

    for name in types {
        let trimmed = name.trim();
        if !trimmed.is_empty()
            && schema.types.contains_key(trimmed)
            && visited.insert(trimmed.to_string())
        {
            queue.push_back((trimmed.to_string(), 0usize));
        }
    }

    let mut out = Vec::new();
    while let Some((type_name, cur_depth)) = queue.pop_front() {
        let Some(ext_ty) = schema.types.get(type_name.as_str()) else {
            continue;
        };
        let sdl = ext_ty.to_string();
        let kind = sdl_kind_label(&sdl);
        if cur_depth < max_depth {
            for dep in extract_referenced_type_names(&sdl, schema) {
                if visited.insert(dep.clone()) {
                    queue.push_back((dep, cur_depth + 1));
                }
            }
        }
        out.push(json!({
            "name": type_name,
            "kind": kind,
            "depth": cur_depth,
            "sdl": sdl,
        }));
    }
    out
}

fn sdl_kind_label(sdl: &str) -> &'static str {
    let trimmed = sdl.trim_start();
    if trimmed.starts_with("type ") || trimmed.starts_with("extend type ") {
        "OBJECT"
    } else if trimmed.starts_with("input ") {
        "INPUT_OBJECT"
    } else if trimmed.starts_with("enum ") {
        "ENUM"
    } else if trimmed.starts_with("interface ") {
        "INTERFACE"
    } else if trimmed.starts_with("union ") {
        "UNION"
    } else if trimmed.starts_with("scalar ") {
        "SCALAR"
    } else {
        "TYPE"
    }
}

fn extract_referenced_type_names(sdl: &str, schema: &Schema) -> Vec<String> {
    let mut refs = Vec::new();
    let mut seen = BTreeSet::new();
    for token in sdl.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if token.is_empty()
            || matches!(token, "Int" | "Float" | "String" | "Boolean" | "ID")
            || !token.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        {
            continue;
        }
        if schema.types.contains_key(token) && seen.insert(token.to_string()) {
            refs.push(token.to_string());
        }
    }
    refs
}
