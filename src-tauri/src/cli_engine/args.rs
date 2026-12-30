//! Clap v4 command tree for `cui` / `colimaui` (`v0.3.0`).
//!
//! Supports global `--json` in any argument position (`cui --json vm list` and
//! `cui vm list --json`), `--format json` backward compatibility, and all 22
//! first-class subcommand domains plus legacy `system` / `status` aliases.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

/// Default isolated session ID for automated CLI / MCP / A2A turns.
pub const DEFAULT_A2A_SESSION_ID: &str = "colima-a2a-default-session";

/// Top-level known subcommands and aliases used by the free-form `cui "<prompt>"` router.
pub const KNOWN_TOP_SUBCOMMANDS: &[&str] = &[
    "vm",
    "instance",
    "instances",
    "v",
    "config",
    "presets",
    "container",
    "containers",
    "c",
    "image",
    "images",
    "i",
    "volume",
    "volumes",
    "network",
    "networks",
    "domains",
    "domain",
    "import",
    "migrate",
    "share",
    "watch",
    "fs",
    "secrets",
    "secret",
    "tls",
    "compose",
    "k8s",
    "kind",
    "lima",
    "security",
    "models",
    "alerts",
    "self-heal",
    "memories",
    "kb",
    "sessions",
    "ui",
    "events",
    "doctor",
    "chat",
    "mcp",
    "ngc-stdio",
    "gap",
    "sandbox",
    "sandboxes",
    "mode",
    "modes",
    "buildx",
    "ext",
    "extension",
    "extensions",
    "labs",
    "lab",
    "tui",
    "system",
    "sys",
    "status",
    "help",
];

#[derive(Debug, Parser)]
#[command(
    name = "cui",
    version,
    about = "ColimaUI v0.4.0 — CLI-First DevOps, Security, Knowledge, TUI & Headless AI Engine",
    propagate_version = true
)]
pub struct Cli {
    /// Emit structured JSON (`{"ok": true, "data": ...}`) on stdout with zero ANSI/spinner output
    #[arg(long, global = true)]
    pub json: bool,

    /// Output format (`table` or `json`)
    #[arg(long, global = true, default_value = "table", hide_default_value = true)]
    pub format: String,

    #[command(subcommand)]
    pub command: Commands,
}

impl Cli {
    pub fn use_json(&self) -> bool {
        self.json || self.format.eq_ignore_ascii_case("json")
    }
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Manage Colima VM instances and K3s worker nodes
    #[command(visible_aliases = ["instance", "instances"], alias = "v")]
    Vm {
        #[command(subcommand)]
        action: VmCommand,
    },

    /// Inspect, preview, and apply colima.yaml configuration
    Config {
        #[command(subcommand)]
        action: ConfigCommand,
    },

    /// Manage Colima resource presets and container snapshots
    Presets {
        #[command(subcommand)]
        action: PresetsCommand,
    },

    /// Manage Docker / containerd containers
    #[command(visible_alias = "containers", alias = "c")]
    Container {
        #[command(subcommand)]
        action: ContainerCommand,
    },

    /// Manage container images and tar archives
    #[command(visible_alias = "images", alias = "i")]
    Image {
        #[command(subcommand)]
        action: ImageCommand,
    },

    /// Manage Docker / containerd volumes
    #[command(visible_alias = "volumes")]
    Volume {
        #[command(subcommand)]
        action: VolumeCommand,
    },

    /// Manage Docker / containerd networks
    #[command(visible_alias = "networks")]
    Network {
        #[command(subcommand)]
        action: NetworkCommand,
    },

    /// Manage *.colima.localhost local reverse proxy and constrained Root CA
    #[command(visible_alias = "domain")]
    Domains {
        #[command(subcommand)]
        action: DomainsCommand,
    },

    /// Detect and import images/volumes from external container engines into Colima
    #[command(visible_alias = "migrate")]
    Import {
        #[command(subcommand)]
        action: ImportCommand,
    },

    /// Manage temporary public HTTPS share tunnels (cloudflared / tailscale funnel)
    Share {
        #[command(subcommand)]
        action: ShareCommand,
    },

    /// Manage host-to-guest inotify file watch bridges for container bind mounts
    Watch {
        #[command(subcommand)]
        action: WatchCommand,
    },

    /// Read-only container filesystem explorer and Finder snapshot viewer
    Fs {
        #[command(subcommand)]
        action: FsCommand,
    },

    /// Inspect and migrate AI API keys stored in the OS Keychain
    #[command(visible_alias = "secret")]
    Secrets {
        #[command(subcommand)]
        action: SecretsCommand,
    },

    /// Inspect merged OS Keychain + Mozilla WebPKI + custom env TLS trust store
    Tls {
        #[command(subcommand)]
        action: TlsCommand,
    },

    /// Manage Docker Compose stacks, diagnostics, and autofix patches
    Compose {
        #[command(subcommand)]
        action: ComposeCommand,
    },

    /// Manage Kubernetes clusters, workloads, manifests, and port-forwards
    K8s {
        #[command(subcommand)]
        action: K8sCommand,
    },

    /// Manage local kind (Kubernetes-in-Docker) clusters
    Kind {
        #[command(subcommand)]
        action: KindCommand,
    },

    /// Manage standalone Lima virtual machines and templates
    Lima {
        #[command(subcommand)]
        action: LimaCommand,
    },

    /// Image vulnerability scanning, SBOM export, posture audit, Falco, and detonation
    Security {
        #[command(subcommand)]
        action: SecurityCommand,
    },

    /// Manage AI models inside Colima VM runners
    Models {
        #[command(subcommand)]
        action: ModelsCommand,
    },

    /// View metric alert rules and recent alert events
    Alerts {
        #[command(subcommand)]
        action: AlertsCommand,
    },

