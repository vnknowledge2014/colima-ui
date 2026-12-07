//! GAP v1.2.4 supergraph catalog: 8 native ColimaUI branches, 30 typed operations,
//! deterministic pinned `GapSnapshot`, lexical search, and baseline intent resolution.

use std::collections::{BTreeMap, BTreeSet};

use gap_core::ids::{BranchId, BranchUid, GroupId, OperationId};
use gap_core::snapshot::{BranchStatus, Protocol, SideEffectLevel, TrustTier};
use gap_sec::authn::crypto::{blake3_hash, hex_encode};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::gap::schema::COLIMA_BRANCH_SDL;

/// Deterministic descriptor for one of ColimaUI's 8 native GAP branches.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapBranchDescriptor {
    pub uid: String,
    pub id: String,
    pub protocol: Protocol,
    pub trust: TrustTier,
    pub status: BranchStatus,
    pub synopsis: String,
    pub node_categories: Vec<String>,
    pub edge_predicates: Vec<String>,
    pub spec_hash: String,
    pub pinned_desc_hash: String,
    pub operation_count: usize,
    pub read_only_count: usize,
    pub mutating_count: usize,
}

/// Typed operation descriptor registered under one of ColimaUI's 8 branches.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapOperationDescriptor {
    pub id: String,
    pub branch: String,
    pub field_name: String,
    pub kind: String,
    pub side_effect: SideEffectLevel,
    pub trust: TrustTier,
    pub description: String,
    pub skeleton: String,
    pub sdl: String,
    pub group_id: String,
    pub operation_desc_hash: String,
    pub tags: Vec<String>,
}

/// Deterministic supergraph snapshot metadata pinned at gateway startup.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapSnapshot {
    pub generation: u64,
    pub branch_set_hash: String,
    pub spec_hash: String,
    pub meta_graph: serde_json::Value,
}

/// Search hit returned by [`GapCatalog::search_catalog`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHitItem {
    pub id: String,
    pub branch: String,
    pub field_name: String,
    pub kind: String,
    pub side_effect: SideEffectLevel,
    pub trust: TrustTier,
    pub description: String,
    pub skeleton: String,
    pub sdl: String,
    pub group_id: String,
    pub score: f64,
}

/// Search response returned by [`GapCatalog::search_catalog`] (`__search` & `gap_search`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPayload {
    pub query: String,
    pub total_hits: usize,
    pub tokens_estimate: usize,
    pub hits: Vec<SearchHitItem>,
}

/// Complete ColimaUI native branch & operation catalog.
#[derive(Debug, Clone)]
pub struct GapCatalog {
    pub branches: Vec<GapBranchDescriptor>,
    pub operations: Vec<GapOperationDescriptor>,
    pub snapshot: GapSnapshot,
}

struct BranchSeed {
    id: &'static str,
    protocol: Protocol,
    trust: TrustTier,
    synopsis: &'static str,
    node_categories: &'static [&'static str],
    edge_predicates: &'static [&'static str],
}

struct OpSeed {
    branch: &'static str,
    field_name: &'static str,
    kind: &'static str,
    side_effect: SideEffectLevel,
    description: &'static str,
    skeleton: &'static str,
    sdl: &'static str,
    tags: &'static [&'static str],
}

const BRANCH_SEEDS: &[BranchSeed] = &[
    BranchSeed {
        id: "vm",
        protocol: Protocol::Cli,
        trust: TrustTier::T0,
        synopsis: "Colima & Lima VM lifecycle",
        node_categories: &["ColimaVm"],
        edge_predicates: &["HOSTS_RUNTIME", "RUNS_K8S"],
    },
    BranchSeed {
        id: "docker",
        protocol: Protocol::Custom,
        trust: TrustTier::T0,
        synopsis: "Containers, Images, Volumes, Networks & Container FS",
        node_categories: &["Container", "Image", "Volume", "Network"],
        edge_predicates: &["USES_IMAGE", "MOUNTS_VOLUME", "CONNECTED_TO", "HAS_FS"],
    },
    BranchSeed {
        id: "compose",
        protocol: Protocol::Cli,
        trust: TrustTier::T0,
        synopsis: "Compose stacks, diagnostics & reversible YAML autofixes",
        node_categories: &["ComposeStack"],
        edge_predicates: &["CONTAINS_SERVICE", "DEPENDS_ON"],
    },
    BranchSeed {
        id: "k8s",
        protocol: Protocol::Cli,
        trust: TrustTier::T0,
        synopsis: "Kubernetes & Kind clusters",
        node_categories: &["K8sCluster", "K8sNamespace", "K8sPod"],
        edge_predicates: &["IN_NAMESPACE", "SCHEDULED_ON"],
    },
    BranchSeed {
        id: "lima",
        protocol: Protocol::Cli,
        trust: TrustTier::T1,
        synopsis: "Linux VM instances & templates",
        node_categories: &["LimaInstance"],
        edge_predicates: &["BACKS_PROFILE"],
    },
    BranchSeed {
        id: "security",
        protocol: Protocol::Custom,
        trust: TrustTier::T0,
        synopsis: "Trivy scans, SBOM, rules, posture, Falco & Detonation",
        node_categories: &["SecurityScan", "SecurityRule", "DetonationSession"],
        edge_predicates: &["SCANS_IMAGE", "OBSERVES_CONTAINER"],
    },
    BranchSeed {
        id: "network_edge",
        protocol: Protocol::Rest,
        trust: TrustTier::T1,
        synopsis: "*.colima.localhost local domains, share tunnels & watch bridges",
        node_categories: &["LocalDomain", "ShareTunnel"],
        edge_predicates: &["ROUTES_TO", "TUNNELS_TO"],
    },
    BranchSeed {
        id: "knowledge",
        protocol: Protocol::Sql,
        trust: TrustTier::T0,
        synopsis: "Knowledge Bank FTS5 memories & Help articles",
        node_categories: &["KnowledgeArticle", "KnowledgeMemory"],
        edge_predicates: &["DOCUMENTS_TOPIC"],
    },
];

