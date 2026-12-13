import { gapOp } from "./gapClient";

export interface RegistryPreset {
  id: string;
  name: string;
  server: string;
  category: string;
  hint: string;
}

export interface RegistryAccountSummary {
  server: string;
  username: string;
  storedInKeychain: boolean;
  hasDockerAuth: boolean;
  loggedInAt?: string | null;
}

export interface RegistryProxyConfig {
  mode: "inherited" | "direct" | "manual" | string;
  httpProxy: string;
  httpsProxy: string;
  noProxy: string;
}

export const registriesApi = {
  presets: async (): Promise<RegistryPreset[]> => {
    const raw = await gapOp<RegistryPreset[]>("query", "registryPresets");
    return Array.isArray(raw) ? raw : [];
  },

  list: async (): Promise<RegistryAccountSummary[]> => {
    const raw = await gapOp<RegistryAccountSummary[]>("query", "registryList");
    return Array.isArray(raw) ? raw : [];
  },

  login: (server: string, username: string, password: string) =>
    gapOp<RegistryAccountSummary>("mutation", "registryLogin", {
      server,
      username,
      password,
    }),

  logout: (server: string) =>
    gapOp<{ loggedOut: boolean; server: string }>("mutation", "registryLogout", {
      server,
    }),

  getProxy: () => gapOp<RegistryProxyConfig>("query", "registryProxyGet"),

  setProxy: (input: {
    mode: string;
    httpProxy?: string;
    httpsProxy?: string;
    noProxy?: string;
  }) => gapOp<RegistryProxyConfig>("mutation", "registryProxySet", { ...input }),
};
