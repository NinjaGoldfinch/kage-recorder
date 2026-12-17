import { mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CloudPolicy, CloudStatus } from "../../contract/types";
import { refreshCloudPolicy, refreshCloudStatus } from "../../stores/uploads.svelte";
import { mockTransport } from "../../transport/mock";
import Cloud from "./Cloud.svelte";

/**
 * Settings → Cloud: linking by a pasted token, unlinking, and the plan. The
 * token is the one secret the window ever handles, so most of this is about
 * where it does not go: the field is empty after every press of Link, whether
 * it linked, was refused, or was never sent.
 */

const UNLINKED: CloudStatus = {
  linked: false,
  api_base: "https://api.kagerec.gg",
  display_name: null,
  plan: null,
  usage: null,
  error: null,
  uploads_paused: false,
};
const LINKED: CloudStatus = {
  linked: true,
  api_base: "https://api.kagerec.gg",
  display_name: "Ada",
  plan: {
    id: "free",
    status: "active",
    quota_bytes: 5 * 1024 ** 3,
    max_vod_bytes: 2 * 1024 ** 3,
    retention_days: null,
    max_devices: 2,
  },
  usage: { used_bytes: 1024 ** 3, reserved_bytes: 0, vod_count: 2 },
  error: null,
  uploads_paused: false,
};

let host: HTMLElement;
let instance: Record<string, unknown>;
const sent: { command: string; args?: Record<string, unknown> }[] = [];
const overrides = new Map<string, () => unknown>();
const realInvoke = mockTransport.invoke.bind(mockTransport);
const settle = () => new Promise((r) => setTimeout(r, 20));
const calls = (command: string) => sent.filter((s) => s.command === command);

beforeEach(() => {
  sent.length = 0;
  overrides.clear();
  vi.spyOn(mockTransport, "invoke").mockImplementation((command, args) => {
    sent.push({ command, args });
    const override = overrides.get(command);
    if (override) return Promise.resolve(override()) as never;
    return realInvoke(command, args);
  });
  host = document.createElement("div");
  document.body.append(host);
});

afterEach(async () => {
  await unmount(instance, { outro: false });
  host.remove();
  vi.restoreAllMocks();
});

async function render(status: CloudStatus | null) {
  if (status) {
    overrides.set("cloud_status", () => status);
    await refreshCloudStatus();
  }
  await refreshCloudPolicy();
  instance = mount(Cloud, { target: host });
  await settle();
  return host;
}

const field = () => host.querySelector<HTMLInputElement>("#cloud-token") as HTMLInputElement;
const linkButton = () =>
  [...host.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === "Link",
  ) as HTMLButtonElement;

async function typeAndLink(value: string) {
  field().value = value;
  field().dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  linkButton().click();
  await settle();
}

// First: the store holds the last answer for the rest of the file.
describe("before the first answer", () => {
  it("says it is reading", async () => {
    await render(null);
    expect(host.textContent).toContain("Reading the account…");
  });
});

describe("when the account cannot be read", () => {
  it("says so instead of reading for ever", async () => {
    overrides.set("cloud_status", () => {
      throw new Error("could not load the stored token");
    });
    await refreshCloudStatus();
    instance = mount(Cloud, { target: host });
    await settle();
    expect(host.textContent).toContain(
      "Couldn't read the account: could not load the stored token",
    );
    expect(host.textContent).not.toContain("Reading the account…");
  });
});