const OP_SEEDS: &[OpSeed] = &[
    // 1. vm (4 ops)
    OpSeed {
        branch: "vm",
        field_name: "vmInstances",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List Colima VM profiles, runtime, CPU/memory/disk allocation, and running state",
        skeleton: "{ vmInstances { name status arch cpus memoryGiB diskGiB runtime kubernetes } }",
        sdl: "vmInstances(profile: String): [ColimaVm!]!",
        tags: &["vm", "colima", "profile", "list", "status", "runtime"],
    },
    OpSeed {
        branch: "vm",
        field_name: "vmStart",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Reversible,
        description: "Start a Colima VM profile using its saved configuration",
        skeleton: "mutation { vmStart(profile: \"default\", dryRun: false) { ok operation target dryRun message } }",
        sdl: "vmStart(profile: String = \"default\", dryRun: Boolean = false): MutationOutcome!",
        tags: &["vm", "colima", "start", "boot", "profile"],
    },
    OpSeed {
        branch: "vm",
        field_name: "vmStop",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Reversible,
        description: "Stop a running Colima VM profile cleanly",
        skeleton: "mutation { vmStop(profile: \"default\", force: false, dryRun: false) { ok operation target dryRun message } }",
        sdl: "vmStop(profile: String = \"default\", force: Boolean = false, dryRun: Boolean = false): MutationOutcome!",
        tags: &["vm", "colima", "stop", "halt", "profile"],
    },
    OpSeed {
        branch: "vm",
        field_name: "vmDelete",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Irreversible,
        description: "Permanently delete a Colima VM profile and its virtual disk",
        skeleton: "mutation { vmDelete(profile: \"dev\", force: false, dryRun: true) { ok operation target dryRun message } }",
        sdl: "vmDelete(profile: String!, force: Boolean = false, dryRun: Boolean = false): MutationOutcome!",
        tags: &["vm", "colima", "delete", "destroy", "irreversible"],
    },
    // 2. docker (10 ops)
    OpSeed {
        branch: "docker",
        field_name: "dockerContainers",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List Docker containers with state, image, ports, and labels",
        skeleton: "{ dockerContainers(all: true, first: 20) { id name image status state ports } }",
        sdl: "dockerContainers(all: Boolean = true, first: Int = 50): [ColimaContainer!]!",
        tags: &["docker", "container", "containers", "ps", "list"],
    },
    OpSeed {
        branch: "docker",
        field_name: "dockerImages",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List local Docker OCI images, tags, and sizes",
        skeleton: "{ dockerImages(first: 20) { id repository tag size createdAt } }",
        sdl: "dockerImages(first: Int = 50): [ColimaImage!]!",
        tags: &["docker", "image", "images", "oci", "list"],
    },
    OpSeed {
        branch: "docker",
        field_name: "dockerVolumes",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List Docker named volumes, drivers, and mountpoints",
        skeleton: "{ dockerVolumes(first: 20) { name driver mountpoint scope } }",
        sdl: "dockerVolumes(first: Int = 50): [ColimaVolume!]!",
        tags: &["docker", "volume", "volumes", "storage", "list"],
    },
    OpSeed {
        branch: "docker",
        field_name: "dockerNetworks",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List Docker networks, drivers, and scopes",
        skeleton: "{ dockerNetworks(first: 20) { id name driver scope internal } }",
        sdl: "dockerNetworks(first: Int = 50): [ColimaNetwork!]!",
        tags: &["docker", "network", "networks", "bridge", "list"],
    },
    OpSeed {
        branch: "docker",
        field_name: "containerFsBrowse",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "Browse a Docker container filesystem directory read-only",
        skeleton: "{ containerFsBrowse(containerId: \"web\", path: \"/\") { path name kind sizeBytes mode } }",
        sdl: "containerFsBrowse(containerId: String!, path: String = \"/\"): [ContainerFsEntrySummary!]!",
        tags: &["docker", "container", "filesystem", "fs", "browse", "files"],
    },
    OpSeed {
        branch: "docker",
        field_name: "containerAction",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Reversible,
        description: "Start, stop, or restart a Docker container",
        skeleton: "mutation { containerAction(containerId: \"web\", action: \"restart\", dryRun: false) { ok operation target message } }",
        sdl: "containerAction(containerId: String!, action: String!, dryRun: Boolean = false): MutationOutcome!",
        tags: &["docker", "container", "start", "stop", "restart"],
    },
    OpSeed {
        branch: "docker",
        field_name: "containerRemove",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Irreversible,
        description: "Permanently remove a Docker container",
        skeleton: "mutation { containerRemove(containerId: \"web\", force: false, dryRun: true) { ok operation target message } }",
        sdl: "containerRemove(containerId: String!, force: Boolean = false, dryRun: Boolean = false): MutationOutcome!",
        tags: &["docker", "container", "remove", "rm", "delete", "irreversible"],
    },
    OpSeed {
        branch: "docker",
        field_name: "imagePrune",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Irreversible,
        description: "Prune unused Docker images to reclaim disk space",
        skeleton: "mutation { imagePrune(dryRun: true) { ok operation target dryRun message } }",
        sdl: "imagePrune(dryRun: Boolean = false): MutationOutcome!",
        tags: &["docker", "image", "prune", "cleanup", "irreversible"],
    },
    OpSeed {
        branch: "docker",
        field_name: "volumePrune",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Irreversible,
        description: "Prune unused Docker volumes permanently",
        skeleton: "mutation { volumePrune(dryRun: true) { ok operation target dryRun message } }",
        sdl: "volumePrune(dryRun: Boolean = false): MutationOutcome!",
        tags: &["docker", "volume", "prune", "cleanup", "irreversible"],
    },
    OpSeed {
        branch: "docker",
        field_name: "networkPrune",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Irreversible,
        description: "Prune unused Docker networks permanently",
        skeleton: "mutation { networkPrune(dryRun: true) { ok operation target dryRun message } }",
        sdl: "networkPrune(dryRun: Boolean = false): MutationOutcome!",
        tags: &["docker", "network", "prune", "cleanup", "irreversible"],
    },
    // 3. compose (3 ops)
    OpSeed {
        branch: "compose",
        field_name: "composeStacks",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List Docker Compose stacks, status, and config file paths",
        skeleton: "{ composeStacks(first: 20) { name status configFiles } }",
        sdl: "composeStacks(first: Int = 20): [ComposeStack!]!",
        tags: &["compose", "stacks", "projects", "yaml", "list"],
    },
    OpSeed {
        branch: "compose",
        field_name: "composeDiagnose",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "Validate and diagnose a Docker Compose YAML file",
        skeleton: "{ composeDiagnose(filePath: \"docker-compose.yml\") { filePath valid errorSignature summary } }",
        sdl: "composeDiagnose(filePath: String!): ComposeDiagnosticSummary!",
        tags: &["compose", "diagnose", "validate", "yaml", "autofix"],
    },
    OpSeed {
        branch: "compose",
        field_name: "composeAction",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Reversible,
        description: "Start, stop, or restart a Docker Compose stack",
        skeleton: "mutation { composeAction(projectName: \"app\", action: \"restart\", dryRun: false) { ok operation target message } }",
        sdl: "composeAction(projectName: String!, action: String!, dryRun: Boolean = false): MutationOutcome!",
        tags: &["compose", "stack", "start", "stop", "restart"],
    },
    // 4. k8s (3 ops)
    OpSeed {
        branch: "k8s",
        field_name: "k8sStatus",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "Inspect Kubernetes cluster reachability, active context, and namespaces",
        skeleton: "{ k8sStatus { reachable currentContext clusterInfo namespaces } }",
        sdl: "k8sStatus: K8sStatusSummary!",
        tags: &["kubernetes", "k8s", "cluster", "context", "namespaces", "status"],
    },
    OpSeed {
        branch: "k8s",
        field_name: "k8sPods",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List Kubernetes pods in a namespace with readiness and restarts",
        skeleton: "{ k8sPods(namespace: \"default\", first: 20) { name namespace status ready restarts node } }",
        sdl: "k8sPods(namespace: String = \"default\", first: Int = 50): [K8sPodSummary!]!",
        tags: &["kubernetes", "k8s", "pods", "namespace", "list"],
    },
    OpSeed {
        branch: "k8s",
        field_name: "k8sDelete",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Irreversible,
        description: "Permanently delete a Kubernetes pod or Kind cluster",
        skeleton: "mutation { k8sDelete(namespace: \"default\", pod: \"my-pod\", dryRun: true) { ok operation target message } }",
        sdl: "k8sDelete(namespace: String = \"default\", pod: String, kindCluster: String, dryRun: Boolean = false): MutationOutcome!",
        tags: &["kubernetes", "k8s", "kind", "delete", "pod", "irreversible"],
    },
    // 5. lima (2 ops)
    OpSeed {
        branch: "lima",
        field_name: "limaInstances",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List Lima Linux VM instances, architecture, CPUs, memory, and disk",
        skeleton: "{ limaInstances(first: 16) { name status arch cpus memory disk } }",
        sdl: "limaInstances(first: Int = 16): [LimaInstanceSummary!]!",
        tags: &["lima", "limactl", "vm", "linux", "list"],
    },
    OpSeed {
        branch: "lima",
        field_name: "limaAction",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Reversible,
        description: "Start or stop a Lima Linux VM instance",
        skeleton: "mutation { limaAction(name: \"default\", action: \"start\", dryRun: false) { ok operation target message } }",
        sdl: "limaAction(name: String!, action: String!, dryRun: Boolean = false): MutationOutcome!",
        tags: &["lima", "limactl", "vm", "start", "stop"],
    },
    // 6. security (3 ops)
    OpSeed {
        branch: "security",
        field_name: "securityStatus",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "Inspect security policy rules, recent Trivy scans, Falco runtime state, and detonation count",
        skeleton: "{ securityStatus { ruleCount falcoInstalled falcoWatching activeDetonations } }",
        sdl: "securityStatus: SecurityPostureSummary!",
        tags: &["security", "trivy", "sbom", "falco", "posture", "rules", "status"],
    },
    OpSeed {
        branch: "security",
        field_name: "securityScanImage",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "Run Trivy vulnerability scan and posture scoring on an OCI image",
        skeleton: "{ securityScanImage(imageRef: \"nginx:alpine\", refresh: false) { scanId imageRef score critical high summary } }",
        sdl: "securityScanImage(imageRef: String!, refresh: Boolean = false): SecurityScanSummary!",
        tags: &["security", "trivy", "scan", "cve", "vulnerability", "image"],
    },
    OpSeed {
        branch: "security",
        field_name: "detonationList",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List sandboxed image detonation sessions and status",
        skeleton: "{ detonationList(first: 20) { id imageRef status summary } }",
        sdl: "detonationList(first: Int = 20): [DetonationSessionSummary!]!",
        tags: &["security", "detonation", "sandbox", "behavioral", "sessions"],
    },
    // 7. network_edge (3 ops)
    OpSeed {
        branch: "network_edge",
        field_name: "localDomains",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List *.colima.localhost local reverse-proxy routes and upstream container targets",
        skeleton: "{ localDomains(first: 50) { hostname containerName upstreamAddr upstreamPort httpUrl active } }",
        sdl: "localDomains(first: Int = 50): [LocalDomainSummary!]!",
        tags: &["network", "domain", "localhost", "proxy", "routes", "tls"],
    },
    OpSeed {
        branch: "network_edge",
        field_name: "shareTunnels",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List active cloudflared / Tailscale Funnel public share tunnels and traffic counters",
        skeleton: "{ shareTunnels(first: 20) { id provider containerName targetPort publicUrl status requestsCount } }",
        sdl: "shareTunnels(first: Int = 20): [ShareTunnelSummary!]!",
        tags: &["network", "share", "tunnel", "cloudflared", "tailscale", "edge"],
    },
    OpSeed {
        branch: "network_edge",
        field_name: "localDomainsStart",
        kind: "MUTATION",
        side_effect: SideEffectLevel::Reversible,
        description: "Start or refresh the *.colima.localhost local reverse-proxy listener",
        skeleton: "mutation { localDomainsStart(httpPort: 8080, httpsPort: 8443, dryRun: false) { ok operation target message } }",
        sdl: "localDomainsStart(httpPort: Int = 8080, httpsPort: Int = 8443, dryRun: Boolean = false): MutationOutcome!",
        tags: &["network", "domain", "localhost", "proxy", "start"],
    },
    // 8. knowledge (2 ops)
    OpSeed {
        branch: "knowledge",
        field_name: "knowledgeArticles",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "List or full-text search built-in ColimaUI Help articles",
        skeleton: "{ knowledgeArticles(query: \"kubernetes\", locale: \"en\", first: 10) { slug locale title platform excerpt } }",
        sdl: "knowledgeArticles(query: String, locale: String = \"en\", first: Int = 20): [KnowledgeArticleSummary!]!",
        tags: &["knowledge", "help", "articles", "docs", "fts5", "search"],
    },
    OpSeed {
        branch: "knowledge",
        field_name: "knowledgeMemories",
        kind: "QUERY",
        side_effect: SideEffectLevel::None,
        description: "Search Knowledge Bank FTS5 agent memories and learned troubleshooting solutions",
        skeleton: "{ knowledgeMemories(query: \"docker\", first: 10) { id memoryType content createdAt } }",
        sdl: "knowledgeMemories(query: String, first: Int = 20): [KnowledgeMemorySummary!]!",
        tags: &["knowledge", "memory", "fts5", "kb", "troubleshooting"],
    },
];

