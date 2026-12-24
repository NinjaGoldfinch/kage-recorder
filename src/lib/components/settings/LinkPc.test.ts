import { mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LinkState } from "../../contract/types";
import { refreshLink, startLink } from "../../stores/uploads.svelte";
import { LINK_WAITING, mockTransport } from "../../transport/mock";
import LinkPc from "./LinkPc.svelte";

/** The words of every state of a link, and what each button asks of the daemon. */

let host: HTMLElement;
let instance: Record<string, unknown>;
let state: LinkState;
let openFails = false;
/** Set to hold `cloud_link_start` unanswered, as a slow server does. */
let startAnswer: Promise<unknown> | null = null;
const sent: string[] = [];
const settle = () => new Promise((r) => setTimeout(r, 20));
const realInvoke = mockTransport.invoke.bind(mockTransport);

beforeEach(() => {
  sent.length = 0;
  openFails = false;
  startAnswer = null;
  state = { kind: "idle" };
  vi.spyOn(mockTransport, "invoke").mockImplementation((command, args) => {
    sent.push(command);
    if (command === "cloud_link_start" && startAnswer) return startAnswer as never;
    if (command === "cloud_link_status") return Promise.resolve(state) as never;
    if (command === "open_link_page" && openFails) {
      return Promise.reject(new Error("no browser")) as never;
    }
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

async function render(next: LinkState) {
  state = next;
  await refreshLink();
  instance = mount(LinkPc, { target: host });
  await settle();
}

const text = () => host.textContent?.replace(/\s+/g, " ") ?? "";
const buttons = () => [...host.querySelectorAll("button")].map((b) => b.textContent?.trim());
const press = async (label: string) => {
  [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === label)?.click();
  await settle();
};

const LISTED = "may already be listed on your account";

describe("each state", () => {
  it.each<[LinkState, string, string[]]>([
    [{ kind: "idle" }, "This PC's name is sent", ["Link this PC"]],
    [{ kind: "asking" }, "Asking the server for a code…", ["Cancel"]],
    [{ kind: "finishing" }, "Approved. Finishing the link…", ["Cancel"]],
    [{ kind: "linked" }, "This PC is linked.", []],
    [
      { kind: "expired", early: false },
      "The code expired before this PC was linked.",
      ["Get a new code"],
    ],
    [{ kind: "expired", early: true }, LISTED, ["Get a new code"]],
    [{ kind: "tooManyDevices" }, "as many devices as it allows", ["Get a new code"]],
    [{ kind: "clientTooOld" }, "too old to link", ["Try again"]],
    [{ kind: "notAvailable" }, "does not offer linking with a code", ["Try again"]],
    [{ kind: "unreachable" }, "The server can't be reached.", ["Try again"]],
    [{ kind: "leftOnAccount" }, "may be listed on your account", ["Get a new code"]],
    [
      { kind: "failed", message: `x. It ${LISTED}` },
      `Linking failed: x. It ${LISTED}`,
      ["Try again"],
    ],
  ])("%o", async (next, words, labels) => {
    await render(next);
    expect(text()).toContain(words);
    expect(buttons()).toEqual(labels);
  });

  it("interpolates the server's text", async () => {
    await render({ kind: "failed", message: "<img src=x>" });
    expect(host.querySelector("img")).toBeNull();
    expect(text()).toContain("<img src=x>");
  });
});

describe("waiting", () => {
  it("shows the code, the address without its query and the name sent, and opens nothing", async () => {
    await render(LINK_WAITING);
    expect(host.querySelector(".cloud-code")?.textContent).toBe("KAGE-7Q2M");
    expect(host.querySelector(".cloud-page")?.textContent).toBe("kagerec.gg/link");
    expect(text()).not.toContain("?code=");
    expect(text()).toContain("DESKTOP-ADA");
    expect(buttons()).toEqual(["Open the page again", "Cancel"]);
    expect(sent).not.toContain("open_link_page");
  });

  it("says when the server cannot be reached", async () => {
    await render({ ...LINK_WAITING, unreachable: true });
    expect(text()).toContain("Still trying until the code expires.");
  });

  it("offers no page when the address was refused", async () => {
    await render({ ...LINK_WAITING, address: null, shown: null });
    expect(text()).toContain("Open the link page of your server and enter the code.");
    expect(buttons()).toEqual(["Cancel"]);
  });

  it("keeps the code and the address when the browser does not open", async () => {
    openFails = true;
    await render(LINK_WAITING);
    await press("Open the page again");
    expect(text()).toContain("Couldn't open the browser: no browser");
    expect(host.querySelector(".cloud-code")?.textContent).toBe("KAGE-7Q2M");
    expect(host.querySelector(".cloud-page")).not.toBeNull();
  });

  it("cancels", async () => {
    await render(LINK_WAITING);
    await press("Cancel");
    expect(sent).toContain("cloud_link_cancel");
    expect(buttons()).toEqual(["Link this PC"]);
  });
});

describe("starting", () => {
  it.each<LinkState>([{ kind: "idle" }, { kind: "unreachable" }])(
    "says it is asking, with no Cancel, until the start is answered (%o)",
    async (before) => {
      let answer: (value: unknown) => void = () => {};
      startAnswer = new Promise((resolve) => {
        answer = resolve;
      });
      await render(before);
      const started = startLink();
      await settle();
      expect(text()).toContain("Asking the server for a code…");
      expect(buttons()).toEqual([]);
      answer({ kind: "notAvailable" });
      await started;
      await settle();
      expect(text()).toContain("does not offer linking with a code");
      expect(buttons()).toEqual(["Try again"]);
    },
  );

  it("asks for a code and opens its page once", async () => {
    await render({ kind: "idle" });
    // The mock starts linked, and a linked PC is refused a code.
    await realInvoke("cloud_unlink", {});
    await startLink();
    await settle();
    expect(sent.filter((c) => c === "open_link_page")).toHaveLength(1);
    expect(host.querySelector(".cloud-code")).not.toBeNull();
  });
});