    /// Inspect and toggle autonomous self-healing rules
    #[command(name = "self-heal")]
    SelfHeal {
        #[command(subcommand)]
        action: SelfHealCommand,
    },

    /// Query and manage Knowledge Bank solutions, FTS5 memories, and help articles
    #[command(visible_alias = "kb")]
    Memories {
        #[command(subcommand)]
        action: MemoriesCommand,
    },

    /// Inspect and manage AI chat conversation sessions
    Sessions {
        #[command(subcommand)]
        action: SessionsCommand,
    },

    /// Drive the running ColimaUI Desktop window (navigation & toasts)
    Ui {
        #[command(subcommand)]
        action: UiCommand,
    },

    /// Stream live SSE events from the running ColimaUI Desktop server
    Events(EventsArgs),

    /// Run comprehensive health, API, credential, AI, and binary diagnostics
    Doctor,

    /// Converse with ColimaUI's Headless DevOps AI Agent
    Chat(ChatArgs),

    /// Start the native Model Context Protocol (MCP) server over stdio
    Mcp {
        /// Serve the progressive-discovery GraphProtocol (`GAP v2.2.0`) 5-meta-tool MCP gateway
        #[arg(long)]
        gap: bool,
    },

    /// Serve ColimaUI's unified NGC subgraph over stdin/stdout (NDJSON-RPC 2.0, FED-021 serverless peer)
    #[command(name = "ngc-stdio")]
    NgcStdio,

    /// Native GraphProtocol (`GAP v2.2.0`) supergraph, CUA, Router v2, PQC receipts & four-eyes approval CLI
    Gap {
        #[command(subcommand)]
        action: GapCommand,
    },

    /// Git-backed AI coding sandboxes, patch export/apply & Scoped MCP server
    #[command(visible_alias = "sandboxes")]
    Sandbox {
        #[command(subcommand)]
        action: SandboxCommand,
    },

    /// Manage Minimum / Normal / Maximum container modes with last-used state persistence
    #[command(visible_alias = "modes")]
    Mode {
        #[command(subcommand)]
        action: ModeCommand,
    },

    /// Manage Docker Buildx multi-architecture builders
    Buildx {
        #[command(subcommand)]
        action: BuildxCommand,
    },

    /// Manage Declarative Safe Extensions (YAML/JSON packs)
    #[command(visible_aliases = ["extension", "extensions"])]
    Ext {
        #[command(subcommand)]
        action: ExtCommand,
    },

    /// Run offline Interactive Labs with deterministic state verification
    #[command(visible_alias = "lab")]
    Labs {
        #[command(subcommand)]
        action: LabsCommand,
    },

    /// Launch the interactive Ratatui Terminal UI dashboard
    Tui(TuiArgs),

    /// Host & container runtime system utilities (`check`, `df`, `prune`, `specs`)
    #[command(alias = "sys")]
    System {
        #[command(subcommand)]
        action: SystemCommand,
    },

    /// Show combined VM + container status summary
    Status,
}

// ============================================================================
// 1. VM
// ============================================================================

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum VmCommand {
    /// List all Colima VM profiles
    #[command(visible_alias = "ls")]
    List,

    /// Show detailed status for a Colima profile
    Status {
        #[arg(default_value = "default")]
        profile: String,
    },

    /// Start a Colima profile (preserves colima.yaml unless override flags are supplied)
    Start {
        #[arg(default_value = "default")]
        profile: String,
        #[arg(long = "cpus", visible_alias = "cpu")]
        cpus: Option<u32>,
        #[arg(long)]
        memory: Option<u32>,
        #[arg(long)]
        disk: Option<u32>,
        #[arg(long)]
        runtime: Option<String>,
        #[arg(long)]
        arch: Option<String>,
        #[arg(long = "vm-type")]
        vm_type: Option<String>,
        #[arg(long = "k8s", visible_alias = "kubernetes")]
        k8s: bool,
    },

    /// Stop a running Colima profile
    Stop {
        #[arg(default_value = "default")]
        profile: String,
        #[arg(short, long)]
        force: bool,
    },

    /// Restart a Colima profile
    Restart {
        #[arg(default_value = "default")]
        profile: String,
    },

    /// Delete a Colima profile
    Delete {
        profile: String,
        #[arg(short, long)]
        force: bool,
    },

    /// Run an SSH command inside a Colima VM (or print SSH command when cmd is omitted)
    Ssh {
        #[arg(default_value = "default")]
        profile: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },

    /// Create and join a K3s worker Colima node
    #[command(name = "create-worker")]
    CreateWorker {
        #[arg(long = "master-profile", default_value = "default")]
        master_profile: String,
        #[arg(long = "worker-profile", default_value = "k3s-worker-1")]
        worker_profile: String,
        #[arg(long, default_value_t = 2)]
        cpus: u32,
        #[arg(long, default_value_t = 2)]
        memory: u32,
        #[arg(long, default_value_t = 60)]
        disk: u32,
    },

    /// Passthrough arguments directly to `colima`
    #[command(external_subcommand)]
    Passthrough(Vec<String>),
}

// ============================================================================
// 2. Config
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Read managed colima.yaml fields for a profile
    Get {
        #[arg(long, default_value = "default")]
        profile: String,
    },

    /// Validate and preview colima.yaml edits without writing to disk
    Preview {
        /// Inline YAML/JSON snippet or `@path/to/file.yaml`
        #[arg(long)]
        yaml: String,
        #[arg(long, default_value = "default")]
        profile: String,
    },

    /// Apply colima.yaml edits atomically (optionally restarting the VM)
    Apply {
        /// Inline YAML/JSON snippet or `@path/to/file.yaml`
        #[arg(long)]
        yaml: String,
        #[arg(long, default_value = "default")]
        profile: String,
        #[arg(long)]
        restart: bool,
    },
}

