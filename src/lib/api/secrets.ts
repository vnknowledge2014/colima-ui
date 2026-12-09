import { invokeThinShell } from "./client";
import { gapOp } from "./gapClient";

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
    invokeThinShell<SecretStorageStatus>("get_secret_storage_status"),
  save: (provider: string, apiKey: string) =>
    invokeThinShell<SecretStorageStatus>("save_ai_secret", {
      provider,
      apiKey,
    }),
  delete: (provider: string) =>
    invokeThinShell<SecretStorageStatus>("delete_ai_secret", { provider }),
  migrate: () =>
    invokeThinShell<SecretStorageStatus>("migrate_ai_secrets_to_keychain"),
};

export const tlsTrustApi = {
  getStatus: () => gapOp<TlsTrustSummary>("query", "tlsTrustStatus"),
};