impl Default for GapCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl GapCatalog {
    /// Constructs the pinned ColimaUI L0 branch & operation catalog (`generation = 1`).
    pub fn new() -> Self {
        let spec_hash = hex_encode(&blake3_hash(COLIMA_BRANCH_SDL.as_bytes()));

        let mut operations = Vec::with_capacity(OP_SEEDS.len());
        let mut branch_trust_map = BTreeMap::new();
        for seed in BRANCH_SEEDS {
            let _ = BranchId::new(seed.id);
            branch_trust_map.insert(seed.id, seed.trust);
        }

        for op in OP_SEEDS {
            let trust = branch_trust_map
                .get(op.branch)
                .copied()
                .unwrap_or(TrustTier::T0);
            let op_id = format!("{}.{}", op.branch, op.field_name);
            let _ = OperationId::new(&op_id);

            let group_digest = blake3_hash(format!("group:{op_id}:{}", op.sdl).as_bytes());
            let mut group_bytes = [0_u8; 16];
            group_bytes.copy_from_slice(&group_digest[..16]);
            let group_id = GroupId::from_bytes(group_bytes).as_str().to_string();

            let desc_payload = format!(
                "{op_id}|{}|{:?}|{}|{}",
                op.kind, op.side_effect, op.sdl, op.description
            );
            let operation_desc_hash = hex_encode(&blake3_hash(desc_payload.as_bytes()));

            operations.push(GapOperationDescriptor {
                id: op_id,
                branch: op.branch.to_string(),
                field_name: op.field_name.to_string(),
                kind: op.kind.to_string(),
                side_effect: op.side_effect,
                trust,
                description: op.description.to_string(),
                skeleton: op.skeleton.to_string(),
                sdl: op.sdl.to_string(),
                group_id,
                operation_desc_hash,
                tags: op.tags.iter().map(|s| (*s).to_string()).collect(),
            });
        }

        let mut branches = Vec::with_capacity(BRANCH_SEEDS.len());
        let mut branch_hash_acc = String::new();
        for (idx, b) in BRANCH_SEEDS.iter().enumerate() {
            let branch_ops: Vec<&GapOperationDescriptor> =
                operations.iter().filter(|op| op.branch == b.id).collect();
            let read_only_count = branch_ops.iter().filter(|op| op.kind == "QUERY").count();
            let mutating_count = branch_ops.len().saturating_sub(read_only_count);

            let uid_seed = blake3_hash(format!("colimaui-branch-uid:{}", b.id).as_bytes());
            let mut rand_bytes = [0_u8; 10];
            rand_bytes.copy_from_slice(&uid_seed[..10]);
            let uid =
                BranchUid::from_unix_ms(1_760_000_000_000 + idx as u64, rand_bytes).to_string();

            let mut pinned_buf = String::new();
            for op in &branch_ops {
                pinned_buf.push_str(&op.operation_desc_hash);
                pinned_buf.push('\n');
            }
            let pinned_desc_hash = hex_encode(&blake3_hash(pinned_buf.as_bytes()));
            let branch_spec_hash =
                hex_encode(&blake3_hash(format!("{}:{}", b.id, spec_hash).as_bytes()));

            branch_hash_acc.push_str(b.id);
            branch_hash_acc.push(':');
            branch_hash_acc.push_str(&pinned_desc_hash);
            branch_hash_acc.push(';');

            branches.push(GapBranchDescriptor {
                uid,
                id: b.id.to_string(),
                protocol: b.protocol,
                trust: b.trust,
                status: BranchStatus::Active,
                synopsis: b.synopsis.to_string(),
                node_categories: b.node_categories.iter().map(|s| (*s).to_string()).collect(),
                edge_predicates: b.edge_predicates.iter().map(|s| (*s).to_string()).collect(),
                spec_hash: branch_spec_hash,
                pinned_desc_hash,
                operation_count: branch_ops.len(),
                read_only_count,
                mutating_count,
            });
        }

        let branch_set_hash = hex_encode(&blake3_hash(branch_hash_acc.as_bytes()));
        let generation = 1_u64;
        let meta_graph =
            build_metagraph_value(generation, &branch_set_hash, &branches, operations.len());

        let snapshot = GapSnapshot {
            generation,
            branch_set_hash,
            spec_hash,
            meta_graph,
        };

        Self {
            branches,
            operations,
            snapshot,
        }
    }