// ============================================================================
// 3. Presets
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum PresetsCommand {
    /// List saved user presets
    #[command(visible_alias = "ls")]
    List,

    /// Create or update a resource preset
    Save {
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        cpus: u32,
        #[arg(long)]
        memory: u32,
        #[arg(long)]
        disk: u32,
        #[arg(long, default_value = "docker")]
        runtime: String,
    },

    /// Delete a saved preset by ID
    Delete {
        id: String,
    },

    /// List container snapshots recorded for presets
    Snapshots {
        #[arg(long, default_value = "default")]
        profile: String,
    },
}

// ============================================================================
// 4. Container
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum ContainerCommand {
    /// List containers
    #[command(visible_alias = "ls")]
    List {
        #[arg(short, long)]
        all: bool,
    },

    /// Fetch recent container logs
    Logs {
        id: String,
        #[arg(short = 'n', long = "tail", visible_alias = "lines", default_value_t = 100)]
        tail: u32,
    },

    /// Inspect low-level container configuration
    Inspect {
        id: String,
    },

    /// Show non-streaming resource usage stats
    Stats {
        id: Option<String>,
    },

    /// Show running processes inside a container
    Top {
        id: String,
    },

    /// Start a stopped container
    Start {
        id: String,
    },

    /// Stop a running container
    Stop {
        id: String,
    },

    /// Restart a container
    Restart {
        id: String,
    },

    /// Pause all processes in a container
    Pause {
        id: String,
    },

    /// Unpause a paused container
    Unpause {
        id: String,
    },

    /// Rename an existing container
    Rename {
        id: String,
        new_name: String,
    },

    /// Remove a container
    #[command(visible_alias = "rm")]
    Remove {
        id: String,
        #[arg(short, long)]
        force: bool,
    },

    /// Execute a command inside a running container
    Exec {
        id: String,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },

    /// Deterministically diagnose why a stopped/exited container failed (< 5ms offline)
    Diagnose {
        id: String,
    },

    /// Run a new container from an image
    Run {
        image: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(short = 'p', long = "ports", visible_alias = "port")]
        ports: Vec<String>,
        #[arg(short = 'e', long = "env")]
        env: Vec<String>,
        #[arg(short, long)]
        detach: bool,
    },

    /// Passthrough arguments to the container runtime
    #[command(external_subcommand)]
    Passthrough(Vec<String>),
}

