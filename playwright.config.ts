import fs from "node:fs";
import { defineConfig } from "@playwright/test";

// Ensure local E2E loopback probes and Chromium never route through outer HTTP_PROXY env vars.
delete process.env.HTTP_PROXY;
delete process.env.http_proxy;
delete process.env.HTTPS_PROXY;
delete process.env.https_proxy;
process.env.NO_PROXY = "127.0.0.1,localhost";
process.env.no_proxy = "127.0.0.1,localhost";

const E2E_PORT = Number(process.env.E2E_PORT || 4173);
const E2E_ORIGIN = `http://127.0.0.1:${E2E_PORT}`;

const hasSystemChrome =
  !process.env.CI &&
  process.platform === "darwin" &&
  fs.existsSync("/Applications/Google Chrome.app");

export default defineConfig({
  testDir: "./e2e",
  fullyParallel: false,
  workers: 1,
  retries: process.env.CI ? 1 : 0,
  timeout: 30_000,
  reporter: [["list"], ["html", { open: "never" }]],
  use: {
    baseURL: E2E_ORIGIN,
    headless: true,
    viewport: { width: 1280, height: 800 },
    launchOptions: {
      args: ["--no-proxy-server"],
    },
    ...(hasSystemChrome ? { channel: "chrome" } : {}),
  },
  webServer: {
    command: `npm run preview -- --host 127.0.0.1 --port ${E2E_PORT} --strictPort`,
    url: E2E_ORIGIN,
    reuseExistingServer: false,
    timeout: 60_000,
  },
});
