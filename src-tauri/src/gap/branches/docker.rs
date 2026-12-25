//! `docker` NGC branch (`TrustTier::T0`): Docker containers, images, volumes,
//! networks, topology, Compose + Autofix + Intel, Container FS Explorer,
//! Watch Bridges, AI Model runners, and live Docker/Transfer subscriptions.

use gap_core::error::{NgcErrorCode, NgcErrorInfo};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, Event, MutateRequest, MutateResponse, QueryRequest,
    QueryResponse, SideEffectHint, SubscribeRequest,
};
use serde_json::Value;

use super::{
    BranchOpSpec, MutationCache, arg_bool, arg_opt_str, arg_req_str, arg_str, arg_u16, arg_u32,
    arg_vec_str, build_describe_response, extract_raw_map, normalize_branch_op, payload_map,
    query_one, resolve_topics, subscribe_sse_topics_async, to_ngc_err,
};
use crate::commands::{
    buildx, compose, compose_autofix, compose_autofix_apply, compose_diagnose, compose_intel,
    container_diagnose, container_fs, container_modes, containers, file_transfer,
    file_watch_bridge, image_inspect, image_needs, models, networks, registries, topology, volumes,
};

pub(crate) const TYPES_SDL: &str = r#"
type DockerPayload {
  ok: Boolean!
  data: JSON
}

type DockerEvent {
  topic: String!
  data: JSON
}
"#;