// ============================================================================
// 5. Image
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum ImageCommand {
    /// List local images
    #[command(visible_alias = "ls")]
    List,

    /// Inspect image manifest and configuration
    Inspect {
        id: String,
    },

    /// Pull an image from a registry
    Pull {
        image: String,
    },

    /// Create a target tag referring to a source image
    Tag {
        source: String,
        target: String,
    },

    /// Remove a local image
    #[command(visible_alias = "rm")]
    Remove {
        id: String,
        #[arg(short, long)]
        force: bool,
    },

    /// Prune unused / dangling images
    Prune,

    /// Save an image to a tar archive (`docker save -o <output_tar> <image>`)
    Save {
        image: String,
        output_tar: String,
    },

    /// Load an image from a tar archive (`docker load -i <input_tar>`)
    Load {
        input_tar: String,
    },

    /// Inspect image entrypoint & heuristics for required env vars, ports, and volumes
    Needs {
        image: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum DomainsCommand {
    /// List active *.colima.localhost container routes
    #[command(visible_alias = "ls")]
    List,

    /// Show reverse proxy status, step_aside state, and CA summary
    Status,

    /// Start the *.colima.localhost reverse proxy on loopback
    Start {
        #[arg(long = "http-port")]
        http_port: Option<u16>,
        #[arg(long = "https-port")]
        https_port: Option<u16>,
        #[arg(long = "tls")]
        tls: Option<bool>,
    },

    /// Stop the *.colima.localhost reverse proxy
    Stop,

    /// Refresh container routes and run step_aside conflict checks
    Refresh,

    /// Manage the constrained NameConstraints local Root CA
    Ca {
        #[command(subcommand)]
        action: Option<DomainsCaAction>,
    },
}

#[derive(Debug, Subcommand)]
pub enum DomainsCaAction {
    /// Inspect constrained local Root CA status
    Status,
    /// Initialize or load the local constrained Root CA
    Init,
    /// Trust the local Root CA in the OS user trust store
    Install,
    /// Remove the local Root CA from the OS trust store and disk
    Uninstall,
}

#[derive(Debug, Subcommand)]
pub enum ImportCommand {
    /// Detect external container engine sockets (Docker Desktop, OrbStack, Podman, Rancher Desktop)
    Detect,

    /// Inspect images and volumes on an external engine socket (read-only)
    Inspect {
        socket_path: String,
    },

    /// Stream selected images and read-only tar volumes into Colima
    Run {
        #[arg(long = "from", visible_alias = "engine")]
        from: String,
        #[arg(long = "profile", default_value = "default")]
        profile: String,
        #[arg(long = "image")]
        images: Vec<String>,
        #[arg(long = "volume")]
        volumes: Vec<String>,
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ShareCommand {
    /// Detect installed share tunnel providers (cloudflared, tailscale funnel)
    Providers,

    /// List active and recent share tunnels with live traffic metering
    #[command(visible_alias = "ls")]
    List,

    /// Start a public HTTPS share tunnel routed through a localhost metering proxy
    Start {
        container_id: String,
        port: u16,
        #[arg(long, default_value = "cloudflared")]
        provider: String,
        #[arg(long = "name", default_value = "")]
        container_name: String,
    },

    /// Stop an active share tunnel and its metering proxy
    Stop {
        tunnel_id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum WatchCommand {
    /// Detect host bind mounts on a container
    Mounts {
        container_id: String,
    },

    /// List active and recent host-to-guest file watch bridges
    #[command(visible_alias = "ls")]
    List,

    /// Start a debounced host-to-guest inotify file watch bridge
    Start {
        container_id: String,
        host_path: String,
        guest_path: String,
    },

    /// Stop a running file watch bridge
    Stop {
        bridge_id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum FsCommand {
    /// List directory entries inside a container (read-only)
    #[command(visible_alias = "list")]
    Ls {
        container_id: String,
        #[arg(default_value = "/")]
        path: String,
    },

    /// Preview a container file read-only with secret redaction (256 KiB cap)
    #[command(visible_alias = "preview")]
    Cat {
        container_id: String,
        path: String,
    },

    /// Extract a bounded read-only container subtree (0444/0555) and open in Finder
    Open {
        container_id: String,
        #[arg(default_value = "/")]
        subpath: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum SecretsCommand {
    /// Show OS Keychain / private secret storage backend and migration counts
    Status,

    /// Migrate any remaining plaintext SQLite ai_api_key* entries into the OS Keychain
    Migrate,
}

#[derive(Debug, Subcommand)]
pub enum TlsCommand {
    /// Show merged OS Keychain + Mozilla WebPKI + custom CA trust store counts
    Status,
}

// ============================================================================
// 6. Volume
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum VolumeCommand {
    /// List volumes
    #[command(visible_alias = "ls")]
    List,

    /// Inspect a volume
    Inspect {
        name: String,
    },

    /// Create a new volume
    Create {
        name: String,
        #[arg(long, default_value = "local")]
        driver: String,
    },

    /// Remove a volume
    #[command(visible_alias = "rm")]
    Remove {
        name: String,
        #[arg(short, long)]
        force: bool,
    },

    /// Prune unused volumes
    Prune,
}

// ============================================================================
// 7. Network
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum NetworkCommand {
    /// List networks
    #[command(visible_alias = "ls")]
    List,

    /// Inspect a network
    Inspect {
        name: String,
    },

    /// Create a network
    Create {
        name: String,
        #[arg(long, default_value = "bridge")]
        driver: String,
        #[arg(long, default_value = "")]
        subnet: String,
    },

    /// Remove a network
    #[command(visible_alias = "rm")]
    Remove {
        name: String,
    },

    /// Prune unused networks
    Prune,
}

// ============================================================================
// 8. Compose
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum ComposeCommand {
    /// List Compose projects
    #[command(visible_alias = "ls")]
    List,

    /// Show containers belonging to a Compose project or directory
    Ps {
        project_or_dir: String,
    },

    /// Fetch logs from a Compose project
    Logs {
        project_or_dir: String,
        #[arg(short = 'n', long = "tail", default_value_t = 100)]
        tail: u32,
    },

    /// Create and start services from a Compose directory or file
    Up {
        dir: String,
        #[arg(long = "no-detach")]
        no_detach: bool,
    },

    /// Stop and remove a Compose project
    Down {
        project: String,
    },

    /// Start stopped services in a Compose project
    Start {
        project: String,
    },

    /// Stop running services in a Compose project
    Stop {
        project: String,
    },

    /// Restart services in a Compose project
    Restart {
        project: String,
    },

    /// Run static & port/image diagnostics on a Compose file or directory
    Diagnose {
        file_or_dir: String,
    },

    /// Generate an autofix proposal for a Compose file or directory
    #[command(name = "autofix-propose")]
    AutofixPropose {
        file_or_dir: String,
    },

    /// Apply a Compose autofix patch JSON string or `@patch.json`
    #[command(name = "autofix-apply")]
    AutofixApply {
        patch_json_or_file: String,
    },

    /// Undo a previously applied Compose autofix by backup/fix ID
    #[command(name = "autofix-undo")]
    AutofixUndo {
        backup_id: String,
    },

    /// List applied Compose autofix records
    #[command(name = "autofix-history")]
    AutofixHistory,

    /// Passthrough arguments to `docker compose`
    #[command(external_subcommand)]
    Passthrough(Vec<String>),
}

// ============================================================================
// 9. Kubernetes
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum K8sCommand {
    /// Show cluster health and readiness summary
    Status,

    /// List available kubeconfig contexts
    Contexts,

    /// Switch the active kubeconfig context
    #[command(name = "use-context")]
    UseContext {
        ctx: String,
    },

    /// List Kubernetes namespaces
    Namespaces,

    /// List pods (`-n all` for all namespaces)
    Pods {
        #[arg(short = 'n', long = "namespace", default_value = "all")]
        namespace: String,
    },

    /// List deployments
    Deployments {
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// List services
    Services {
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// List cluster nodes
    Nodes,

    /// List cluster events
    Events {
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// List generic resources by kind (e.g. `configmaps`, `statefulsets`, `ingresses`)
    Resources {
        kind: String,
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// Fetch logs from a pod
    Logs {
        pod: String,
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
        #[arg(long = "tail", default_value_t = 100)]
        tail: u32,
    },

    /// Run `kubectl describe` on a resource
    Describe {
        kind: String,
        name: String,
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// Fetch live YAML manifest for a resource
    Yaml {
        kind: String,
        name: String,
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// Apply a Kubernetes YAML manifest file
    Apply {
        yaml_file: String,
        #[arg(short = 'n', long = "namespace", default_value = "")]
        namespace: String,
    },

    /// Scale a deployment to a replica count
    Scale {
        deployment: String,
        replicas: u32,
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// Rollout restart a workload (`deployment`, `statefulset`, `daemonset`)
    Restart {
        kind: String,
        name: String,
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// Delete a Kubernetes resource
    Delete {
        kind: String,
        name: String,
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// List, start, or stop kubectl port-forwards
    #[command(name = "port-forward")]
    PortForward {
        #[command(subcommand)]
        action: Option<PortForwardAction>,
    },

    /// Execute a command inside a pod (`cui k8s exec <pod> -n default -- <cmd...>`)
    Exec {
        pod: String,
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
        #[arg(short = 'c', long = "container", default_value = "")]
        container: String,
        #[arg(last = true, required = true)]
        cmd: Vec<String>,
    },

    /// List CustomResourceDefinitions (CRDs) in the cluster
    Crds,

    /// Passthrough arguments to `kubectl`
    #[command(external_subcommand)]
    Passthrough(Vec<String>),
}

#[derive(Debug, Subcommand)]
pub enum PortForwardAction {
    /// List active port-forwards
    #[command(visible_alias = "ls")]
    List,

    /// Start a background port-forward (`pod/my-pod` or `svc/my-svc`)
    Start {
        /// Target in `<kind>/<name>` or `<pod_name>` form
        target: String,
        local_port: u16,
        remote_port: u16,
        #[arg(short = 'n', long = "namespace", default_value = "default")]
        namespace: String,
    },

    /// Stop an active port-forward by local port
    Stop {
        local_port: u16,
    },
}

// ============================================================================
// 10. Kind
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum KindCommand {
    /// List local kind clusters
    #[command(visible_alias = "ls")]
    List,

    /// Create a new kind cluster
    Create {
        name: String,
        #[arg(long, default_value = "")]
        image: String,
    },

    /// Delete a kind cluster
    Delete {
        name: String,
    },
}

// ============================================================================
// 11. Lima
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum LimaCommand {
    /// List Lima VMs
    #[command(visible_alias = "ls")]
    List,

    /// Inspect Lima host & version info
    Info {
        #[arg(default_value = "")]
        name: String,
    },

    /// List available Lima VM templates
    Templates,

    /// Create a new Lima VM from a template
    Create {
        name: String,
        #[arg(long, default_value = "default")]
        template: String,
        #[arg(long, default_value_t = 2)]
        cpus: u32,
        #[arg(long, default_value_t = 2)]
        memory: u32,
        #[arg(long, default_value_t = 60)]
        disk: u32,
    },

    /// Start a Lima VM
    Start {
        name: String,
    },

    /// Stop a Lima VM
    Stop {
        name: String,
    },

    /// Delete a Lima VM
    Delete {
        name: String,
        #[arg(short, long)]
        force: bool,
    },

    /// Execute a command inside a Lima VM
    Shell {
        name: String,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },

    /// Passthrough arguments to `limactl`
    #[command(external_subcommand)]
    Passthrough(Vec<String>),
}

// ============================================================================
// 12. Security
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum SecurityCommand {
    /// Scan a local container image for CVEs via Trivy
    Scan {
        image: String,
        #[arg(long)]
        refresh: bool,
    },

    /// Generate an SBOM (`cyclonedx-json` or `spdx-json`) for a local image
    Sbom {
        image: String,
        #[arg(long, default_value = "cyclonedx-json")]
        format: String,
        /// Optional output file path (prints SBOM payload if omitted)
        #[arg(short, long)]
        output: Option<String>,
    },

    /// Run full vulnerability scan + rule evaluation + posture score
    Audit {
        image: String,
        #[arg(long)]
        refresh: bool,
    },

    /// Rank failing security rules by remediation score impact
    Triage {
        image: String,
    },

    /// View posture score scan history
    History {
        /// Optional image digest filter
        #[arg(long)]
        digest: Option<String>,
        #[arg(long, default_value_t = 25)]
        limit: i64,
    },

    /// Display the built-in image security rule pack
    Rules,

    /// Suggest cleaner/hardened base image alternatives
    Alternatives {
        image: String,
    },

    /// Detect Falco runtime security sensor state inside the VM
    #[command(name = "falco-state")]
    FalcoState,

    /// Read stored Falco runtime security events
    #[command(name = "falco-events")]
    FalcoEvents {
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },

    /// List isolated image observation (detonation) sessions
    #[command(name = "detonation-list")]
    DetonationList,
}

// ============================================================================
// 13. Models
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    /// List AI models installed in the VM runner
    #[command(visible_alias = "ls")]
    List {
        #[arg(long, default_value = "default")]
        profile: String,
    },

    /// Pull an AI model into the VM runner
    Pull {
        model: String,
        #[arg(long, default_value = "default")]
        profile: String,
    },

    /// Serve an AI model on a local port
    Serve {
        model: String,
        #[arg(long, default_value = "default")]
        profile: String,
        #[arg(long, default_value_t = 11434)]
        port: u16,
    },

    /// Delete an AI model from the VM runner
    Delete {
        model: String,
        #[arg(long, default_value = "default")]
        profile: String,
    },
}

// ============================================================================
// 14. Alerts
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum AlertsCommand {
    /// List configured metric alert rules
    Rules,

    /// List recent fired alert events
    Events {
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
}

// ============================================================================
// 15. Self-Heal
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum SelfHealCommand {
    /// Show whether autonomous self-healing is currently enabled
    Status,

    /// List self-healing rules and thresholds
    Rules,

    /// Show recent self-healing execution log entries
    Log {
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },

    /// Enable the global self-healing switch
    Enable,

    /// Disable the global self-healing kill-switch
    Disable,
}

// ============================================================================
// 16. Memories (Knowledge Bank)
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum MemoriesCommand {
    /// Match an error message against Knowledge Bank solutions & anti-patterns
    Query {
        text: String,
    },

    /// Full-text BM25 search across agent memories
    Search {
        text: String,
        #[arg(long, default_value_t = 5)]
        limit: u32,
    },

    /// List all stored agent memories
    #[command(visible_alias = "ls")]
    List,

    /// Add a new agent memory entry
    Add {
        content: String,
        #[arg(long, default_value = "preference")]
        category: String,
    },

    /// Delete an agent memory entry by ID
    Delete {
        id: String,
    },

    /// Teach the Knowledge Bank a new error pattern -> solution rule
    Learn {
        pattern: String,
        solution: String,
    },

    /// List or search built-in troubleshooting help articles
    Articles {
        search_query: Option<String>,
        #[arg(long, default_value = "en")]
        locale: String,
    },
}

// ============================================================================
// 17. Sessions
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum SessionsCommand {
    /// List AI chat threads (excludes `colima-a2a-default-session` unless `--include-a2a`)
    #[command(visible_alias = "ls")]
    List {
        #[arg(long = "include-a2a")]
        include_a2a: bool,
    },

    /// Show message history for a session (defaults to `default`)
    History {
        session_id: Option<String>,
    },

    /// Clear messages in a session without deleting the thread
    Clear {
        session_id: Option<String>,
    },

    /// Delete a conversation thread and its messages
    Delete {
        session_id: String,
    },
}

// ============================================================================
// 18. UI
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum UiCommand {
    /// Navigate the running ColimaUI Desktop window to a target page/section
    Navigate {
        page: String,
        #[arg(long)]
        section: Option<String>,
        #[arg(long)]
        toast: Option<String>,
    },
}

// ============================================================================
// 19. Events
// ============================================================================

#[derive(Debug, Args)]
pub struct EventsArgs {
    /// Comma-separated SSE topics to subscribe to (e.g. `containers,instances`)
    #[arg(long)]
    pub topics: Option<String>,

    /// Case-insensitive substring filter matched against event name or data
    #[arg(long)]
    pub filter: Option<String>,

    /// Stop after receiving N matching events (defaults to 10 when `--json` is set)
    #[arg(long)]
    pub limit: Option<usize>,

    /// Maximum wait time in seconds before closing stream when `--json` is used (default: 15s)
    #[arg(long = "timeout-secs", default_value_t = 15)]
    pub timeout_secs: u64,
}

// ============================================================================
// 21. Chat
// ============================================================================

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct ChatArgs {
    /// Natural-language prompt for ColimaUI's DevOps AI agent
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    pub message: Vec<String>,

    /// Conversation session ID (isolated from Desktop UI thread by default)
    #[arg(long, default_value = DEFAULT_A2A_SESSION_ID)]
    pub session: String,

    /// Allow mutating DevOps actions (start/stop/restart/pull/compose)
    #[arg(short = 'y', long = "yes")]
    pub yes: bool,

    /// Mirror this chat turn into the open ColimaUI Desktop AI panel
    #[arg(long = "mirror-ui")]
    pub mirror_ui: bool,

    /// Override AI provider (`ollama-local`, `ollama-cloud`, `openai`, `openai-compatible`, `anthropic`, `gemini`)
    #[arg(long)]
    pub provider: Option<String>,

    /// Override AI model name
    #[arg(long)]
    pub model: Option<String>,
}

// ============================================================================
// Legacy System Command (100% backward-compatible with `colimaui system ...`)
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum SystemCommand {
    /// Check installed Colima / Docker / Lima / Kubectl versions
    Check,

    /// Show container runtime disk usage (`docker system df`)
    Df,

    /// Prune unused containers, networks, and dangling images
    Prune {
        #[arg(short, long)]
        all: bool,
    },

    /// Inspect host CPU, RAM, disk, and architecture specs
    Specs,

    /// Show CLI version and active container runtime
    Info,
}

// ============================================================================
// GraphProtocol (`GAP v2.2.0`)
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum GapCommand {
    /// Show GraphProtocol gateway health, snapshot generation, policy hash, and signing key IDs
    Status,

    /// Print bounded GAP MetaGraph branch catalog (`generation`, `branchSetHash`, token budget)
    Metagraph,

    /// Search operations and types across the 8 ColimaUI GAP domain branches
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },

    /// Execute a GAP-QL query or mutation (`@path/to/doc.graphql` supported)
    Query {
        document: String,
        #[arg(long)]
        receipt: bool,
        #[arg(long = "dry-run")]
        dry_run: bool,
    },

    /// Explain AST cost, depth, alias count, and Cedar policy decision without executing
    Explain { document: String },

    /// List or verify W3C VC v2.0 hybrid execution receipts
    Receipts {
        #[command(subcommand)]
        action: GapReceiptsCommand,
    },

    /// Inspect or decide four-eyes IRREVERSIBLE approval requests
    Approvals {
        #[command(subcommand)]
        action: GapApprovalsCommand,
    },

    /// Export gateway issuer DID, Ed25519 + ML-DSA-65 JWKs, and JWKS set
    Pubkey,

    /// Export W3C PROV-O JSON-LD lineage graph across recent execution receipts
    Provo {
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },

    /// Inspect or hot-toggle GAP v2.2.0 transport modes (local_ipc UDS, NGC peer UDS, HTTP loopback, offline_lan PQC)
    Modes {
        /// Toggle local Unix socket IPC hub.sock (`on` or `off`)
        #[arg(long)]
        ipc: Option<String>,
        /// Toggle standard NGC peer Unix socket ~/.gap/run/colima-ui.sock (`on` or `off`)
        #[arg(long = "ngc-uds")]
        ngc_uds: Option<String>,
        /// Toggle loopback HTTP server (`on` or `off`; `off` enables Pure Child 0-TCP-port mode after restart)
        #[arg(long = "http-server")]
        http_server: Option<String>,
        /// Toggle offline PQC LAN mesh (`on` or `off`)
        #[arg(long)]
        lan: Option<String>,
        /// Optional bind address for offline PQC LAN listener (`<ip>:<port>`)
        #[arg(long = "lan-listen")]
        lan_listen: Option<String>,
        /// Allowed private LAN CIDRs (`192.168.10.0/24`)
        #[arg(long = "lan-cidr")]
        lan_cidrs: Vec<String>,
    },

    /// Print ready-to-paste Master Supergraph `gap.toml` snippets (`unix://` and `stdio://`)
    #[command(name = "subgraph-config")]
    SubgraphConfig {
        /// Snippet mode: `unix`, `stdio`, or `both`
        #[arg(long, default_value = "both")]
        mode: String,
    },

    /// Hot-mount an external local `unix://` or `stdio://` NGC peer subgraph branch (`FED-020`/`FED-021`)
    #[command(name = "attach-peer")]
    AttachPeer {
        /// Branch ID mounted into ColimaUI's supergraph (e.g. `notes`)
        branch_id: String,
        /// Local transport: `unix` or `stdio`
        #[arg(long)]
        transport: String,
        /// Endpoint URI (`unix:///path/to.sock` or `stdio:///abs/path/to/bin`)
        #[arg(long)]
        endpoint: String,
        /// Extra fixed argv passed when spawning a `stdio` peer
        #[arg(long = "arg")]
        args: Vec<String>,
        /// Pinned 64-hex SHA-256 binary digest (required for `stdio`)
        #[arg(long)]
        sha256: Option<String>,
        /// Trust tier (`T2` default quarantine, or `T1`)
        #[arg(long, default_value = "T2")]
        trust: String,
        /// Idle worker reap TTL in milliseconds for `stdio` (`1000..=86400000`)
        #[arg(long = "idle-ttl-ms")]
        idle_ttl_ms: Option<u64>,
    },

    /// Detach an externally mounted local peer subgraph branch
    #[command(name = "detach-peer")]
    DetachPeer {
        branch_id: String,
    },

    /// Print this gateway's RFC 10073 hybrid PQC LAN identity and BLAKE3 fingerprint
    #[command(name = "lan-id")]
    LanId,

    /// List TOFU-paired offline LAN peers and trust tiers (`T2`/`T1`)
    Peers,

    /// Revoke a paired LAN peer immediately and purge its pinned fingerprint
    Unpair { peer_id: String },

    /// Manage opt-in M19 Computer-Use (browser/computer) branches and emergency kill switch
    Cua {
        #[command(subcommand)]
        action: GapCuaCommand,
    },

    /// Inspect or configure System-1 Router v2 ([router]) settings
    Router {
        #[command(subcommand)]
        action: GapRouterCommand,
    },

    /// Evaluate a non-generative System-1 decision (`Query.gap.decide`, 0 output tokens)
    Decide {
        /// Decision question kind: noul, choice, or score
        #[arg(long, default_value = "noul")]
        kind: String,
        /// Instructions / question prompt evaluated by System-1
        #[arg(long)]
        instructions: String,
        /// JSON state object passed into System-1
        #[arg(long, default_value = "{}")]
        state: String,
        /// Criterion pairs formatted as KEY=DESCRIPTION (repeatable)
        #[arg(short = 'c', long = "criteria")]
        criteria: Vec<String>,
        /// Question key reported in the answer array
        #[arg(long, default_value = "q1")]
        key: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum GapCuaCommand {
    /// Show opt-in browser & computer CUA branch status and kill-switch state
    Status,

    /// Configure and hot-mount or unmount the browser CUA branch (CDP + W3C WebMCP)
    Browser {
        #[arg(long)]
        enabled: bool,
        #[arg(long = "cdp-endpoint")]
        cdp_endpoint: Option<String>,
        #[arg(long = "allowed-host")]
        allowed_hosts: Vec<String>,
        #[arg(long, default_value_t = true)]
        webmcp: bool,
        #[arg(long)]
        screenshots: bool,
        #[arg(long = "max-actions")]
        max_actions: Option<u32>,
        #[arg(long = "timeout-ms")]
        timeout_ms: Option<u32>,
    },

    /// Configure and hot-mount or unmount the computer CUA branch (AX tree)
    Computer {
        #[arg(long)]
        enabled: bool,
        #[arg(long = "allowed-app")]
        allowed_apps: Vec<String>,
        #[arg(long, default_value = "sandboxed")]
        isolation: String,
        #[arg(long, default_value = "sandboxed")]
        driver: String,
        #[arg(long)]
        screenshots: bool,
        #[arg(long = "max-actions")]
        max_actions: Option<u32>,
        #[arg(long = "timeout-ms")]
        timeout_ms: Option<u32>,
    },

    /// Trip the cooperative emergency CUA kill switch immediately
    Kill {
        #[arg(default_value = "all")]
        target: String,
        #[arg(long, default_value_t = true)]
        unregister: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum GapRouterCommand {
    /// Show active System-1 Router v2 configuration
    Status,

    /// Persist and hot-swap System-1 Router v2 settings live (auto, ollama, local, laya_candle, laya_serve, jev, jev_lts, gemini_decision_1, gemini_decisions, receptron_laya, http_sidecar; env var names only, INV-15)
    Set {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        endpoint: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long = "pqc-tls-mode", default_value = "hybrid_preferred")]
        pqc_tls_mode: String,
        #[arg(long = "timeout-ms", default_value_t = 1500)]
        timeout_ms: u64,
        #[arg(long = "min-confidence")]
        min_confidence: Option<f64>,
        #[arg(long = "max-len")]
        max_len: Option<usize>,
    },
}

#[derive(Debug, Subcommand)]
pub enum GapReceiptsCommand {
    /// List recent hybrid execution receipts from the BLAKE3 hash-chain log
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },

    /// Verify classical Ed25519, PQC ML-DSA-65, and AuditAnchorV2 Merkle proofs of a receipt file
    Verify {
        file: PathBuf,
        #[arg(long = "require-pqc")]
        require_pqc: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum GapApprovalsCommand {
    /// List pending and decided four-eyes approval items
    List,

    /// Approve or deny a pending IRREVERSIBLE GAP execution request
    Decide {
        approval_id: String,
        decision: String,
        #[arg(long)]
        note: Option<String>,
    },
}

// ============================================================================
// 24. Sandbox
// ============================================================================

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum SandboxCommand {
    /// List isolated AI coding sandboxes
    #[command(visible_alias = "list")]
    Ls,

    /// List local Git branches for a repository
    Branches { repo: String },

    /// Create a Git archive snapshot sandbox workspace and hardened container
    Create {
        name: String,
        repo: String,
        #[arg(long, default_value = "HEAD")]
        reference: String,
        #[arg(long, default_value = "ubuntu:24.04")]
        image: String,
        #[arg(long = "allow-network")]
        allow_network: bool,
        #[arg(long = "workspace-only")]
        workspace_only: bool,
    },

    /// Execute a command inside a sandbox container
    Exec {
        id: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        argv: Vec<String>,
    },

    /// Inspect unified diff of changes inside a sandbox
    Diff { id: String },

    /// Export unified Git patch from a sandbox
    Patch {
        id: String,
        #[arg(long)]
        output: Option<String>,
    },

    /// Check or apply a sandbox patch onto its host repository
    Apply {
        id: String,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long = "dry-run")]
        dry_run: bool,
    },

    /// Remove a sandbox container and workspace
    #[command(visible_alias = "remove")]
    Rm { id: String },

    /// Serve a strictly scoped stdio MCP server pinned to one sandbox or repository
    Mcp {
        #[arg(long)]
        sandbox: Option<String>,
        #[arg(long)]
        repo: Option<String>,
    },
}

// ============================================================================
// 25. Buildx
// ============================================================================

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum BuildxCommand {
    /// List configured Docker Buildx builders
    #[command(visible_alias = "list")]
    Ls,

    /// Inspect nodes and supported platforms of a Buildx builder
    Inspect { name: String },

    /// Create a new Docker Buildx builder instance
    Create {
        name: String,
        #[arg(long, default_value = "docker-container")]
        driver: String,
        #[arg(long = "platform", value_delimiter = ',')]
        platform: Vec<String>,
        #[arg(long = "use")]
        use_builder: bool,
        #[arg(long)]
        bootstrap: bool,
    },

    /// Set the active Docker Buildx builder
    Use { name: String },

    /// Remove a custom Docker Buildx builder
    #[command(visible_alias = "remove")]
    Rm { name: String },
}

// ============================================================================
// 26. Declarative Extensions
// ============================================================================

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ExtCommand {
    /// List bundled and user-installed declarative extension packs
    #[command(visible_alias = "list")]
    Ls,

    /// Validate a YAML or JSON declarative extension manifest offline
    Validate { file: String },

    /// Validate and install a YAML or JSON declarative extension manifest
    Install { file: String },

    /// Enable an extension pack
    Enable { id: String },

    /// Disable an extension pack
    Disable { id: String },

    /// Remove a user-installed extension pack
    #[command(visible_alias = "remove")]
    Rm { id: String },

    /// Run a declared extension action through GraphProtocol
    Run {
        id: String,
        action: String,
        #[arg(long)]
        input: Option<String>,
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
}

// ============================================================================
// 27. Interactive Labs
// ============================================================================

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum LabsCommand {
    /// List interactive offline labs and completion progress
    #[command(visible_alias = "list")]
    Ls,

    /// Show full step instructions for one lab
    Show { id: String },

    /// Run closed-allowlist verification for one lab step
    Verify { lab_id: String, step_id: String },

    /// Reset stored completion progress for a lab
    Reset { lab_id: String },
}

// ============================================================================
// 28. Ratatui Terminal UI
// ============================================================================

#[derive(Debug, clap::Args, PartialEq, Eq)]
pub struct TuiArgs {
    /// Initial view tab (`overview`, `containers`, `images`, `k8s`, `sandboxes`, `gap`)
    #[arg(long, default_value = "overview")]
    pub tab: String,

    /// Background refresh interval in milliseconds (500..=30000)
    #[arg(long = "refresh-ms", default_value_t = 2500)]
    pub refresh_ms: u64,

    /// Render a single snapshot frame to stdout cleanly without entering alternate screen
    #[arg(long)]
    pub once: bool,
}

// ============================================================================
// 29. Container Modes (`minimum` / `normal` / `maximum`)
// ============================================================================

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ModeCommand {
    /// Show active container mode, saved snapshots, pinned containers, and sync drift
    Status {
        #[arg(long, default_value = "default")]
        profile: String,
    },

    /// Switch active container mode (`minimum`, `normal`, or `maximum`)
    Switch {
        mode: String,
        #[arg(long, default_value = "default")]
        profile: String,
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// First-time init strategy (`empty`, `copy`, `all`) if target mode has no snapshot yet
        #[arg(long)]
        init: Option<String>,
        /// Restart Colima VM automatically when linked CPU/RAM values change
        #[arg(long = "restart-vm")]
        restart_vm: bool,
    },

    /// Save current running containers to a mode snapshot (defaults to active mode)
    Save {
        mode: Option<String>,
        #[arg(long, default_value = "default")]
        profile: String,
    },

    /// Pin a container so it is never stopped when switching down to Minimum/Normal
    Pin {
        name: String,
        #[arg(long, default_value = "default")]
        profile: String,
    },

    /// Unpin a container from Container Modes
    Unpin {
        name: String,
        #[arg(long, default_value = "default")]
        profile: String,
    },

    /// Ask AI (with hardware-calibrated fallback) to suggest Minimum/Normal/Maximum VM CPU/RAM profiles
    Suggest {
        #[arg(long, default_value = "default")]
        profile: String,
        /// Apply suggested VM profiles immediately and enable VM resource linking
        #[arg(long)]
        apply: bool,
        /// Skip LLM call and use deterministic hardware-calibrated sizing
        #[arg(long = "no-ai")]
        no_ai: bool,
    },
}
