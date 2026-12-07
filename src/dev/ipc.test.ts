import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (c: string, a?: unknown) => invoke(c, a) }));

import { call, clearLog, logEntries } from "./ipc";

const TOKEN = "kgd_pasted_secret_value";

describe("the portal's IPC log", () => {
  beforeEach(() => {
    invoke.mockReset();
    clearLog();
  });

  it("shows a pasted device token as redacted and still sends the real one", async () => {
    invoke.mockResolvedValue({ linked: true });
    await call("cloud_link_with_token", { token: TOKEN });

    expect(invoke).toHaveBeenCalledWith("rpc", {
      command: "cloud_link_with_token",
      args: { token: TOKEN },
    });
    const [entry] = logEntries();
    expect(entry.args).toEqual({ token: "<redacted>" });
    expect(JSON.stringify(logEntries())).not.toContain(TOKEN);
  });

  it("redacts it in a failed call's entry too", async () => {
    invoke.mockRejectedValue("the server did not accept this token");
    await expect(call("cloud_link_with_token", { token: TOKEN })).rejects.toBeTruthy();

    const [entry] = logEntries();
    expect(entry.ok).toBe(false);
    expect(JSON.stringify(logEntries())).not.toContain(TOKEN);
  });

  it("leaves every other command's arguments as they were", async () => {
    invoke.mockResolvedValue(null);
    await call("set_ui_pref", { key: "theme", value: "dark" });
    expect(logEntries()[0].args).toEqual({ key: "theme", value: "dark" });
  });
});
