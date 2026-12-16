import { mount, unmount } from "svelte";
import { afterEach, describe, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import Fixture from "./Select.fixture.svelte";
import "../../styles/main.css";

/**
 * The open list of `Select`, with real input in Chromium.
 *
 * `appearance: base-select` is Chromium's, so what a key does while the list
 * is open is measured here and pinned, rather than assumed from the native
 * select. The values are Chromium 158's (the pinned Playwright browser).
 */

let host: HTMLElement;
let instance: Record<string, unknown>;
let changes = 0;

function render() {
  changes = 0;
  host = document.createElement("div");
  host.style.padding = "40px";
  document.body.append(host);
  instance = mount(Fixture, { target: host, props: { onchange: () => changes++ } });
  return host.querySelector("select") as HTMLSelectElement;
}

/** Tab to the select, which is the only focusable thing on the page. */
async function focusSelect(select: HTMLSelectElement) {
  (document.activeElement as HTMLElement | null)?.blur();
  await userEvent.tab();
  expect(document.activeElement).toBe(select);
}

const active = () => document.activeElement as HTMLOptionElement;

const colour = (name: string) => {
  const probe = document.createElement("i");
  probe.style.color = `var(${name})`;
  document.body.append(probe);
  const value = getComputedStyle(probe).color;
  probe.remove();
  return value;
};

afterEach(() => {
  unmount(instance);
  host.remove();
});

describe("Select, closed", () => {
  it("is the customizable select, where the browser has one", () => {
    const select = render();
    expect(CSS.supports("appearance", "base-select")).toBe(true);
    expect(getComputedStyle(select).appearance).toBe("base-select");
  });

  // base-select makes the control `inline-flex` with `align-items: normal`;
  // `items-center` keeps it where the native one sat. The native one is drawn
  // beside it, on the same line, with the classes `Select` had before.
  it("is 32px high and sits where the native control sat on the line", () => {
    const select = render();
    const line = document.createElement("div");
    line.innerHTML =
      '<span class="relative inline-flex"><select class="h-8 appearance-none control pr-8 pl-3 text-sm"><option>Banana</option></select></span>';
    host.prepend(line);
    line.prepend(select.parentElement as HTMLElement);
    const native = line.querySelector("select.appearance-none") as HTMLElement;
    const box = select.getBoundingClientRect();
    expect(box.height).toBe(32);
    expect(getComputedStyle(select).alignItems).toBe("center");
    expect(native.getBoundingClientRect().height).toBe(32);
    expect(Math.abs(box.top - native.getBoundingClientRect().top)).toBeLessThanOrEqual(1);
  });
});

describe("Select, opened with the keyboard", () => {
  it.each(["{Enter}", " ", "{Alt>}{ArrowDown}{/Alt}", "{ArrowUp}", "{ArrowDown}"])(
    "opens on %j, with focus on the checked option and the value unchanged",
    async (keys) => {
      const select = render();
      await focusSelect(select);
      await userEvent.keyboard(keys);
      expect(select.matches(":open")).toBe(true);
      expect(active().tagName).toBe("OPTION");
      expect(active().value).toBe("b");
      expect(select.value).toBe("b");
      expect(changes).toBe(0);
    },
  );

  it("moves the highlight with the arrows, and type-ahead jumps to a letter", async () => {
    const select = render();
    await focusSelect(select);
    await userEvent.keyboard("{Enter}");
    await userEvent.keyboard("{ArrowDown}");
    expect(active().value).toBe("c");
    await userEvent.keyboard("d");
    expect(active().value).toBe("d");
    await userEvent.keyboard("{ArrowUp}");
    expect(active().value).toBe("c");
    expect(select.value).toBe("b");
  });

  it("chooses with Enter, fires change once, closes and returns focus", async () => {
    const select = render();
    await focusSelect(select);
    await userEvent.keyboard("{Enter}");
    await userEvent.keyboard("c");
    await userEvent.keyboard("{Enter}");
    expect(select.value).toBe("c");
    expect(changes).toBe(1);
    expect(select.matches(":open")).toBe(false);
    expect(document.activeElement).toBe(select);
  });

  it("closes on Escape with the value unchanged and focus on the select", async () => {
    const select = render();
    await focusSelect(select);
    await userEvent.keyboard("{Enter}");
    await userEvent.keyboard("{ArrowDown}");
    await userEvent.keyboard("{Escape}");
    expect(select.matches(":open")).toBe(false);
    expect(select.value).toBe("b");
    expect(changes).toBe(0);
    expect(document.activeElement).toBe(select);
  });
});

describe("Select, opened", () => {
  it("draws the list from tokens, and keeps the focus ring on the focused option", async () => {
    const select = render();
    await focusSelect(select);
    await userEvent.keyboard("{Enter}");
    await userEvent.keyboard("{ArrowDown}");
    expect(getComputedStyle(select, "::picker(select)").backgroundColor).toBe(
      colour("--color-surface"),
    );
    const checked = select.querySelector("option:checked") as HTMLElement;
    expect(getComputedStyle(checked).backgroundColor).toBe(colour("--color-raised"));
    expect(active().value).toBe("c");
    const ring = getComputedStyle(active());
    expect(ring.outlineWidth).toBe("2px");
    expect(ring.outlineStyle).toBe("solid");
    expect(ring.outlineColor).toBe(colour("--color-accent"));
    await userEvent.keyboard("{Escape}");
  });

  it("chooses with the mouse and leaves focus on the select without a ring", async () => {
    const select = render();
    await userEvent.click(select);
    expect(select.matches(":open")).toBe(true);
    await userEvent.click(select.querySelector('option[value="d"]') as HTMLElement);
    expect(select.value).toBe("d");
    expect(changes).toBe(1);
    expect(document.activeElement).toBe(select);
    expect(select.matches(":focus-visible")).toBe(false);
  });
});