    pub fn get_branch(&self, id: &str) -> Option<&GapBranchDescriptor> {
        self.branches.iter().find(|b| b.id == id)
    }

    pub fn find_operation_by_field(&self, field_name: &str) -> Option<&GapOperationDescriptor> {
        self.operations
            .iter()
            .find(|op| op.field_name == field_name)
    }

    pub fn find_operation_by_id(&self, id: &str) -> Option<&GapOperationDescriptor> {
        self.operations.iter().find(|op| op.id == id)
    }

    pub fn read_only_count(&self) -> usize {
        self.operations
            .iter()
            .filter(|op| op.kind == "QUERY")
            .count()
    }

    pub fn mutating_count(&self) -> usize {
        self.operations
            .iter()
            .filter(|op| op.kind != "QUERY")
            .count()
    }

    pub fn metagraph_json(&self) -> serde_json::Value {
        self.snapshot.meta_graph.clone()
    }

    pub fn operations_json(&self) -> serde_json::Value {
        serde_json::to_value(&self.operations).unwrap_or_else(|_| json!([]))
    }

    /// Searches operations by lexical BM25-like overlap across name, branch, tags, and description.
    pub fn search_catalog(
        &self,
        query: &str,
        kinds: Option<&[String]>,
        limit: usize,
    ) -> SearchPayload {
        let cap = limit.clamp(1, 50);
        let q_tokens = tokenize_search_text(query);
        let kind_filter: Option<BTreeSet<String>> = kinds.map(|ks| {
            ks.iter()
                .map(|k| k.trim().to_ascii_uppercase())
                .filter(|k| !k.is_empty())
                .collect()
        });

        let mut scored: Vec<(f64, &GapOperationDescriptor)> = Vec::new();
        for op in &self.operations {
            if let Some(ref allowed) = kind_filter {
                let op_kind = op.kind.to_ascii_uppercase();
                let matches_kind = allowed.contains(&op_kind)
                    || allowed.contains("OPERATION")
                    || (allowed.contains("FIELD") && op_kind == "QUERY");
                if !matches_kind {
                    continue;
                }
            }

            let score = if q_tokens.is_empty() {
                0.5
            } else {
                score_operation(op, query, &q_tokens)
            };

            if score > 0.0 {
                scored.push((score, op));
            }
        }

        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.id.cmp(&b.1.id))
        });

        let total_hits = scored.len();
        let hits: Vec<SearchHitItem> = scored
            .into_iter()
            .take(cap)
            .map(|(score, op)| SearchHitItem {
                id: op.id.clone(),
                branch: op.branch.clone(),
                field_name: op.field_name.clone(),
                kind: op.kind.clone(),
                side_effect: op.side_effect,
                trust: op.trust,
                description: op.description.clone(),
                skeleton: op.skeleton.clone(),
                sdl: op.sdl.clone(),
                group_id: op.group_id.clone(),
                score: (score * 1000.0).round() / 1000.0,
            })
            .collect();

        let serialized_len = serde_json::to_string(&hits).map_or(0, |s| s.len());
        let tokens_estimate = (serialized_len / 4).max(16);

        SearchPayload {
            query: query.to_string(),
            total_hits,
            tokens_estimate,
            hits,
        }
    }

    /// Resolves natural-language caller intent to ranked GAP candidates or an explicit abstention.
    pub fn resolve_intent(
        &self,
        intent: &str,
        max_side_effect: SideEffectLevel,
        max_candidates: usize,
    ) -> serde_json::Value {
        let cap = max_candidates.clamp(1, 20);
        let tokens = tokenize_search_text(intent);
        if tokens.is_empty() {
            return json!({
                "outcome": "ABSTAINED",
                "candidates": [],
                "abstentionReason": "NO_MATCH",
                "calibrationId": serde_json::Value::Null,
                "router": "baseline",
                "tokensEstimate": 24,
            });
        }

        let max_rank = side_effect_rank(max_side_effect);
        let intent_lower = intent.trim().to_ascii_lowercase();
        if self
            .operations
            .iter()
            .find(|op| {
                op.field_name.to_ascii_lowercase() == intent_lower
                    || op.id.to_ascii_lowercase() == intent_lower
            })
            .is_some_and(|exact_op| side_effect_rank(exact_op.side_effect) > max_rank)
        {
            return json!({
                "outcome": "ABSTAINED",
                "candidates": [],
                "abstentionReason": "EMPTY_VISIBLE_SET",
                "calibrationId": serde_json::Value::Null,
                "router": "baseline",
                "tokensEstimate": 28,
            });
        }

        let mut unfiltered_matches = 0usize;
        let mut visible_scored: Vec<(f64, &GapOperationDescriptor)> = Vec::new();

        for op in &self.operations {
            let s = score_operation(op, intent, &tokens);
            if s > 0.0 {
                unfiltered_matches += 1;
                if side_effect_rank(op.side_effect) <= max_rank {
                    visible_scored.push((s, op));
                }
            }
        }

        if visible_scored.is_empty() {
            let reason = if unfiltered_matches > 0 {
                "EMPTY_VISIBLE_SET"
            } else {
                "NO_MATCH"
            };
            return json!({
                "outcome": "ABSTAINED",
                "candidates": [],
                "abstentionReason": reason,
                "calibrationId": serde_json::Value::Null,
                "router": "baseline",
                "tokensEstimate": 28,
            });
        }

        visible_scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.id.cmp(&b.1.id))
        });

        let top_score = visible_scored[0].0;
        let second_score = visible_scored.get(1).map_or(0.0, |(s, _)| *s);

        if top_score < 0.20 {
            return json!({
                "outcome": "ABSTAINED",
                "candidates": [],
                "abstentionReason": "LOW_CONFIDENCE",
                "calibrationId": serde_json::Value::Null,
                "router": "baseline",
                "tokensEstimate": 28,
            });
        }

        let outcome = if visible_scored.len() == 1
            || (top_score >= 0.40 && (top_score - second_score) >= 0.12)
        {
            "CONFIDENT"
        } else {
            "AMBIGUOUS"
        };

        let candidates: Vec<serde_json::Value> = visible_scored
            .into_iter()
            .take(cap)
            .map(|(score, op)| {
                json!({
                    "groupId": op.group_id,
                    "score": (score * 1000.0).round() / 1000.0,
                    "probability": serde_json::Value::Null,
                    "operation": {
                        "id": op.id,
                        "branch": op.branch,
                        "kind": op.kind,
                    },
                    "skeleton": op.skeleton,
                    "variablesSchema": {},
                    "sdl": op.sdl,
                    "sideEffect": op.side_effect,
                    "trust": op.trust,
                    "why": format!("matched `{}` in branch `{}`", op.field_name, op.branch),
                })
            })
            .collect();

        let payload_len = serde_json::to_string(&candidates).map_or(64, |s| s.len());
        json!({
            "outcome": outcome,
            "candidates": candidates,
            "abstentionReason": serde_json::Value::Null,
            "calibrationId": serde_json::Value::Null,
            "router": "baseline",
            "tokensEstimate": (payload_len / 4).max(24),
        })
    }
}

