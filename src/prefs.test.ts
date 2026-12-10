import { beforeEach, describe, expect, it, vi } from "vitest";

/**
 * The light theme is gone, so its cached choice has to go too: `kage.theme`
 * is removed once at start, and `loadPrefs` never writes it back.
 */

const call = vi.hoisted(() => vi.fn());
vi.mock("./bridge", () => ({ call, hasDevCommands: vi.fn(), assetUrl: (p: string) => p }));

import { forgetThemeCache, loadPrefs } from "./prefs";

beforeEach(() => {
  localStorage.clear();
  call.mockReset();
});

describe("forgetThemeCache", () => {
  it("removes kage.theme and leaves the other cached preferences", () => {
    localStorage.setItem("kage.theme", "light");
    localStorage.setItem("kage.defaultSort", "oldest");

    forgetThemeCache();

    expect(localStorage.getItem("kage.theme")).toBeNull();
    expect(localStorage.getItem("kage.defaultSort")).toBe("oldest");
  });
});

describe("loadPrefs", () => {
  it("ignores a stored theme and does not write it to the cache", async () => {
    call.mockResolvedValue({ theme: "light", defaultSort: "oldest" });

    const prefs = await loadPrefs();

    expect(prefs).not.toHaveProperty("theme");
    expect(prefs.defaultSort).toBe("oldest");
    expect(localStorage.getItem("kage.theme")).toBeNull();
    expect(localStorage.getItem("kage.defaultSort")).toBe("oldest");
  });
});
