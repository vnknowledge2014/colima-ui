#!/usr/bin/env node
/**
 * Live Desktop App & CLI Smoke Suite (`npm run test:e2e:app`).
 *
 * Verifies the running ColimaUI desktop app HTTP/GAP gateway (`127.0.0.1:11420..11429`),
 * loop-back Ollama model discovery, GraphQL v2.0.1 receipts, CUA & Router v2, M21 Adaptive Engine, MetaGraph, protobuf integer
 * deserialization on `startInstance`, and the installed `cui` binary.
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const CARGO_BIN_CUI = path.join(os.homedir(), ".cargo", "bin", "cui");
const STATE_DIR = path.join(os.homedir(), ".colima-ui");

function readFileTrimmed(p) {
  return fs.readFileSync(p, "utf8").trim();
}

function assert(cond, msg) {
  if (!cond) {
    throw new Error(`Assertion failed: ${msg}`);
  }
}

async function resolveLiveBase() {
  const portFile = path.join(STATE_DIR, "api_port");
  const candidates = [];
  if (fs.existsSync(portFile)) {
    const p = Number.parseInt(readFileTrimmed(portFile), 10);
    if (Number.isInteger(p) && p >= 11420 && p <= 11429) {
      candidates.push(p);
    }
  }
  for (let p = 11420; p <= 11429; p += 1) {
    if (!candidates.includes(p)) candidates.push(p);
  }

  for (const port of candidates) {
    const base = `http://127.0.0.1:${port}`;
    try {
      const res = await fetch(`${base}/api/health`, {
        signal: AbortSignal.timeout(2000),
      });
      if (res.ok) {
        const json = await res.json();
        return { base, health: json };
      }
    } catch {
      // Try next port
    }
  }
  throw new Error(
    "ColimaUI desktop gateway is not listening on 127.0.0.1:11420..11429. Launch ColimaUI.app first.",
  );
}

async function postGraphql(base, token, payload) {
  const res = await fetch(`${base}/graphql`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${token}`,
    },
    body: JSON.stringify(payload),
    signal: AbortSignal.timeout(10_000),
  });
  const body = await res.json();
  return { status: res.status, body };
}

async function main() {
  const { base, health } = await resolveLiveBase();
  assert(health.ok === true, `/api/health ok flag (${JSON.stringify(health)})`);
  assert(
    health.protocol === "gap-v2.0.1",
    `/api/health protocol expected gap-v2.0.1, got ${health.protocol}`,
  );
  console.log(`✅ /api/health (${base}): ${JSON.stringify(health)}`);

  const tokenPath = path.join(STATE_DIR, "api_token");
  assert(fs.existsSync(tokenPath), `Missing API token file at ${tokenPath}`);
  const token = readFileTrimmed(tokenPath);
  assert(token.length >= 16, "API token unexpectedly short");

  // Discovery endpoints
  for (const endpoint of [
    "/.well-known/gap-jwks.json",
    "/.well-known/agent-card.json",
    "/ag-ui/capabilities",
  ]) {
    const needsAuth = endpoint !== "/.well-known/gap-jwks.json";
    const res = await fetch(`${base}${endpoint}`, {
      headers: needsAuth ? { Authorization: `Bearer ${token}` } : {},
      signal: AbortSignal.timeout(3000),
    });
    assert(res.ok, `${endpoint} returned HTTP ${res.status}`);
    await res.json();
  }
  console.log("✅ Discovery endpoints (/gap-jwks.json, /agent-card.json, /ag-ui/capabilities) OK");

  // __metaGraph
  const mg = await postGraphql(base, token, {
    query:
      "query { __metaGraph { generation groupCount tokensEstimate branches { id operationCount } } }",
  });
  assert(mg.status === 200, `__metaGraph HTTP ${mg.status}`);
  const branches = mg.body?.data?.__metaGraph?.branches ?? [];
  const totalOps = branches.reduce((acc, b) => acc + (b.operationCount || 0), 0);
  assert(branches.length === 8, `expected 8 branches, got ${branches.length}`);
  assert(totalOps === 321, `expected 321 operations, got ${totalOps}`);
  console.log(`✅ __metaGraph OK: ${branches.length} branches, ${totalOps} ops`);

  // gapStatus + signed executionReceipt + extensions.gap.cost
  const st = await postGraphql(base, token, {
    query: "query { gapStatus { ok data } }",
    extensions: { gap: { features: ["executionReceipt"] } },
  });
  assert(st.status === 200, `gapStatus HTTP ${st.status}`);
  assert(
    st.body?.data?.gapStatus?.data?.protocolVersion === "2.0.1",
    `gapStatus protocolVersion mismatch: ${JSON.stringify(st.body)}`,
  );
  const adapt = st.body?.data?.gapStatus?.data?.adaptiveEngine;
  assert(
    adapt &&
      adapt.logicalCores >= 1 &&
      adapt.cedarBitsetEval === true &&
      adapt.redactorAutomaton === true,
    `gapStatus expected valid M21 adaptiveEngine telemetry: ${JSON.stringify(st.body)}`,
  );
  assert(
    st.body?.data?.gapStatus?.data?.operationCacheEnabled === true,
    `gapStatus expected operationCacheEnabled === true: ${JSON.stringify(st.body)}`,
  );
  assert(
    st.body?.data?.gapStatus?.data?.ipcFraming === "gapb-v1+ndjson",
    `gapStatus expected ipcFraming === "gapb-v1+ndjson": ${JSON.stringify(st.body)}`,
  );
  assert(
    typeof st.body?.extensions?.gap?.cost?.actual === "number",
    `missing extensions.gap.cost.actual: ${JSON.stringify(st.body?.extensions)}`,
  );
  const receiptExt =
    st.body?.extensions?.executionReceipt ?? st.body?.extensions?.gap?.receipt;
  assert(
    Boolean(receiptExt && (receiptExt.id || receiptExt.receiptId)),
    `missing execution receipt extension: ${JSON.stringify(st.body?.extensions)}`,
  );
  console.log("✅ gapStatus + v2.0.1 fast-path + M21 adaptive + cost extension + W3C VC receipt OK");

  // GAP v2.0.1 (M19) CUA fail-closed status & System-1 Router v2 query
  const cuaRes = await postGraphql(base, token, {
    query: "query { gapCuaStatus { ok data } gapRouterConfig { ok data } }",
  });
  assert(
    cuaRes.status === 200 && !cuaRes.body?.errors?.length,
    `gapCuaStatus/gapRouterConfig failed: ${JSON.stringify(cuaRes.body)}`,
  );
  assert(
    cuaRes.body?.data?.gapCuaStatus?.data?.responseCacheExcludesCua === true,
    `expected responseCacheExcludesCua === true: ${JSON.stringify(cuaRes.body)}`,
  );
  assert(
    cuaRes.body?.data?.gapRouterConfig?.ok === true,
    `gapRouterConfig ok flag missing: ${JSON.stringify(cuaRes.body)}`,
  );

  // Container Modes (Minimum / Normal / Maximum) live query + dry-run
  const modesRes = await postGraphql(base, token, {
    query:
      'query { containerModes(input: { profile: "default" }) { ok data } previewContainerModeSwitch(input: { profile: "default", targetMode: "minimum" }) { ok data } }',
  });
  assert(
    modesRes.status === 200 && !modesRes.body?.errors?.length,
    `containerModes failed: ${JSON.stringify(modesRes.body)}`,
  );
  assert(
    Array.isArray(modesRes.body?.data?.containerModes?.data?.modes) &&
      modesRes.body.data.containerModes.data.modes.length === 3,
    `expected 3 container modes: ${JSON.stringify(modesRes.body)}`,
  );
  console.log("✅ containerModes + previewContainerModeSwitch OK");
  console.log("✅ gapCuaStatus + gapRouterConfig (v2.0.1 / M19) OK");

  // OTP Supervisor, ProfileActors, gap-balance Circuit Breakers & LMAX Event Ring health
  const supRes = await postGraphql(base, token, {
    query: "query { supervisorHealth { ok data } }",
  });
  assert(
    supRes.status === 200 && !supRes.body?.errors?.length,
    `supervisorHealth failed: ${JSON.stringify(supRes.body)}`,
  );
  const supData = supRes.body?.data?.supervisorHealth?.data;
  assert(
    supRes.body?.data?.supervisorHealth?.ok === true &&
      supData &&
      typeof supData.supervisor === "object" &&
      typeof supData.profileActors === "object" &&
      Array.isArray(supData.circuitBreakers?.services) &&
      supData.eventRing?.ringEngine === "gap-core::SpmcBroadcastRing",
    `supervisorHealth payload incomplete: ${JSON.stringify(supRes.body)}`,
  );
  console.log(
    `✅ supervisorHealth OK (workers=${supData.supervisor?.workers?.length ?? 0}, breakers=${supData.circuitBreakers.services.length}, ring=${supData.eventRing.ringEngine})`,
  );

  // GAP v2.0.1 (M18/M19 RTE-047) System-1 decide with 2-key {true, false} NOUL criteria
  const decideRes = await postGraphql(base, token, {
    query: `query {
      gap {
        decide(input: {
          state: { ready: true, healthy: true }
          questions: [{
            key: "safe_restart"
            kind: NOUL
            instructions: "Allow safe restart?"
            criteria: [
              { key: "true", description: "Healthy and ready" }
              { key: "false", description: "Critical error" }
            ]
          }]
        }) {
          status
          outputTokens
          answers { key noul yes confidence }
        }
      }
    }`,
  });
  assert(
    decideRes.status === 200 && !decideRes.body?.errors?.length,
    `gap.decide NOUL criteria failed: ${JSON.stringify(decideRes.body)}`,
  );
  const decPayload = decideRes.body?.data?.gap?.decide;
  assert(
    decPayload?.outputTokens === 0 && decPayload?.answers?.[0]?.yes === true,
    `unexpected gap.decide response: ${JSON.stringify(decPayload)}`,
  );
  console.log("✅ gap.decide v2.0.1 NOUL true/false criteria OK (outputTokens=0)");

  // Protobuf int normalization on startInstance
  const startTest = await postGraphql(base, token, {
    query:
      "mutation ColimastartInstance($input: JSON) { startInstance(input: $input) { ok data } }",
    operationName: "ColimastartInstance",
    variables: {
      input: {
        config: {
          profile: "../invalid-profile",
          cpus: 8,
          memory: 24,
          disk: 80,
        },
      },
    },
  });
  const startErrors = (startTest.body?.errors ?? []).map((e) => e.message).join(" | ");
  assert(startErrors.length > 0, "expected profile validation error for ../invalid-profile");
  assert(
    !startErrors.includes("floating point") && !startErrors.includes("expected u32"),
    `protobuf int regression on startInstance: ${startErrors}`,
  );
  console.log("✅ startInstance protobuf int normalization OK");

  // Ollama local model listing bypasses HTTP_PROXY
  let ollamaUp;
  try {
    const check = await fetch("http://127.0.0.1:11434/api/tags", {
      signal: AbortSignal.timeout(1500),
    });
    ollamaUp = check.ok;
  } catch {
    ollamaUp = false;
  }
  if (ollamaUp) {
    const mods = await postGraphql(base, token, {
      query:
        "query ColimaaiModels($input: JSON) { aiModels(input: $input) { ok data } }",
      operationName: "ColimaaiModels",
      variables: {
        input: { provider: "ollama-local", apiKey: "", endpoint: "" },
      },
    });
    assert(
      !mods.body?.errors?.length,
      `aiModels(ollama-local) failed while Ollama daemon is running: ${JSON.stringify(mods.body?.errors)}`,
    );
    const modelList = JSON.parse(mods.body?.data?.aiModels?.data || "[]");
    assert(
      Array.isArray(modelList) && modelList.length > 0,
      `expected >= 1 Ollama local model, got: ${JSON.stringify(modelList)}`,
    );
    console.log(`✅ aiModels(ollama-local) loopback OK (${modelList.length} models)`);
  } else {
    console.log("ℹ️ Ollama daemon not running on 127.0.0.1:11434 — skipping live Ollama check");
  }

  // CLI binary check (`cui`)
  const cuiBin = fs.existsSync(CARGO_BIN_CUI) ? CARGO_BIN_CUI : "cui";
  const verOut = execFileSync(cuiBin, ["--version"], { encoding: "utf8" }).trim();
  const pkgVer = JSON.parse(
    fs.readFileSync(path.resolve("package.json"), "utf8"),
  ).version;
  assert(
    verOut.includes(pkgVer),
    `Expected '${cuiBin} --version' to include '${pkgVer}', got '${verOut}'`,
  );
  const vmJsonRaw = execFileSync(cuiBin, ["vm", "ls", "--json"], {
    encoding: "utf8",
  }).trim();
  const vmParsed = JSON.parse(vmJsonRaw);
  assert(
    Array.isArray(vmParsed) || (vmParsed && typeof vmParsed === "object"),
    "cui vm ls --json did not return valid JSON",
  );
  console.log(`✅ CLI binary OK (${verOut})`);
}

main().catch((err) => {
  console.error(`❌ Desktop smoke suite failed: ${err.message}`);
  process.exit(1);
});