describe("not linked", () => {
  it("has the link card with the owner's words, and a plan card that waits", async () => {
    await render(UNLINKED);
    expect(host.textContent).toContain("Link this PC");
    expect(host.textContent?.replace(/\s+/g, " ")).toContain(
      "Uploading needs this PC linked to your Kage account. Make a device token on kagerec.gg under Account → Devices, and paste it here. Recording works the same whether or not this PC is linked.",
    );
    expect(field().placeholder).toBe("kgd_…");
    expect(field().type).toBe("password");
    expect(field().autocomplete).toBe("off");
    expect(host.textContent).toContain("Shows once this PC is linked.");
  });

  it("refuses a value that is not a device token without asking the daemon, and clears the field", async () => {
    await render(UNLINKED);
    await typeAndLink("not-a-token");
    expect(calls("cloud_link_with_token")).toHaveLength(0);
    expect(host.querySelector(".cloud-token-error")?.textContent).toBe(
      "That is not a device token. A device token starts with kgd_.",
    );
    expect(field().getAttribute("aria-describedby")).toBe("cloud-token-error");
    expect(field().value).toBe("");
  });

  it("takes the shape error away once the person types again", async () => {
    await render(UNLINKED);
    await typeAndLink("nope");
    expect(host.querySelector(".cloud-token-error")).not.toBeNull();
    field().value = "k";
    field().dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    expect(host.querySelector(".cloud-token-error")).toBeNull();
  });

  it("clears the field after a link, and sends the token once", async () => {
    overrides.set("cloud_link_with_token", () => LINKED);
    await render(UNLINKED);
    await typeAndLink("  kgd_a_real_looking_token ");
    expect(calls("cloud_link_with_token")).toEqual([
      { command: "cloud_link_with_token", args: { token: "kgd_a_real_looking_token" } },
    ]);
    expect(host.textContent).toContain("Linked as Ada");
    expect(host.textContent).not.toContain("kgd_a_real_looking_token");
    expect(host.querySelector("#cloud-token")).toBeNull();
  });

  it("clears the field after the daemon refuses, and says its words", async () => {
    overrides.set("cloud_link_with_token", () => {
      throw new Error("the server did not accept that token");
    });
    await render(UNLINKED);
    await typeAndLink("kgd_refused");
    expect(field().value).toBe("");
    expect(host.querySelector(".cloud-token-error")?.textContent).toBe(
      "the server did not accept that token",
    );
    expect(host.textContent).not.toContain("kgd_refused");
  });

  it("takes the daemon's refusal away once the person types again", async () => {
    overrides.set("cloud_link_with_token", () => {
      throw new Error("the server did not accept that token");
    });
    await render(UNLINKED);
    await typeAndLink("kgd_refused");
    expect(host.querySelector(".cloud-token-error")).not.toBeNull();
    field().value = "k";
    field().dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    expect(host.querySelector(".cloud-token-error")).toBeNull();
  });
});