fn build_metagraph_value(
    generation: u64,
    branch_set_hash: &str,
    branches: &[GapBranchDescriptor],
    group_count: usize,
) -> serde_json::Value {
    let branch_json = serde_json::to_value(branches).unwrap_or_else(|_| json!([]));
    let raw_len = serde_json::to_string(&branch_json).map_or(256, |s| s.len());
    json!({
        "generation": generation,
        "branchSetHash": branch_set_hash,
        "groupCount": group_count,
        "tokensEstimate": (raw_len / 4).max(64),
        "branches": branch_json,
    })
}

fn side_effect_rank(level: SideEffectLevel) -> u8 {
    match level {
        SideEffectLevel::None => 0,
        SideEffectLevel::Reversible => 1,
        SideEffectLevel::Irreversible => 2,
        SideEffectLevel::Unknown => 3,
    }
}

fn split_camel_and_separators(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut prev_lower = false;

    for ch in raw.chars() {
        if !ch.is_ascii_alphanumeric() {
            if !current.is_empty() {
                out.push(current.to_ascii_lowercase());
                current.clear();
            }
            prev_lower = false;
            continue;
        }
        if ch.is_ascii_uppercase() && prev_lower && !current.is_empty() {
            out.push(current.to_ascii_lowercase());
            current.clear();
        }
        prev_lower = ch.is_ascii_lowercase();
        current.push(ch);
    }
    if !current.is_empty() {
        out.push(current.to_ascii_lowercase());
    }
    out
}