pub(crate) const OPS: &[BranchOpSpec] = &[
    BranchOpSpec::query("containers", "DockerPayload!", "List Docker containers (Bollard fast-path with CLI fallback).")
        .with_schema(r#"{"type":"object","properties":{"all":{"type":"boolean"}}}"#)
        .with_example("List all containers including stopped", "{ containers(input: { all: true }) { ok data } }"),
    BranchOpSpec::query("containerLogs", "DockerPayload!", "Fetch trailing container logs."),
    BranchOpSpec::query("inspectContainer", "DockerPayload!", "Inspect detailed container configuration and state."),
    BranchOpSpec::query("containerStats", "DockerPayload!", "Fetch single container resource usage stats."),
    BranchOpSpec::query("allContainerStats", "DockerPayload!", "Fetch resource stats across all running containers."),
    BranchOpSpec::query("containerTop", "DockerPayload!", "List running processes inside a container."),
    BranchOpSpec::query("dockerDiagnose", "DockerPayload!", "Diagnose Docker socket, Bollard connection, and CLI connectivity."),
    BranchOpSpec::query("diagnoseStoppedContainer", "DockerPayload!", "Deterministic root-cause triage for a stopped container."),
    BranchOpSpec::query("images", "DockerPayload!", "List local Docker images."),
    BranchOpSpec::query("imageNeeds", "DockerPayload!", "Inspect ports, env vars, and volumes required by an image."),
    BranchOpSpec::query("inspectImage", "DockerPayload!", "Inspect raw Docker image metadata and layers."),
    BranchOpSpec::query("volumes", "DockerPayload!", "List Docker volumes."),
    BranchOpSpec::query("inspectVolume", "DockerPayload!", "Inspect a Docker volume."),
    BranchOpSpec::query("networks", "DockerPayload!", "List Docker networks."),
    BranchOpSpec::query("inspectNetwork", "DockerPayload!", "Inspect a Docker network."),
    BranchOpSpec::query("topology", "DockerPayload!", "Compute container/network/volume dependency topology graph."),
    BranchOpSpec::query("dockerDf", "DockerPayload!", "Inspect Docker disk usage breakdown."),
    BranchOpSpec::query("composeList", "DockerPayload!", "List Docker Compose stacks."),
    BranchOpSpec::query("composeLogs", "DockerPayload!", "Fetch logs for a Docker Compose project."),
    BranchOpSpec::query("composePs", "DockerPayload!", "List services and statuses in a Compose project."),
    BranchOpSpec::query("composeAutofixHistory", "DockerPayload!", "List applied Compose/Dockerfile autofix backup records."),
    BranchOpSpec::query("containerFsBrowse", "DockerPayload!", "Browse read-only directory entries inside a container."),
    BranchOpSpec::query("containerFsPreview", "DockerPayload!", "Preview bounded UTF-8 file contents inside a container."),
    BranchOpSpec::query("watchMounts", "DockerPayload!", "Detect host bind mounts attached to a container."),
    BranchOpSpec::query("watchList", "DockerPayload!", "List active host-to-guest file watch bridges."),
    BranchOpSpec::query("modelsList", "DockerPayload!", "List local AI models served in the active runtime profile."),
    BranchOpSpec::query("transfers", "DockerPayload!", "List active and recent background image/file transfers."),
    BranchOpSpec::query("registryPresets", "DockerPayload!", "List 22 curated container registry presets."),
    BranchOpSpec::query("registryList", "DockerPayload!", "List configured OCI registries (with Keychain status; never exposes credentials)."),
    BranchOpSpec::query("registryProxyGet", "DockerPayload!", "Inspect current OCI registry proxy configuration (`inherited`/`direct`/`manual`)."),
    BranchOpSpec::query("buildxList", "DockerPayload!", "List configured Docker Buildx multi-platform builders."),
    BranchOpSpec::query("buildxInspect", "DockerPayload!", "Inspect nodes and platforms for a Docker Buildx builder."),
    BranchOpSpec::query("imageLayers", "DockerPayload!", "Inspect Dockerfile layer history and image metadata."),
    BranchOpSpec::query("imageFsBrowse", "DockerPayload!", "Browse read-only directory entries inside an unstarted container image."),
    BranchOpSpec::query("imageFsPreview", "DockerPayload!", "Preview bounded redacted file contents inside an unstarted container image."),
    BranchOpSpec::query("containerModes", "DockerPayload!", "Inspect Minimum/Normal/Maximum container modes, saved snapshots, pinned containers, and live sync drift.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"}}}"#)
        .with_example("Check container modes for default profile", "{ containerModes(input: { profile: \"default\" }) { ok data } }"),
    BranchOpSpec::query("previewContainerModeSwitch", "DockerPayload!", "Preview which containers will start, stop, stay running, or are missing when switching modes.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"targetMode":{"type":"string","enum":["minimum","normal","maximum"]}},"required":["targetMode"]}"#)
        .with_example("Preview switching to minimum mode", "{ previewContainerModeSwitch(input: { targetMode: \"minimum\" }) { ok data } }"),
    // Mutations
    BranchOpSpec::mutation_reversible("startContainer", "stopContainer", "DockerPayload!", "Start a stopped Docker container.")
        .with_schema(r#"{"type":"object","properties":{"containerId":{"type":"string"}},"required":["containerId"]}"#),
    BranchOpSpec::mutation("stopContainer", SideEffectHint::SeNone, "DockerPayload!", "Stop a running Docker container.")
        .with_schema(r#"{"type":"object","properties":{"containerId":{"type":"string"}},"required":["containerId"]}"#),
    BranchOpSpec::mutation("restartContainer", SideEffectHint::SeNone, "DockerPayload!", "Restart a Docker container.")
        .with_schema(r#"{"type":"object","properties":{"containerId":{"type":"string"}},"required":["containerId"]}"#),
    BranchOpSpec::mutation("removeContainer", SideEffectHint::SeIrreversible, "DockerPayload!", "Permanently remove a Docker container.")
        .with_schema(r#"{"type":"object","properties":{"containerId":{"type":"string"},"force":{"type":"boolean"}},"required":["containerId"]}"#),
    BranchOpSpec::mutation_reversible("pauseContainer", "unpauseContainer", "DockerPayload!", "Pause processes in a running container.")
        .with_schema(r#"{"type":"object","properties":{"containerId":{"type":"string"}},"required":["containerId"]}"#),
    BranchOpSpec::mutation("unpauseContainer", SideEffectHint::SeNone, "DockerPayload!", "Unpause a paused container.")
        .with_schema(r#"{"type":"object","properties":{"containerId":{"type":"string"}},"required":["containerId"]}"#),
    BranchOpSpec::mutation_reversible("switchContainerMode", "switchContainerMode", "DockerPayload!", "Save outgoing mode's live running containers and switch to Minimum, Normal, or Maximum mode.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"targetMode":{"type":"string","enum":["minimum","normal","maximum"]},"dryRun":{"type":"boolean"},"initStrategy":{"type":"string","enum":["empty","copy_current","all_existing","custom"]},"customNames":{"type":"array","items":{"type":"string"}},"saveOutgoing":{"type":"boolean"},"applyVmResources":{"type":"boolean"},"applyVmRestart":{"type":"boolean"}},"required":["targetMode"]}"#)
        .with_example("Switch to minimum mode", "mutation { switchContainerMode(input: { targetMode: \"minimum\", dryRun: false }) { ok data } }"),
    BranchOpSpec::mutation("saveContainerModeSnapshot", SideEffectHint::SeNone, "DockerPayload!", "Save live running containers (or an explicit custom list) as the snapshot for a container mode.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"mode":{"type":"string","enum":["minimum","normal","maximum"]},"customNames":{"type":"array","items":{"type":"string"}},"source":{"type":"string"}}}"#)
        .with_example("Save current running containers to normal", "mutation { saveContainerModeSnapshot(input: { mode: \"normal\" }) { ok data } }"),
    BranchOpSpec::mutation("setContainerModeConfig", SideEffectHint::SeNone, "DockerPayload!", "Update Container Modes auto-save, confirmation, pinned containers, and optional VM resource linking.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"autoSave":{"type":"boolean"},"confirmBeforeSwitch":{"type":"boolean"},"linkVmResources":{"type":"boolean"},"autoRestartVm":{"type":"boolean"},"pinnedContainers":{"type":"array","items":{"type":"string"}},"vmProfiles":{"type":"object"}}}"#),
    BranchOpSpec::mutation("resetContainerMode", SideEffectHint::SeNone, "DockerPayload!", "Clear the saved snapshot for a container mode so the next switch runs first-time setup.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"mode":{"type":"string","enum":["minimum","normal","maximum"]}},"required":["mode"]}"#),
    BranchOpSpec::mutation("suggestContainerModeProfiles", SideEffectHint::SeNone, "DockerPayload!", "Analyze host hardware (CPU, RAM, disk, arch, SIMD) and workload to suggest AI-tuned Minimum/Normal/Maximum VM CPU/RAM profiles, optionally applying them.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"useAi":{"type":"boolean"},"apply":{"type":"boolean"},"enableLinkVm":{"type":"boolean"}}}"#)
        .with_example("Suggest hardware-aware VM profiles for modes", "mutation { suggestContainerModeProfiles(input: { profile: \"default\", useAi: true, apply: false }) { ok data } }"),
    BranchOpSpec::mutation("renameContainer", SideEffectHint::SeNone, "DockerPayload!", "Rename a Docker container."),
    BranchOpSpec::mutation("runContainer", SideEffectHint::SeNone, "DockerPayload!", "Create and run a new container from an image."),
    BranchOpSpec::mutation("containerExec", SideEffectHint::SeNone, "DockerPayload!", "Execute a non-interactive command inside a container."),
    BranchOpSpec::mutation("pullImage", SideEffectHint::SeNone, "DockerPayload!", "Pull a container image from a registry."),
    BranchOpSpec::mutation("removeImage", SideEffectHint::SeIrreversible, "DockerPayload!", "Permanently delete a Docker image."),
    BranchOpSpec::mutation("pruneImages", SideEffectHint::SeIrreversible, "DockerPayload!", "Prune dangling/unused Docker images."),
    BranchOpSpec::mutation("tagImage", SideEffectHint::SeNone, "DockerPayload!", "Tag a Docker image repository:tag."),
    BranchOpSpec::mutation("createVolume", SideEffectHint::SeNone, "DockerPayload!", "Create a Docker volume."),
    BranchOpSpec::mutation("removeVolume", SideEffectHint::SeIrreversible, "DockerPayload!", "Permanently remove a Docker volume."),
    BranchOpSpec::mutation("pruneVolumes", SideEffectHint::SeIrreversible, "DockerPayload!", "Prune unused Docker volumes."),
    BranchOpSpec::mutation("createNetwork", SideEffectHint::SeNone, "DockerPayload!", "Create a Docker network."),
    BranchOpSpec::mutation("removeNetwork", SideEffectHint::SeIrreversible, "DockerPayload!", "Permanently remove a Docker network."),
    BranchOpSpec::mutation("pruneNetworks", SideEffectHint::SeIrreversible, "DockerPayload!", "Prune unused Docker networks."),
    BranchOpSpec::mutation("dockerPrune", SideEffectHint::SeIrreversible, "DockerPayload!", "Prune unused Docker containers, images, networks, and optionally volumes."),
    BranchOpSpec::mutation_reversible("composeUp", "composeDown", "DockerPayload!", "Start services defined in a Docker Compose project directory."),
    BranchOpSpec::mutation("composeDown", SideEffectHint::SeNone, "DockerPayload!", "Stop and tear down a Docker Compose project."),
    BranchOpSpec::mutation("composeRestart", SideEffectHint::SeNone, "DockerPayload!", "Restart a Docker Compose project."),
    BranchOpSpec::mutation("composeStop", SideEffectHint::SeNone, "DockerPayload!", "Stop a Docker Compose project."),
    BranchOpSpec::mutation_reversible("composeStart", "composeStop", "DockerPayload!", "Start an existing stopped Docker Compose project."),
    BranchOpSpec::mutation("composeValidate", SideEffectHint::SeNone, "DockerPayload!", "Validate a Compose YAML configuration file."),
    BranchOpSpec::mutation("composeDiagnose", SideEffectHint::SeNone, "DockerPayload!", "Diagnose Compose stack misconfigurations and port/volume issues."),
    BranchOpSpec::mutation("composeIntel", SideEffectHint::SeNone, "DockerPayload!", "Inspect structural intelligence graph of a Compose stack."),
    BranchOpSpec::mutation("composeAutofixPropose", SideEffectHint::SeNone, "DockerPayload!", "Propose safe Compose/Dockerfile fix patches."),
    BranchOpSpec::mutation("composeAutofixApply", SideEffectHint::SeNone, "DockerPayload!", "Apply a Compose autofix patch with backup snapshot."),
    BranchOpSpec::mutation("composeAutofixUndo", SideEffectHint::SeNone, "DockerPayload!", "Restore a previously patched Compose file from backup."),
    BranchOpSpec::mutation("containerFsCleanup", SideEffectHint::SeNone, "DockerPayload!", "Clean up temporary read-only container filesystem extractions."),
    BranchOpSpec::mutation_reversible("watchStart", "watchStop", "DockerPayload!", "Start host-to-guest file watch bridge for a container bind mount."),
    BranchOpSpec::mutation("watchStop", SideEffectHint::SeNone, "DockerPayload!", "Stop a running host-to-guest file watch bridge."),
    BranchOpSpec::mutation("modelPull", SideEffectHint::SeNone, "DockerPayload!", "Pull an AI model into the local Colima model runner."),
    BranchOpSpec::mutation("modelServe", SideEffectHint::SeNone, "DockerPayload!", "Serve an AI model on a local port."),
    BranchOpSpec::mutation("modelDelete", SideEffectHint::SeIrreversible, "DockerPayload!", "Delete a local AI model."),
    BranchOpSpec::mutation("registryLogin", SideEffectHint::SeNone, "DockerPayload!", "Log in to an OCI registry via Keychain and stdin `--password-stdin`."),
    BranchOpSpec::mutation("registryLogout", SideEffectHint::SeNone, "DockerPayload!", "Log out and remove Keychain credentials for an OCI registry."),
    BranchOpSpec::mutation("registryProxySet", SideEffectHint::SeNone, "DockerPayload!", "Configure OCI registry HTTP/HTTPS/SOCKS5 proxy mode (`inherited`/`direct`/`manual`).")
        .with_schema(r#"{"type":"object","properties":{"mode":{"type":"string","enum":["inherited","direct","manual"]},"httpProxy":{"type":"string"},"httpsProxy":{"type":"string"},"noProxy":{"type":"string"}},"required":["mode"]}"#),
    BranchOpSpec::mutation("buildxCreate", SideEffectHint::SeNone, "DockerPayload!", "Create a new Docker Buildx builder instance with validated driver and platforms.")
        .with_schema(r#"{"type":"object","properties":{"name":{"type":"string"},"driver":{"type":"string","enum":["docker-container","docker","kubernetes","remote"]},"platforms":{"type":"array","items":{"type":"string"}},"use":{"type":"boolean"},"bootstrap":{"type":"boolean"}},"required":["name"]}"#),
    BranchOpSpec::mutation("buildxUse", SideEffectHint::SeNone, "DockerPayload!", "Switch the active default Docker Buildx builder."),
    BranchOpSpec::mutation("buildxRemove", SideEffectHint::SeIrreversible, "DockerPayload!", "Remove a custom Docker Buildx builder instance."),
    // Subscription
    BranchOpSpec::subscription("dockerEvents", "(topics: [String!])", "DockerEvent!", "Stream real-time Docker engine and file transfer updates."),
];

#[derive(Debug, Default)]
pub struct DockerConnector {
    cache: MutationCache,
}

impl DockerConnector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Connector for DockerConnector {
    async fn describe(&self, req: DescribeRequest, _scope: CallScope) -> NgcResult<DescribeResponse> {
        Ok(build_describe_response(
            &req,
            "docker",
            TYPES_SDL,
            OPS,
            &["Container", "Image", "Volume", "Network", "ComposeStack", "AiModel"],
            &["USES_IMAGE", "MOUNTS_VOLUME", "CONNECTED_TO", "BELONGS_TO_STACK"],
            "Docker containers, images, volumes, networks, Compose, FS & model runners",
        ))
    }

    async fn query(&self, req: QueryRequest, _scope: CallScope) -> NgcResult<BoxStream<QueryResponse>> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let op = normalize_branch_op("docker", &req.operation);
        let data: Value = match op {
            "containers" => {
                let all = arg_bool(&raw, &["all"], true);
                serde_json::to_value(containers::list_containers_inner(all).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "containerLogs" => {
                let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                let lines = arg_u32(&raw, &["lines", "tail"]).unwrap_or(200);
                Value::String(containers::container_logs(id, lines).await.map_err(to_ngc_err)?)
            }
            "inspectContainer" => {
                let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                Value::String(containers::inspect_container(id).await.map_err(to_ngc_err)?)
            }
            "containerStats" => {
                let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                Value::String(containers::container_stats(id).await.map_err(to_ngc_err)?)
            }
            "allContainerStats" => {
                Value::String(containers::all_container_stats().await.map_err(to_ngc_err)?)
            }
            "containerTop" => {
                let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                Value::String(containers::container_top(id).await.map_err(to_ngc_err)?)
            }
            "dockerDiagnose" => containers::docker_diagnose_inner().await.map_err(to_ngc_err)?,
            "diagnoseStoppedContainer" => {
                let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                serde_json::to_value(
                    container_diagnose::diagnose_stopped_container(id)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "images" => serde_json::to_value(containers::list_images_inner().await.map_err(to_ngc_err)?)
                .map_err(to_ngc_err)?,
            "imageNeeds" => {
                let image = arg_req_str(&raw, &["image", "imageName", "image_name"], "image")?;
                serde_json::to_value(image_needs::inspect_image_needs(image).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "inspectImage" => {
                let id = arg_req_str(&raw, &["imageId", "image_id", "id"], "imageId")?;
                Value::String(containers::inspect_image(id).await.map_err(to_ngc_err)?)
            }
            "volumes" => serde_json::to_value(volumes::list_volumes().await.map_err(to_ngc_err)?)
                .map_err(to_ngc_err)?,
            "inspectVolume" => {
                let name = arg_req_str(&raw, &["volumeName", "volume_name", "name"], "volumeName")?;
                Value::String(volumes::inspect_volume(name).await.map_err(to_ngc_err)?)
            }
            "networks" => serde_json::to_value(networks::list_networks().await.map_err(to_ngc_err)?)
                .map_err(to_ngc_err)?,
            "inspectNetwork" => {
                let id = arg_req_str(&raw, &["networkId", "network_id", "id"], "networkId")?;
                Value::String(networks::inspect_network(id).await.map_err(to_ngc_err)?)
            }
            "topology" => serde_json::to_value(topology::get_topology().await.map_err(to_ngc_err)?)
                .map_err(to_ngc_err)?,
            "dockerDf" => Value::String(containers::system_df().await.map_err(to_ngc_err)?),
            "composeList" => {
                serde_json::to_value(compose::list_compose_projects().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "composeLogs" => {
                let project = arg_req_str(&raw, &["projectName", "project_name", "name"], "projectName")?;
                let lines = arg_u32(&raw, &["lines", "tail"]).unwrap_or(200);
                Value::String(compose::compose_logs(project, lines).await.map_err(to_ngc_err)?)
            }
            "composePs" => {
                let project = arg_req_str(&raw, &["projectName", "project_name", "name"], "projectName")?;
                Value::String(compose::compose_ps(project).await.map_err(to_ngc_err)?)
            }
            "composeAutofixHistory" => serde_json::to_value(
                compose_autofix_apply::compose_autofix_history()
                    .await
                    .map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "containerFsBrowse" => {
                let id = arg_req_str(&raw, &["containerId", "container_id"], "containerId")?;
                let path = arg_str(&raw, &["path"], "/");
                serde_json::to_value(
                    container_fs::browse_container_fs(id, path)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "containerFsPreview" => {
                let id = arg_req_str(&raw, &["containerId", "container_id"], "containerId")?;
                let path = arg_req_str(&raw, &["path"], "path")?;
                serde_json::to_value(
                    container_fs::preview_container_file(id, path)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "watchMounts" => {
                let id = arg_req_str(&raw, &["containerId", "container_id"], "containerId")?;
                serde_json::to_value(
                    file_watch_bridge::detect_container_bind_mounts(id)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "watchList" => serde_json::to_value(
                file_watch_bridge::list_file_watch_bridges()
                    .await
                    .map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "modelsList" => {
                let profile = arg_str(&raw, &["profile"], "default");
                let runner = arg_opt_str(&raw, &["runner"])
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                serde_json::to_value(models::list_models(profile, runner).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "transfers" => serde_json::to_value(file_transfer::transfer_list().await.map_err(to_ngc_err)?)
                .map_err(to_ngc_err)?,
            "registryPresets" => {
                serde_json::to_value(registries::registry_presets()).map_err(to_ngc_err)?
            }
            "registryList" => {
                serde_json::to_value(registries::registry_list().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "registryProxyGet" => {
                serde_json::to_value(registries::registry_proxy_get().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "buildxList" => serde_json::to_value(buildx::buildx_list().await.map_err(to_ngc_err)?)
                .map_err(to_ngc_err)?,
            "buildxInspect" => {
                let name = arg_req_str(&raw, &["name"], "name")?;
                serde_json::to_value(buildx::buildx_inspect(&name).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "imageLayers" => {
                let image = arg_req_str(&raw, &["image", "imageRef", "imageId"], "image")?;
                serde_json::to_value(image_inspect::image_layers(&image).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "imageFsBrowse" => {
                let image = arg_req_str(&raw, &["image", "imageRef", "imageId"], "image")?;
                let path = arg_str(&raw, &["path"], "/");
                serde_json::to_value(
                    image_inspect::image_fs_browse(&image, &path)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "imageFsPreview" => {
                let image = arg_req_str(&raw, &["image", "imageRef", "imageId"], "image")?;
                let path = arg_req_str(&raw, &["path"], "path")?;
                serde_json::to_value(
                    image_inspect::image_fs_preview(&image, &path)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "containerModes" => {
                let profile = arg_str(&raw, &["profile"], "default");
                serde_json::to_value(
                    container_modes::get_container_modes(profile)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "previewContainerModeSwitch" => {
                let profile = arg_str(&raw, &["profile"], "default");
                let target = arg_req_str(&raw, &["targetMode", "target_mode", "mode"], "targetMode")?;
                serde_json::to_value(
                    container_modes::preview_container_mode_switch(profile, target)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            other => {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("Unknown docker query operation: {other}"),
                ));
            }
        };
        Ok(query_one(payload_map(data)?))
    }

    async fn mutate(&self, req: MutateRequest, _scope: CallScope) -> NgcResult<MutateResponse> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let raw_owned = raw.clone();
        let op = normalize_branch_op("docker", &req.operation).to_owned();

        self.cache
            .run_idempotent("docker", &req, &raw, move || async move {
                let raw = raw_owned;
                let data: Value = match op.as_str() {
                    "startContainer" => {
                        let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                        Value::String(containers::start_container(id).await.map_err(to_ngc_err)?)
                    }
                    "stopContainer" => {
                        let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                        Value::String(containers::stop_container(id).await.map_err(to_ngc_err)?)
                    }
                    "restartContainer" => {
                        let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                        Value::String(containers::restart_container(id).await.map_err(to_ngc_err)?)
                    }
                    "removeContainer" => {
                        let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                        let force = arg_bool(&raw, &["force"], false);
                        Value::String(containers::remove_container(id, force).await.map_err(to_ngc_err)?)
                    }
                    "pauseContainer" => {
                        let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                        Value::String(containers::pause_container(id).await.map_err(to_ngc_err)?)
                    }
                    "unpauseContainer" => {
                        let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                        Value::String(containers::unpause_container(id).await.map_err(to_ngc_err)?)
                    }
                    "switchContainerMode" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let target = arg_req_str(&raw, &["targetMode", "target_mode", "mode"], "targetMode")?;
                        let custom_names = raw
                            .get("customNames")
                            .or_else(|| raw.get("custom_names"))
                            .or_else(|| raw.get("input").and_then(|i| i.get("customNames")))
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            });
                        let opts = container_modes::ModeSwitchOptions {
                            dry_run: req.dry_run || arg_bool(&raw, &["dryRun", "dry_run"], false),
                            init_strategy: arg_opt_str(&raw, &["initStrategy", "init_strategy"])
                                .map(str::to_owned),
                            custom_names,
                            save_outgoing: raw
                                .get("saveOutgoing")
                                .or_else(|| raw.get("save_outgoing"))
                                .or_else(|| raw.get("input").and_then(|i| i.get("saveOutgoing")))
                                .and_then(Value::as_bool),
                            apply_vm_resources: raw
                                .get("applyVmResources")
                                .or_else(|| raw.get("apply_vm_resources"))
                                .or_else(|| raw.get("input").and_then(|i| i.get("applyVmResources")))
                                .and_then(Value::as_bool),
                            apply_vm_restart: raw
                                .get("applyVmRestart")
                                .or_else(|| raw.get("apply_vm_restart"))
                                .or_else(|| raw.get("input").and_then(|i| i.get("applyVmRestart")))
                                .and_then(Value::as_bool),
                        };
                        serde_json::to_value(
                            container_modes::switch_container_mode(profile, target, opts)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "saveContainerModeSnapshot" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let mode = arg_opt_str(&raw, &["mode"]).map(str::to_owned);
                        let source = arg_opt_str(&raw, &["source"]).map(str::to_owned);
                        let custom_names = raw
                            .get("customNames")
                            .or_else(|| raw.get("custom_names"))
                            .or_else(|| raw.get("input").and_then(|i| i.get("customNames")))
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            });
                        serde_json::to_value(
                            container_modes::save_container_mode_snapshot(
                                profile,
                                mode,
                                custom_names,
                                source,
                            )
                            .await
                            .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "setContainerModeConfig" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let input_obj = raw.get("input").unwrap_or(&raw);
                        let patch: container_modes::ModeConfigPatch =
                            serde_json::from_value(input_obj.clone()).map_err(|e| {
                                NgcErrorInfo::new(
                                    NgcErrorCode::InvalidArgument,
                                    format!("invalid setContainerModeConfig input: {e}"),
                                )
                            })?;
                        serde_json::to_value(
                            container_modes::set_container_mode_config(profile, patch)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "resetContainerMode" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let mode = arg_req_str(&raw, &["mode"], "mode")?;
                        serde_json::to_value(
                            container_modes::reset_container_mode(profile, mode)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "suggestContainerModeProfiles" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let opts = container_modes::ModeSuggestOptions {
                            use_ai: raw
                                .get("useAi")
                                .or_else(|| raw.get("use_ai"))
                                .or_else(|| raw.get("input").and_then(|i| i.get("useAi")))
                                .and_then(Value::as_bool),
                            apply: raw
                                .get("apply")
                                .or_else(|| raw.get("input").and_then(|i| i.get("apply")))
                                .and_then(Value::as_bool),
                            enable_link_vm: raw
                                .get("enableLinkVm")
                                .or_else(|| raw.get("enable_link_vm"))
                                .or_else(|| raw.get("input").and_then(|i| i.get("enableLinkVm")))
                                .and_then(Value::as_bool),
                        };
                        serde_json::to_value(
                            container_modes::suggest_container_mode_profiles(profile, opts)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "renameContainer" => {
                        let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                        let new_name = arg_req_str(&raw, &["newName", "new_name", "name"], "newName")?;
                        Value::String(
                            containers::rename_container(id, new_name)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "runContainer" => {
                        let image = arg_req_str(&raw, &["image"], "image")?;
                        let name = arg_str(&raw, &["name"], "");
                        let ports = arg_vec_str(&raw, &["ports"]);
                        let env_vars = arg_vec_str(&raw, &["envVars", "env_vars", "env"]);
                        let volumes_arg = arg_vec_str(&raw, &["volumes"]);
                        let detach = arg_bool(&raw, &["detach"], true);
                        let remove_on_exit = arg_bool(&raw, &["removeOnExit", "remove_on_exit", "rm"], false);
                        let extra_args = arg_vec_str(&raw, &["extraArgs", "extra_args"]);
                        Value::String(
                            containers::run_container(
                                image,
                                name,
                                ports,
                                env_vars,
                                volumes_arg,
                                detach,
                                remove_on_exit,
                                extra_args,
                            )
                            .await
                            .map_err(to_ngc_err)?,
                        )
                    }
                    "containerExec" => {
                        let id = arg_req_str(&raw, &["containerId", "container_id", "id"], "containerId")?;
                        let cmd = arg_req_str(&raw, &["command", "cmd"], "command")?;
                        Value::String(containers::container_exec(id, cmd).await.map_err(to_ngc_err)?)
                    }
                    "pullImage" => {
                        let image = arg_req_str(&raw, &["imageName", "image_name", "image"], "imageName")?;
                        Value::String(containers::pull_image(image).await.map_err(to_ngc_err)?)
                    }
                    "removeImage" => {
                        let id = arg_req_str(&raw, &["imageId", "image_id", "id"], "imageId")?;
                        let force = arg_bool(&raw, &["force"], false);
                        Value::String(containers::remove_image(id, force).await.map_err(to_ngc_err)?)
                    }
                    "pruneImages" => Value::String(containers::prune_images().await.map_err(to_ngc_err)?),
                    "tagImage" => {
                        let source = arg_req_str(&raw, &["source"], "source")?;
                        let target = arg_req_str(&raw, &["target"], "target")?;
                        Value::String(containers::tag_image(source, target).await.map_err(to_ngc_err)?)
                    }
                    "createVolume" => {
                        let name = arg_req_str(&raw, &["name", "volumeName", "volume_name"], "name")?;
                        let driver = arg_str(&raw, &["driver"], "local");
                        Value::String(volumes::create_volume(name, driver).await.map_err(to_ngc_err)?)
                    }
                    "removeVolume" => {
                        let name = arg_req_str(&raw, &["volumeName", "volume_name", "name"], "volumeName")?;
                        let force = arg_bool(&raw, &["force"], false);
                        Value::String(volumes::remove_volume(name, force).await.map_err(to_ngc_err)?)
                    }
                    "pruneVolumes" => Value::String(volumes::prune_volumes().await.map_err(to_ngc_err)?),
                    "createNetwork" => {
                        let name = arg_req_str(&raw, &["name", "networkName", "network_name"], "name")?;
                        let driver = arg_str(&raw, &["driver"], "bridge");
                        let subnet = arg_str(&raw, &["subnet"], "");
                        Value::String(
                            networks::create_network(name, driver, subnet)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "removeNetwork" => {
                        let id = arg_req_str(&raw, &["networkId", "network_id", "id"], "networkId")?;
                        Value::String(networks::remove_network(id).await.map_err(to_ngc_err)?)
                    }
                    "pruneNetworks" => Value::String(networks::prune_networks().await.map_err(to_ngc_err)?),
                    "dockerPrune" => {
                        let all = arg_bool(&raw, &["all", "confirm"], false);
                        Value::String(containers::system_prune(all).await.map_err(to_ngc_err)?)
                    }
                    "composeUp" => {
                        let dir = arg_req_str(&raw, &["projectDir", "project_dir"], "projectDir")?;
                        let detach = arg_bool(&raw, &["detach"], true);
                        Value::String(compose::compose_up(dir, detach).await.map_err(to_ngc_err)?)
                    }
                    "composeDown" => {
                        let name = arg_req_str(&raw, &["projectName", "project_name"], "projectName")?;
                        Value::String(compose::compose_down(name).await.map_err(to_ngc_err)?)
                    }
                    "composeRestart" => {
                        let name = arg_req_str(&raw, &["projectName", "project_name"], "projectName")?;
                        Value::String(compose::compose_restart(name).await.map_err(to_ngc_err)?)
                    }
                    "composeStop" => {
                        let name = arg_req_str(&raw, &["projectName", "project_name"], "projectName")?;
                        Value::String(compose::compose_stop(name).await.map_err(to_ngc_err)?)
                    }
                    "composeStart" => {
                        let name = arg_req_str(&raw, &["projectName", "project_name"], "projectName")?;
                        Value::String(compose::compose_start(name).await.map_err(to_ngc_err)?)
                    }
                    "composeValidate" => {
                        let file_path = arg_req_str(&raw, &["filePath", "file_path"], "filePath")?;
                        serde_json::to_value(
                            compose_diagnose::compose_validate(file_path)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "composeDiagnose" => {
                        let file_path = arg_req_str(&raw, &["filePath", "file_path"], "filePath")?;
                        serde_json::to_value(
                            compose_diagnose::compose_diagnose(file_path)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "composeIntel" => {
                        let project = arg_req_str(&raw, &["projectName", "project_name"], "projectName")?;
                        let configs = arg_vec_str(&raw, &["configFiles", "config_files"]);
                        serde_json::to_value(
                            compose_intel::inspect_compose_stack_intel(project, configs)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "composeAutofixPropose" => {
                        let file_path = arg_req_str(&raw, &["filePath", "file_path"], "filePath")?;
                        serde_json::to_value(
                            compose_autofix::compose_autofix_propose(file_path)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "composeAutofixApply" => {
                        let file_path = arg_req_str(&raw, &["filePath", "file_path"], "filePath")?;
                        let new_content = arg_req_str(&raw, &["newContent", "new_content"], "newContent")?;
                        let explanation = arg_str(&raw, &["explanation"], "Autofix applied");
                        let declared_removals =
                            arg_vec_str(&raw, &["declaredRemovals", "declared_removals"]);
                        serde_json::to_value(
                            compose_autofix_apply::compose_autofix_apply(
                                file_path,
                                new_content,
                                explanation,
                                declared_removals,
                            )
                            .await
                            .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "composeAutofixUndo" => {
                        let fix_id = arg_req_str(&raw, &["fixId", "fix_id"], "fixId")?;
                        serde_json::to_value(
                            compose_autofix_apply::compose_autofix_undo(fix_id)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "containerFsCleanup" => serde_json::to_value(
                        container_fs::cleanup_container_fs_views()
                            .await
                            .map_err(to_ngc_err)?,
                    )
                    .map_err(to_ngc_err)?,
                    "watchStart" => {
                        let id = arg_req_str(&raw, &["containerId", "container_id"], "containerId")?;
                        let host_path = arg_req_str(&raw, &["hostPath", "host_path"], "hostPath")?;
                        let guest_path = arg_req_str(&raw, &["guestPath", "guest_path"], "guestPath")?;
                        serde_json::to_value(
                            file_watch_bridge::start_file_watch_bridge(id, host_path, guest_path)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "watchStop" => {
                        let bridge_id = arg_req_str(&raw, &["bridgeId", "bridge_id"], "bridgeId")?;
                        serde_json::to_value(
                            file_watch_bridge::stop_file_watch_bridge(bridge_id)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "modelPull" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let model_name = arg_req_str(&raw, &["modelName", "model_name"], "modelName")?;
                        let runner = arg_opt_str(&raw, &["runner"])
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        Value::String(
                            models::pull_model(profile, model_name, runner)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "modelServe" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let model_name = arg_req_str(&raw, &["modelName", "model_name"], "modelName")?;
                        let port = arg_u16(&raw, &["port"]).unwrap_or(11434);
                        let runner = arg_opt_str(&raw, &["runner"])
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        Value::String(
                            models::serve_model(profile, model_name, port, runner)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "modelDelete" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let model_name = arg_req_str(&raw, &["modelName", "model_name"], "modelName")?;
                        let runner = arg_opt_str(&raw, &["runner"])
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        Value::String(
                            models::delete_model(profile, model_name, runner)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "registryLogin" => {
                        let server = arg_req_str(&raw, &["server"], "server")?;
                        let username = arg_req_str(&raw, &["username"], "username")?;
                        let password = arg_req_str(&raw, &["password"], "password")?;
                        serde_json::to_value(
                            registries::registry_login(server, username, password)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "registryLogout" => {
                        let server = arg_req_str(&raw, &["server"], "server")?;
                        registries::registry_logout(server).await.map_err(to_ngc_err)?
                    }
                    "registryProxySet" => {
                        let mode = arg_req_str(&raw, &["mode"], "mode")?;
                        let http_proxy = arg_opt_str(&raw, &["httpProxy", "http_proxy"]).map(str::to_owned);
                        let https_proxy = arg_opt_str(&raw, &["httpsProxy", "https_proxy"]).map(str::to_owned);
                        let no_proxy = arg_opt_str(&raw, &["noProxy", "no_proxy"]).map(str::to_owned);
                        serde_json::to_value(
                            registries::registry_proxy_set(mode, http_proxy, https_proxy, no_proxy)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "buildxCreate" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let driver = arg_opt_str(&raw, &["driver"]).map(str::to_owned);
                        let platforms = arg_vec_str(&raw, &["platforms", "platform"]);
                        let use_builder = arg_bool(&raw, &["use", "useBuilder", "use_builder"], true);
                        let bootstrap = arg_bool(&raw, &["bootstrap"], false);
                        serde_json::to_value(
                            buildx::buildx_create(name, driver, platforms, use_builder, bootstrap)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "buildxUse" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        buildx::buildx_use(&name).await.map_err(to_ngc_err)?
                    }
                    "buildxRemove" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        buildx::buildx_remove(&name).await.map_err(to_ngc_err)?
                    }
                    other => {
                        return Err(NgcErrorInfo::new(
                            NgcErrorCode::NotFound,
                            format!("Unknown docker mutation operation: {other}"),
                        ));
                    }
                };
                payload_map(data)
            })
            .await
    }

    async fn subscribe(&self, req: SubscribeRequest, scope: CallScope) -> NgcResult<BoxStream<Event>> {
        if normalize_branch_op("docker", &req.operation) != "dockerEvents" {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::NotFound,
                format!("Unknown docker subscription: {}", req.operation),
            ));
        }
        let topics = resolve_topics(
            req.arguments.as_ref(),
            &[
                "docker-state-updated",
                "docker-connection-lost",
                "docker-reconnected",
                "docker-unsupported-runtime",
                "container-modes-updated",
                "transfer.progress",
                "transfer.done",
                "transfer.failed",
            ],
        );
        Ok(subscribe_sse_topics_async(
            topics,
            scope.cancel,
            Some(async {
                crate::sse::fetch_current_docker_state()
                    .await
                    .map(|v| ("docker-state-updated", v))
            }),
        ))
    }
}