describe("linked", () => {
  it("shows the account, the server, and the plan with its bar", async () => {
    await render(LINKED);
    expect(host.textContent).toContain("Linked as Ada");
    expect(host.textContent).toContain(
      "This PC uploads to that account. The token is kept by Kage and never shown again.",
    );
    expect(host.querySelector(".cloud-server")?.textContent).toBe("https://api.kagerec.gg");
    expect(host.textContent).toContain("Plan and storage");
    expect(host.textContent?.replace(/\s+/g, " ")).toContain("1.0 GB of 5.0 GB used");
    expect(host.textContent).toContain("Largest upload");
    expect(host.textContent).not.toContain("Largest VOD");
    expect(host.textContent).toContain("2.0 GB");
    expect(host.textContent).toContain("Up to 2");
    expect(host.querySelector(".usage-line")).not.toBeNull();
    expect(host.querySelector(".usage-track")).not.toBeNull();
  });

  it("says no limit and draws no track on a plan with no limit", async () => {
    await render({
      ...LINKED,
      plan: { ...(LINKED.plan as NonNullable<CloudStatus["plan"]>), quota_bytes: 2 ** 53 },
      usage: { used_bytes: Math.round(4.7 * 1024 ** 3), reserved_bytes: 0, vod_count: 2 },
    });
    const text = host.textContent?.replace(/\s+/g, " ") ?? "";
    expect(text).toContain("4.7 GB used · no limit");
    expect(text).not.toContain(" of ");
    expect(text).not.toContain("free of");
    expect(host.querySelector(".usage-line")).not.toBeNull();
    expect(host.querySelector(".usage-track")).toBeNull();
  });

  it("says Not known yet, with no bar, when the server could not be asked", async () => {
    await render({ ...LINKED, plan: null, usage: null, error: "the server did not answer" });
    expect(host.textContent).toContain("Not known yet");
    expect(host.textContent).toContain("The server could not be asked: the server did not answer");
    expect(host.querySelector(".usage-line")).toBeNull();
  });

  it("unlinks in two steps", async () => {
    await render(LINKED);
    const unlink = () =>
      [...host.querySelectorAll("button")].find((b) =>
        /^Unlink/.test(b.textContent?.trim() ?? ""),
      ) as HTMLButtonElement;
    expect(unlink().textContent?.trim()).toBe("Unlink");
    unlink().click();
    await settle();
    expect(unlink().textContent?.trim()).toBe("Unlink?");
    expect(calls("cloud_unlink")).toHaveLength(0);
    overrides.set("cloud_unlink", () => UNLINKED);
    unlink().click();
    await settle();
    expect(calls("cloud_unlink")).toHaveLength(1);
    expect(host.textContent).toContain("Link this PC");
  });

  describe("automatic upload", () => {
    const OFF: CloudPolicy = {
      trigger: "off",
      min_duration_s: 300,
      include_custom: false,
      max_upload_kbps: null,
      metered: "pause",
      audio: "mix",
    };
    const radio = (label: string) =>
      [...host.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find(
        (b) => b.textContent?.trim() === label,
      ) as HTMLButtonElement;
    const minutesField = () =>
      host.querySelector<HTMLInputElement>('input[type="number"]') as HTMLInputElement;
    const customSwitch = () =>
      host.querySelector<HTMLInputElement>('input[role="switch"]') as HTMLInputElement;
    const change = async (el: HTMLInputElement, value: string) => {
      el.value = value;
      el.dispatchEvent(new Event("change", { bubbles: true }));
      await settle();
    };

    it("shows only while linked", async () => {
      await render(LINKED);
      expect(host.textContent).toContain("Automatic upload");
      await unmount(instance, { outro: false });
      host.innerHTML = "";
      await render(UNLINKED);
      expect(host.textContent).not.toContain("Automatic upload");
    });

    it("disables the filters while the policy is off", async () => {
      overrides.set("cloud_get_policy", () => OFF);
      await render(LINKED);
      expect(radio("Off").getAttribute("aria-checked")).toBe("true");
      expect(minutesField().disabled).toBe(true);
      expect(customSwitch().disabled).toBe(true);
      expect(radio("Ranked").disabled).toBe(false);
    });

    it("sends the whole struct when a policy is chosen", async () => {
      overrides.set("cloud_get_policy", () => OFF);
      await render(LINKED);
      radio("Ranked").click();
      await settle();
      expect(calls("cloud_set_policy")[calls("cloud_set_policy").length - 1]?.args).toEqual({
        policy: {
          trigger: "ranked",
          min_duration_s: 300,
          include_custom: false,
          max_upload_kbps: null,
          metered: "pause",
          audio: "mix",
        },
      });
      expect(radio("Ranked").getAttribute("aria-checked")).toBe("true");
      expect(minutesField().disabled).toBe(false);
    });

    it("sends minutes as seconds", async () => {
      overrides.set("cloud_get_policy", () => ({ ...OFF, trigger: "everything" }));
      await render(LINKED);
      await change(minutesField(), "10");
      expect(calls("cloud_set_policy")[calls("cloud_set_policy").length - 1]?.args).toEqual({
        policy: {
          trigger: "everything",
          min_duration_s: 600,
          include_custom: false,
          max_upload_kbps: null,
          metered: "pause",
          audio: "mix",
        },
      });
    });

    it("shows a stored half minute rounded and sends nothing until it is changed", async () => {
      overrides.set("cloud_get_policy", () => ({
        ...OFF,
        trigger: "everything",
        min_duration_s: 90,
      }));
      await render(LINKED);
      expect(minutesField().value).toBe("2");
      await change(minutesField(), "2");
      expect(calls("cloud_set_policy")).toHaveLength(0);
      await change(minutesField(), "3");
      expect(calls("cloud_set_policy")).toHaveLength(1);
    });

    it("sends the custom games switch with the rest of the struct", async () => {
      overrides.set("cloud_get_policy", () => ({ ...OFF, trigger: "pinned" }));
      await render(LINKED);
      customSwitch().click();
      await settle();
      expect(calls("cloud_set_policy")[calls("cloud_set_policy").length - 1]?.args).toEqual({
        policy: {
          trigger: "pinned",
          min_duration_s: 300,
          include_custom: true,
          max_upload_kbps: null,
          metered: "pause",
          audio: "mix",
        },
      });
    });

    it("puts back the stored value when the daemon refuses", async () => {
      overrides.set("cloud_get_policy", () => OFF);
      overrides.set("cloud_set_policy", () => {
        throw new Error("the shortest game can be at most 60 minutes");
      });
      await render(LINKED);
      radio("Everything").click();
      await settle();
      expect(radio("Off").getAttribute("aria-checked")).toBe("true");
      expect(radio("Everything").getAttribute("aria-checked")).toBe("false");
    });

    it("reverts a minimum that is not a number in range", async () => {
      overrides.set("cloud_get_policy", () => ({ ...OFF, trigger: "everything" }));
      await render(LINKED);
      await change(minutesField(), "99");
      expect(calls("cloud_set_policy")).toHaveLength(0);
      expect(minutesField().value).toBe("5");
    });
  });
  describe("network", () => {
    const POLICY: CloudPolicy = {
      trigger: "off",
      min_duration_s: 300,
      include_custom: false,
      max_upload_kbps: null,
      metered: "pause",
      audio: "mix",
    };
    const limitSwitch = () =>
      host.querySelector<HTMLInputElement>(
        'input[aria-label="Limit upload speed"]',
      ) as HTMLInputElement;
    const limitField = () =>
      host.querySelector<HTMLInputElement>(
        'input[aria-label="Upload speed limit, in megabits a second"]',
      ) as HTMLInputElement;
    const meteredRadio = (label: string) =>
      [
        ...host.querySelectorAll<HTMLButtonElement>(
          '[aria-label="On a metered connection"] [role="radio"]',
        ),
      ].find((b) => b.textContent?.trim() === label) as HTMLButtonElement;
    const audioRadio = (label: string) =>
      [
        ...host.querySelectorAll<HTMLButtonElement>('[aria-label="Audio uploaded"] [role="radio"]'),
      ].find((b) => b.textContent?.trim() === label) as HTMLButtonElement;
    const lastPolicy = () => calls("cloud_set_policy")[calls("cloud_set_policy").length - 1]?.args;
    const change = async (el: HTMLInputElement, value: string) => {
      el.value = value;
      el.dispatchEvent(new Event("change", { bubbles: true }));
      await settle();
    };

    it("shows only while linked", async () => {
      await render(LINKED);
      expect(host.textContent).toContain("Limit upload speed");
      await unmount(instance, { outro: false });
      host.innerHTML = "";
      await render(UNLINKED);
      expect(host.textContent).not.toContain("Limit upload speed");
    });

    it("starts with no limit and the pause choice", async () => {
      overrides.set("cloud_get_policy", () => POLICY);
      await render(LINKED);
      expect(limitSwitch().checked).toBe(false);
      expect(limitField().disabled).toBe(true);
      expect(meteredRadio("Pause").getAttribute("aria-checked")).toBe("true");
      expect(host.textContent).not.toContain("About");
    });

    it("turns the limit on at 10 Mbit/s, sent as kilobits, and says it in MB/s", async () => {
      overrides.set("cloud_get_policy", () => POLICY);
      await render(LINKED);
      limitSwitch().click();
      await settle();
      expect(lastPolicy()).toEqual({ policy: { ...POLICY, max_upload_kbps: 10000 } });
      expect(limitField().value).toBe("10");
      expect(host.textContent).toContain("About 1.2 MB/s");
    });

    it("sends a new limit in whole Mbit/s as kilobits", async () => {
      overrides.set("cloud_get_policy", () => ({ ...POLICY, max_upload_kbps: 10000 }));
      await render(LINKED);
      await change(limitField(), "2");
      expect(lastPolicy()).toEqual({ policy: { ...POLICY, max_upload_kbps: 2000 } });
    });

    it("turns the limit off by sending none", async () => {
      overrides.set("cloud_get_policy", () => ({ ...POLICY, max_upload_kbps: 10000 }));
      await render(LINKED);
      limitSwitch().click();
      await settle();
      expect(lastPolicy()).toEqual({ policy: POLICY });
    });

    it("reverts a limit that is not a whole number from 1 to 1000", async () => {
      overrides.set("cloud_get_policy", () => ({ ...POLICY, max_upload_kbps: 10000 }));
      await render(LINKED);
      for (const bad of ["0", "1001", "2.5", ""]) {
        await change(limitField(), bad);
        expect(limitField().value).toBe("10");
      }
      expect(calls("cloud_set_policy")).toHaveLength(0);
    });

    it("shows a stored limit that is not whole rounded and sends nothing until it is changed", async () => {
      overrides.set("cloud_get_policy", () => ({ ...POLICY, max_upload_kbps: 2500 }));
      await render(LINKED);
      expect(limitField().value).toBe("3");
      await change(limitField(), "3");
      expect(calls("cloud_set_policy")).toHaveLength(0);
      // 2500 kilobits is 312 500 bytes a second, about 0.3 MB/s, as stored.
      expect(host.textContent).toContain("About 0.3 MB/s");
    });

    it("sends the metered choice with the rest of the struct", async () => {
      overrides.set("cloud_get_policy", () => POLICY);
      await render(LINKED);
      meteredRadio("Upload").click();
      await settle();
      expect(lastPolicy()).toEqual({ policy: { ...POLICY, metered: "upload" } });
      expect(meteredRadio("Upload").getAttribute("aria-checked")).toBe("true");
    });

    it("shows the stored audio choice and sends the whole policy when it changes", async () => {
      overrides.set("cloud_get_policy", () => POLICY);
      await render(LINKED);
      expect(audioRadio("Mix").getAttribute("aria-checked")).toBe("true");
      expect(host.textContent).toContain("Game only keeps both on this PC");
      audioRadio("Game only").click();
      await settle();
      expect(lastPolicy()).toEqual({ policy: { ...POLICY, audio: "game" } });
      expect(audioRadio("Game only").getAttribute("aria-checked")).toBe("true");
    });

    it("works whatever the automatic upload policy is", async () => {
      overrides.set("cloud_get_policy", () => POLICY);
      await render(LINKED);
      expect(limitSwitch().disabled).toBe(false);
      expect(meteredRadio("Upload").disabled).toBe(false);
    });
  });
});