fn tokenize_search_text(raw: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut tokens = Vec::new();
    for piece in raw.split(|c: char| !c.is_ascii_alphanumeric()) {
        if piece.is_empty() {
            continue;
        }
        let lower = piece.to_ascii_lowercase();
        if lower.len() >= 2 && seen.insert(lower.clone()) {
            tokens.push(lower);
        }
        for sub in split_camel_and_separators(piece) {
            if sub.len() >= 2 && seen.insert(sub.clone()) {
                tokens.push(sub);
            }
        }
    }
    tokens
}

fn score_operation(op: &GapOperationDescriptor, raw_query: &str, q_tokens: &[String]) -> f64 {
    if q_tokens.is_empty() {
        return 0.0;
    }

    let q_lower = raw_query.trim().to_ascii_lowercase();
    let field_lower = op.field_name.to_ascii_lowercase();
    let id_lower = op.id.to_ascii_lowercase();

    let field_tokens: BTreeSet<String> = split_camel_and_separators(&op.field_name)
        .into_iter()
        .collect();
    let branch_tokens: BTreeSet<String> =
        split_camel_and_separators(&op.branch).into_iter().collect();
    let tag_tokens: BTreeSet<String> = op
        .tags
        .iter()
        .flat_map(|t| split_camel_and_separators(t))
        .collect();
    let desc_tokens: BTreeSet<String> = tokenize_search_text(&op.description).into_iter().collect();

    let mut matched_weight = 0.0_f64;
    let mut max_weight = 0.0_f64;
    let mut any_hit = false;

    for tok in q_tokens {
        max_weight += 3.0;
        let mut best_tok = 0.0_f64;
        if field_tokens.contains(tok) || field_lower == *tok || id_lower == *tok {
            best_tok = best_tok.max(3.0);
        }
        if tag_tokens.contains(tok) {
            best_tok = best_tok.max(2.3);
        }
        if branch_tokens.contains(tok) {
            best_tok = best_tok.max(2.0);
        }
        if desc_tokens.contains(tok) {
            best_tok = best_tok.max(1.3);
        }
        if best_tok == 0.0
            && (field_lower.contains(tok)
                || tag_tokens.iter().any(|t| t.starts_with(tok))
                || desc_tokens.iter().any(|d| d.starts_with(tok)))
        {
            best_tok = 0.7;
        }
        if best_tok > 0.0 {
            any_hit = true;
            matched_weight += best_tok;
        }
    }

    if !any_hit {
        return 0.0;
    }

    let mut score = (matched_weight / max_weight).min(0.95);
    if !q_lower.is_empty() && (field_lower == q_lower || id_lower == q_lower) {
        score = 1.0;
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gap::schema::build_supergraph_schema;

    #[test]
    fn catalog_registers_8_branches_and_valid_supergraph_schema() {
        let catalog = GapCatalog::new();
        assert_eq!(catalog.branches.len(), 8);
        assert_eq!(catalog.operations.len(), 30);
        assert_eq!(catalog.snapshot.generation, 1);
        assert_eq!(catalog.snapshot.branch_set_hash.len(), 64);
        assert_eq!(catalog.snapshot.spec_hash.len(), 64);

        for branch_id in [
            "vm",
            "docker",
            "compose",
            "k8s",
            "lima",
            "security",
            "network_edge",
            "knowledge",
        ] {
            assert!(
                catalog.get_branch(branch_id).is_some(),
                "missing branch `{branch_id}`"
            );
        }

        for irrev in [
            "vmDelete",
            "containerRemove",
            "imagePrune",
            "volumePrune",
            "networkPrune",
            "k8sDelete",
        ] {
            let op = catalog
                .find_operation_by_field(irrev)
                .unwrap_or_else(|| panic!("missing irreversible op `{irrev}`"));
            assert_eq!(op.side_effect, SideEffectLevel::Irreversible);
        }

        let schema = build_supergraph_schema().expect("supergraph schema must compose cleanly");
        assert!(schema.type_field("Query", "gap").is_ok());
        assert!(schema.type_field("Query", "__search").is_ok());
        assert!(schema.type_field("Query", "__metaGraph").is_ok());
        for op in &catalog.operations {
            let root = if op.kind == "MUTATION" {
                "Mutation"
            } else {
                "Query"
            };
            assert!(
                schema.type_field(root, &op.field_name).is_ok(),
                "supergraph schema missing {root}.{}",
                op.field_name
            );
        }
    }

    #[test]
    fn search_and_resolve_respect_side_effect_constraints_and_abstention() {
        let catalog = GapCatalog::new();

        let hits = catalog.search_catalog("docker containers", None, 5);
        assert!(!hits.hits.is_empty());
        assert_eq!(hits.hits[0].field_name, "dockerContainers");

        let abstained_empty = catalog.resolve_intent("   ", SideEffectLevel::None, 5);
        assert_eq!(abstained_empty["outcome"], "ABSTAINED");
        assert_eq!(abstained_empty["abstentionReason"], "NO_MATCH");

        let abstained_irrev = catalog.resolve_intent("vmDelete", SideEffectLevel::None, 5);
        assert_eq!(abstained_irrev["outcome"], "ABSTAINED");
        assert_eq!(abstained_irrev["abstentionReason"], "EMPTY_VISIBLE_SET");

        let confident_irrev = catalog.resolve_intent("vmDelete", SideEffectLevel::Irreversible, 5);
        assert_eq!(confident_irrev["outcome"], "CONFIDENT");
        assert_eq!(
            confident_irrev["candidates"][0]["operation"]["id"],
            "vm.vmDelete"
        );
    }
}
