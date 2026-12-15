import { flushSync, mount, unmount } from "svelte";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { useLayoutFonts } from "../../../layout-fonts";
import { applyCloudEvent } from "../../stores/uploads.svelte";
import { CLOUD_LINKED, mockTransport } from "../../transport/mock";
import "../../styles/main.css";
import ClientStatus from "./ClientStatus.svelte";

/**
 * The layout gate for the client card's Kage account row, in Chromium: a long
 * display name is truncated, and neither widens the card nor pushes the
 * Manage button out of it.
 */

const frame = () => new Promise((r) => requestAnimationFrame(() => r(null)));
const LONG = "Augusta Ada King-Noel, Countess of Lovelace".padEnd(60, "x");

describe("the client card's Kage account row", () => {
  let appRoot: HTMLElement;
  let instance: Record<string, unknown>;
  const $ = <T extends Element = HTMLElement>(sel: string) => appRoot.querySelector<T>(sel);
  const account = (display_name: string) => {
    applyCloudEvent({
      type: "cloudAccountChanged",
      status: { ...CLOUD_LINKED, display_name },
    });
    flushSync();
  };

  beforeAll(async () => {
    await useLayoutFonts();
    vi.spyOn(mockTransport, "invoke");
    appRoot = document.createElement("div");
    appRoot.id = "app-root";
    appRoot.style.cssText = "position:fixed;top:0;right:16px;";
    document.body.append(appRoot);
    instance = mount(ClientStatus, { target: appRoot });
  });

  afterAll(async () => {
    await unmount(instance, { outro: false });
    appRoot.remove();
    vi.restoreAllMocks();
  });

  it("truncates a long name and keeps Manage inside the card", async () => {
    expect(LONG).toHaveLength(60);
    await page.viewport(960, 640);
    $<HTMLButtonElement>(".client-pill")?.click();
    flushSync();
    account("Ada");
    await frame();
    const card = $(".client-card") as HTMLElement;
    const before = card.getBoundingClientRect().width;
    expect(before).toBeGreaterThan(0);

    account(LONG);
    await frame();
    const box = card.getBoundingClientRect();
    expect(box.width).toBe(before);

    const name = $(".client-account-name") as HTMLElement;
    expect(name.scrollWidth).toBeGreaterThan(name.clientWidth);

    const button = ($(".client-account-action") as HTMLElement).getBoundingClientRect();
    expect(button.width).toBeGreaterThan(0);
    expect(button.left).toBeGreaterThanOrEqual(box.left);
    expect(button.right).toBeLessThanOrEqual(box.right);
  });
});
