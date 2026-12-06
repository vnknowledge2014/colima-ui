import { call } from "./client";

export interface SecretStorageStatus {
  backend: string;
  storedProviders: string[];
  migratedCount: number;
  plaintextRemaining: number;
}

export interface TlsTrustSummary {
  osRootsLoaded: number;
  mozillaRootsLoaded: number;
  customEnvRootsLoaded: number;
  totalRoots: number;
  osErrors: string[];
  customCaEnvVar: string | null;
}

export const secretsApi = {
  getStatus: () =>
    call<SecretStorageStatus>(
      "get_secret_storage_status",
      undefined,
      "GET",
      "/api/secrets/status",
    ),
  save: (provider: string, apiKey: string) =>
    call<SecretStorageStatus>(
      "save_ai_secret",
      { provider, apiKey },
      "POST",
      "/api/secrets/save",
      undefined,
      { provider, api_key: apiKey },
    ),
  delete: (provider: string) =>
    call<SecretStorageStatus>(
      "delete_ai_secret",
      { provider },
      "POST",
      "/api/secrets/delete",
      undefined,
      { provider },
    ),
  migrate: () =>
    call<SecretStorageStatus>(
      "migrate_ai_secrets_to_keychain",
      undefined,
      "POST",
      "/api/secrets/migrate",
    ),
};

export const tlsTrustApi = {
  getStatus: () =>
    call<TlsTrustSummary>(
      "get_tls_trust_status",
      undefined,
      "GET",
      "/api/tls/trust-status",
    ),
};
