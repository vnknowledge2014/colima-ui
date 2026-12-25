import { describe, it, expect, vi, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent } from "@testing-library/svelte";
import SettingsSearchBar from "./SettingsSearchBar.svelte";

describe("SettingsSearchBar", () => {
  afterEach(() => {
    cleanup();
  });

  it("filters multilingual keywords and invokes onSelect on click or Enter", async () => {
    const onSelect = vi.fn();
    render(SettingsSearchBar, {
      props: {
        sections: [
          {
            id: "registries",
            title: "Container Registries & Proxy",
            categoryLabel: "Registries & Security",
            keywords: ["proxy", "keychain", "ghcr", "đăng nhập registry"],
          },
          {
            id: "cli-installer",
            title: "Terminal CLI (cui)",
            categoryLabel: "Runtime & Containers",
            keywords: ["cli", "symlink", "terminal"],
          },
        ],
        onSelect,
      },
    });

    const input = screen.getByRole("searchbox", { name: /search settings/i });
    await fireEvent.input(input, { target: { value: "keychain" } });

    const option = await screen.findByRole("option", {
      name: /container registries & proxy/i,
    });
    expect(option).toBeInTheDocument();
    expect(option).toHaveTextContent("Registries & Security");
    expect(screen.queryByRole("option", { name: /terminal cli/i })).toBeNull();

    await fireEvent.click(option);
    expect(onSelect).toHaveBeenCalledWith("registries");
    expect(input).toHaveValue("");

    await fireEvent.input(input, { target: { value: "keychain" } });
    await fireEvent.keyDown(input, { key: "Enter" });
    expect(onSelect).toHaveBeenCalledTimes(2);
    expect(input).toHaveValue("");
  });
});
