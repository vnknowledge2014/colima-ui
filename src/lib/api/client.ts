import { isRunningInTauri } from "../env";
import { toAppException } from "../errors";

export const isTauri = (): boolean => {
  return isRunningInTauri();
};

/** Default API origin. The server prefers this port but falls back — see `resolveApiBase`. */
export const API_BASE = "http://127.0.0.1:11420";

/**
 * The backend binds the first free port in 11420-11429 (`api_server.rs`).
 * Probe `/api/health` across that range and cache the active base origin.
 */
const API_PORT_RANGE = Array.from({ length: 10 }, (_, i) => 11420 + i);

function firstFulfilled<T>(promises: Promise<T>[]): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    let pending = promises.length;
    if (pending === 0) {
      reject(new Error("no candidates"));
      return;
    }
    for (const p of promises) {
      p.then(resolve, () => {
        pending -= 1;
        if (pending === 0) reject(new Error("all candidates failed"));
      });
    }
  });
}

let _resolvedBase = "";
let _resolving: Promise<string> | null = null;

export function resetApiBaseCache(): void {
  _resolvedBase = "";
}

export async function resolveApiBase(): Promise<string> {
  if (_resolvedBase) return _resolvedBase;
  if (_resolving) return _resolving;

  _resolving = (async () => {
    const probe = async (port: number): Promise<string> => {
      const base = `http://127.0.0.1:${port}`;
      const res = await fetch(`${base}/api/health`, {
        signal: AbortSignal.timeout(1500),
      });
      if (!res.ok) throw new Error(`port ${port} not healthy`);
      return base;
    };

    try {
      _resolvedBase = await probe(API_PORT_RANGE[0]);
      return _resolvedBase;
    } catch {
      // Fall through to scanning the fallback port range.
    }

    try {
      _resolvedBase = await firstFulfilled(API_PORT_RANGE.slice(1).map(probe));
      return _resolvedBase;
    } catch {
      return API_BASE;
    }
  })();

  try {
    return await _resolving;
  } finally {
    _resolving = null;
  }
}

export async function apiHealth(baseOverride?: string): Promise<Record<string, unknown>> {
  const base = baseOverride ?? (await resolveApiBase());
  const res = await fetch(`${base}/api/health`, {
    signal: AbortSignal.timeout(1500),
  });
  if (!res.ok) {
    throw toAppException(`HTTP ${res.status} on /api/health`);
  }
  return (await res.json()) as Record<string, unknown>;
}

// Lazy-loaded Tauri invoke to avoid import errors in browser mode.
let _invoke: ((cmd: string, args?: Record<string, unknown>) => Promise<unknown>) | null = null;

export async function getInvoke() {
  if (_invoke) return _invoke;
  try {
    const mod = await import("@tauri-apps/api/core");
    _invoke = mod.invoke;
    return _invoke;
  } catch {
    return null;
  }
}

/**
 * Strict Tauri Thin Shell commands preserved in `src-tauri/src/lib.rs` (ARC-002).
 * All control-plane queries, mutations, and subscriptions execute via GAP (`gapClient.ts`).
 */
export const THIN_SHELL_COMMANDS = [
  "gap_execute",
  "gap_decide",
  "get_platform",
  "api_token",
  "terminal_create",
  "terminal_write",
  "terminal_resize",
  "terminal_poll_exit",
  "terminal_close",
  "image_save",
  "image_load",
  "copy_to_container",
  "copy_from_container",
  "cancel_transfer",
  "transfer_list",
  "save_diagnostic_bundle",
  "open_container_fs_readonly",
  "install_dependency",
  "configure_autostart",
  "get_autostart_status",
  "get_secret_storage_status",
  "save_ai_secret",
  "delete_ai_secret",
  "migrate_ai_secrets_to_keychain",
  "ai_chat_stream",
  "telemetry_feature_used",
  "telemetry_pro_gate_reached",
  "telemetry_checkout_opened",
] as const;

export type ThinShellCommand = (typeof THIN_SHELL_COMMANDS)[number];

/**
 * Invoke one of the preserved OS-native / binary-stream / PTY Thin Shell commands.
 * Top-level keys MUST be camelCase to match Tauri v2 deserialization.
 */
export async function invokeThinShell<T>(
  cmd: ThinShellCommand,
  args?: Record<string, unknown>,
): Promise<T> {
  if (!isTauri()) {
    throw toAppException(`Thin-shell command \`${cmd}\` requires the ColimaUI desktop shell.`);
  }
  const invoke = await getInvoke();
  if (!invoke) {
    throw toAppException(`Tauri IPC unavailable for thin-shell command \`${cmd}\`.`);
  }
  try {
    return await (invoke(cmd, args) as Promise<T>);
  } catch (err) {
    throw toAppException(err);
  }
}

// ===== API Token (for SSE/browser/HTTP GAP auth) =====

const TOKEN_STORAGE_KEY = "colima-ui.api-token";

let _cachedToken = "";

function takeTokenFromFragment(): string {
  if (typeof window === "undefined") return "";
  const hash = window.location.hash;
  if (!hash) return "";

  const params = new URLSearchParams(hash.slice(1));
  const token = params.get("token") ?? "";
  if (!token) return "";

  try {
    sessionStorage.setItem(TOKEN_STORAGE_KEY, token);
  } catch {
    // Private mode or storage disabled; keep token in memory for this load.
  }

  params.delete("token");
  const rest = params.toString();
  window.history.replaceState(
    null,
    "",
    window.location.pathname + window.location.search + (rest ? `#${rest}` : ""),
  );

  return token;
}

export async function getApiToken(): Promise<string> {
  if (_cachedToken) return _cachedToken;

  if (isTauri()) {
    const invoke = await getInvoke();
    if (invoke) {
      try {
        _cachedToken = (await invoke("api_token")) as string;
        return _cachedToken;
      } catch {
        // IPC unavailable; fall through and report empty token.
      }
    }
    return "";
  }

  const fromFragment = takeTokenFromFragment();
  if (fromFragment) {
    _cachedToken = fromFragment;
    return _cachedToken;
  }

  try {
    _cachedToken = sessionStorage.getItem(TOKEN_STORAGE_KEY) ?? "";
  } catch {
    _cachedToken = "";
  }
  return _cachedToken;
}
