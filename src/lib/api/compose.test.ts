import { describe, it, expect, vi, beforeEach } from "vitest";
import { composeApi } from "./compose";
import * as gapClient from "./gapClient";

vi.mock("./gapClient", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./gapClient")>();
  return {
    ...actual,
    gapOp: vi.fn(),
  };
});

describe("composeApi", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("composeApi.start calls composeStart mutation via GAP", async () => {
    vi.mocked(gapClient.gapOp).mockResolvedValue("Started project");

    const result = await composeApi.start("backend-stack");

    expect(gapClient.gapOp).toHaveBeenCalledWith(
      "mutation",
      "composeStart",
      { projectName: "backend-stack" },
    );
    expect(result).toBe("Started project");
  });

  it("posts GraphQL mutation body to /graphql via gapClient", async () => {
    const actualGapClient = await vi.importActual<typeof import("./gapClient")>("./gapClient");

    const originalFetch = globalThis.fetch;
    const fetchMock = vi.fn().mockImplementation(async (input: RequestInfo | URL) => {
      const u = String(input);
      if (u.endsWith("/api/health")) {
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ ok: true }),
          json: async () => ({ ok: true }),
        };
      }
      return {
        ok: true,
        status: 200,
        text: async () =>
          JSON.stringify({ data: { composeStart: { ok: true, data: "Started project" } } }),
        json: async () => ({
          data: { composeStart: { ok: true, data: "Started project" } },
        }),
      };
    });
    globalThis.fetch = fetchMock as unknown as typeof fetch;

    try {
      await actualGapClient.gapOp("mutation", "composeStart", {
        projectName: "my-stack",
      });

      const gqlCall = fetchMock.mock.calls.find(([u]) =>
        String(u).endsWith("/graphql"),
      );
      expect(gqlCall).toBeDefined();
      const [calledUrl, calledOpts] = gqlCall!;

      expect(calledUrl).toMatch(/\/graphql$/);
      expect(calledOpts?.method).toBe("POST");
      const headers = calledOpts?.headers as Record<string, string>;
      expect(headers["Content-Type"]).toBe("application/json");
      const parsedBody = JSON.parse(String(calledOpts?.body)) as {
        query: string;
        variables: { input: { projectName: string } };
      };
      expect(parsedBody.query).toContain("composeStart");
      expect(parsedBody.variables).toEqual({ input: { projectName: "my-stack" } });
    } finally {
      globalThis.fetch = originalFetch;
    }
  });
});
