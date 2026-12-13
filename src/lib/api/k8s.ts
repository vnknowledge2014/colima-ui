import { gapOp, gapSubscribe } from "./gapClient";

export interface K8sRouteInfo {
  name: string;
  namespace: string;
  host: string;
  path: string;
  serviceName: string;
  targetPort: string;
  tlsTermination: string;
  admitted: boolean;
  age: string;
}

export interface K8sRoutesReport {
  available: boolean;
  routes: K8sRouteInfo[];
  hint?: string | null;
}

export interface WorkloadMigrationPlan {
  kind: string;
  sourceName: string;
  sourceNamespace: string;
  targetName: string;
  targetNamespace: string;
  targetContext?: string | null;
  strippedFields: string[];
  warnings: string[];
  cleanYaml: string;
}

export interface WorkloadMigrationResult {
  plan: WorkloadMigrationPlan;
  dryRun: boolean;
  applied: boolean;
  output: string;
}

// ===== Kubernetes API =====

export const k8sApi = {
  check: () =>
    gapOp<string>("query", "k8sCheck"),
  namespaces: () =>
    gapOp<string>("query", "k8sNamespaces"),
  pods: (namespace = "all") =>
    gapOp<string>("query", "k8sPods", { namespace }),
  services: (namespace = "all") =>
    gapOp<string>("query", "k8sServices", { namespace }),
  deployments: (namespace = "all") =>
    gapOp<string>("query", "k8sDeployments", { namespace }),
  podLogs: (namespace: string, pod: string, lines = 200) =>
    gapOp<string>("query", "k8sPodLogs", { namespace, pod, lines }),
  deletePod: (namespace: string, pod: string) =>
    gapOp<string>("mutation", "k8sDeletePod", { namespace, pod }),
  describe: (namespace: string, resourceType: string, name: string) =>
    gapOp<string>("query", "k8sDescribe", { namespace, resourceType, name }),
  scale: (namespace: string, deployment: string, replicas: number) =>
    gapOp<string>("mutation", "k8sScale", { namespace, deployment, replicas }),
  nodes: () =>
    gapOp<string>("query", "k8sNodes"),
  events: (namespace = "all") =>
    gapOp<string>("query", "k8sEvents", { namespace }),
  // Phase 1
  resources: (resource: string, namespace = "all") =>
    gapOp<string>("query", "k8sResources", { resource, namespace }),
  deleteResource: (resourceType: string, namespace: string, name: string) =>
    gapOp<string>("mutation", "k8sDeleteResource", { resourceType, namespace, name }),
  restart: (resourceType: string, namespace: string, name: string) =>
    gapOp<string>("mutation", "k8sRestart", { resourceType, namespace, name }),
  yaml: (resourceType: string, namespace: string, name: string) =>
    gapOp<string>("query", "k8sYaml", { resourceType, namespace, name }),
  nodesJson: () =>
    gapOp<string>("query", "k8sNodesJson"),
  eventsJson: (namespace = "all") =>
    gapOp<string>("query", "k8sEventsJson", { namespace }),
  contexts: () =>
    gapOp<string>("query", "k8sContexts"),
  currentContext: () =>
    gapOp<string>("query", "k8sCurrentContext"),
  setContext: (context: string) =>
    gapOp<string>("mutation", "k8sSetContext", { context }),
  // Phase 2
  apply: (yaml: string, namespace = "") =>
    gapOp<string>("mutation", "k8sApply", { yaml, namespace }),
  portForwardStart: (
    namespace: string,
    name: string,
    localPort: number,
    remotePort: number,
    resourceType = "pod",
  ) =>
    gapOp<string>("mutation", "k8sPfStart", {
      namespace,
      name,
      localPort,
      remotePort,
      resourceType,
    }),
  portForwardStop: (localPort: number) =>
    gapOp<string>("mutation", "k8sPfStop", { localPort }),
  portForwardList: () =>
    gapOp<string>("query", "k8sPfList"),
  exec: (namespace: string, pod: string, container = "") =>
    gapOp<string>("mutation", "k8sExec", { namespace, pod, container }),
  podContainers: (namespace: string, pod: string) =>
    gapOp<string>("query", "k8sPodContainers", { namespace, pod }),
  containerLogs: (
    namespace: string,
    pod: string,
    container = "",
    lines = 200,
    previous = false,
  ) =>
    gapOp<string>("query", "k8sContainerLogs", {
      namespace,
      pod,
      container,
      lines,
      previous,
    }),
  nodeAction: (name: string, action: string) =>
    gapOp<string>("mutation", "k8sNodeAction", { name, action }),
  // Phase 3
  genericScale: (
    resourceType: string,
    namespace: string,
    name: string,
    replicas: number,
  ) =>
    gapOp<string>("mutation", "k8sGenericScale", {
      resourceType,
      namespace,
      name,
      replicas,
    }),
  clusterHealth: () =>
    gapOp<string>("query", "k8sClusterHealth"),
  // CRDs
  crds: () =>
    gapOp<string>("query", "k8sCrds"),
  crdResources: (resource: string, namespace = "all") =>
    gapOp<string>("query", "k8sCrdResources", { resource, namespace }),
  /**
   * Stream live pod log lines over GraphQL SSE (`POST /graphql/stream`).
   * Returns a teardown function that aborts the underlying stream immediately.
   */
  streamPodLogs: (
    namespace: string,
    pod: string,
    container = "",
    tail = 50,
    handlers: {
      onLine: (line: string) => void;
      onError?: (err: unknown) => void;
      onComplete?: () => void;
    },
  ): (() => void) =>
    gapSubscribe<{ topic?: string; data?: { line?: string } }>({
      query: `subscription K8sPodLogs($namespace: String!, $pod: String!, $container: String, $tail: Int) {
  k8sPodLogStream(namespace: $namespace, pod: $pod, container: $container, tail: $tail) {
    topic
    data
  }
}`,
      operationName: "K8sPodLogs",
      variables: { namespace, pod, container: container || null, tail },
      field: "k8sPodLogStream",
      reconnect: false,
      onEvent: (ev) => {
        const line = ev?.data?.line;
        if (typeof line === "string") {
          handlers.onLine(line);
        }
      },
      onError: handlers.onError,
      onComplete: handlers.onComplete,
    }),
  // Benchmark
  benchmark: (url: string, concurrency = 5, requests = 50, method = "GET") =>
    gapOp<string>("query", "k8sBenchmark", { url, concurrency, requests, method }),
  // Podbag P1: OpenShift Routes + Clean Workload Migration
  routes: (namespace = "all") =>
    gapOp<K8sRoutesReport>("query", "k8sRoutes", { namespace }),
  workloadExport: (input: {
    kind: string;
    namespace: string;
    name: string;
    targetNamespace?: string;
    newName?: string;
    stripNodeAffinity?: boolean;
  }) => gapOp<WorkloadMigrationPlan>("query", "k8sWorkloadExport", input),
  workloadMigrate: (input: {
    kind: string;
    sourceNamespace: string;
    name: string;
    targetContext?: string;
    targetNamespace?: string;
    newName?: string;
    stripNodeAffinity?: boolean;
    dryRun?: boolean;
  }) => gapOp<WorkloadMigrationResult>("mutation", "k8sWorkloadMigrate", input),
};

// ===== Kind API =====

export const kindApi = {
  list: () =>
    gapOp<string>("query", "kindList"),
  create: (name: string, image = "") =>
    gapOp<string>("mutation", "kindCreate", { name, image }),
  delete: (name: string) =>
    gapOp<string>("mutation", "kindDelete", { name }),
};
