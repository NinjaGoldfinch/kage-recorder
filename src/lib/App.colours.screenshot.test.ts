import tokens from "ninja-design/tokens.json";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { boot, pause, SIZES, STATES } from "../screenshot-states";
import "./styles/main.css";

/**
 * The token test (R1-08): renders every state the screenshot suite renders, at
 * both of its sizes, and fails on any element whose computed colour is not a
 * `ninja-design` colour token or one of the tints in `TINTS`.
 *
 * **What is read.** On `<body>` and every rendered element under it, and on its
 * `::before` and `::after` when it has content: `color`; `background-color`; a
 * border's colour on each side that draws one (a width above 0 and a style); the
 * outline's colour when an outline is drawn. On the SVG elements that paint
 * (`path`, `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `text`,
 * `tspan`): `fill` (not on a `line`, which has no area), and `stroke` where `stroke-width` is above 0; on `stop`:
 * `stop-color`. Never `fill` or `stroke` on `svg`, `g`, `defs`, `use` or
 * `symbol`: their computed `fill` defaults to black and paints nothing.
 *
 * **What passes.** A value that computes to a token's own colour; a tint
 * (`TINTS`); any colour with alpha 0; and `currentColor`, which computes to the
 * element's own `color`, which is checked itself. Strings are compared exactly
 * first, then as OKLab plus alpha within 0.002, because the browser may write
 * the same colour in two spaces.
 *
 * **What is not checked:** images and the art tiles, `box-shadow`, gradients,
 * `::placeholder`, `::selection`, scrollbars and `accent-color`.
 *
 * **Adding a tint.** Only one `DESIGN.md`'s Tints table or `docs/frontend.md`
 * (Theming, "Colour") states. Never to make a failure pass: fix the element.
 */

// --- The allowed colours ----------------------------------------------------

type Group = { id: string; tokens: { name: string; value: string }[] };
const colourTokens = (tokens.groups as Group[])
  .filter((g) => g.id === "colour")
  .flatMap((g) => g.tokens);

/** A token at an alpha: how Tailwind writes `bg-loss/15`. */
const alpha = (token: string, percent: number) =>
  `color-mix(in oklab, var(--color-${token}) ${percent}%, transparent)`;
/** A token mixed into another colour. */
const into = (token: string, percent: number, base = "surface") =>
  `color-mix(in oklab, var(--color-${token}) ${percent}%, var(--color-${base}))`;

/** Every tint, with the line that states it. */
const TINTS: { css: string; source: string }[] = [
  { css: alpha("text", 3), source: "DESIGN.md Tints: a table row under the pointer" },
  { css: alpha("text", 5), source: "DESIGN.md Tints: the chart's column under the pointer" },
  { css: alpha("text", 6), source: "DESIGN.md Tints: the track of a win-rate bar" },
  { css: alpha("text", 8), source: "DESIGN.md Tints: the track of the points bar" },
  { css: alpha("text", 30), source: "DESIGN.md Tints: a win-rate bar below 50%" },
  { css: alpha("ok", 15), source: "DESIGN.md Tints: the halo round the healthy-status dot" },
  { css: into("win", 70), source: "DESIGN.md Tints: a won game in the rank strip" },
  { css: into("loss", 65), source: "DESIGN.md Tints: a lost game in the rank strip" },
  { css: into("team-blue", 25), source: "DESIGN.md Tints: a team's marker in the chart" },
  { css: into("team-red", 25), source: "DESIGN.md Tints: a team's marker in the chart" },
  { css: alpha("bg", 75), source: "DESIGN.md Tints: the backdrop behind a modal" },
  { css: alpha("bg", 95), source: "DESIGN.md Tints: a chart tooltip" },
  { css: alpha("border", 40), source: "DESIGN.md Tints: grid lines inside a chart" },
  { css: alpha("border", 70), source: "DESIGN.md Tints: the key's glyph box" },
  { css: alpha("muted", 50), source: "DESIGN.md Tints: the crosshair in a chart" },
  { css: alpha("muted", 60), source: "DESIGN.md Tints: the zero line in a chart" },
  { css: alpha("loss", 15), source: "frontend.md Theming, Colour: btn-armed's fill" },
  { css: alpha("loss", 50), source: "frontend.md Theming, Colour: btn-armed's ring" },
  { css: alpha("win", 15), source: "frontend.md Theming, Colour: win at 15%" },
  { css: alpha("warn", 10), source: "frontend.md Theming, Colour: warn at 10%" },
  { css: alpha("warn", 40), source: "frontend.md Theming, Colour: warn at 40%" },
];

// --- Colour arithmetic ------------------------------------------------------

interface Lab {
  L: number;
  a: number;
  b: number;
  alpha: number;
}

const linear = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);

function fromLinearRgb(r: number, g: number, b: number, a: number): Lab {
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return {
    L: 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    a: 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    b: 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
    alpha: a,
  };
}

const number = (word: string | undefined, whole = 1) => {
  if (word === undefined || word === "none") return 0;
  return word.endsWith("%") ? (Number.parseFloat(word) / 100) * whole : Number.parseFloat(word);
};

/** The browser's computed colour as OKLab plus alpha, or null if it is in a
 *  form this does not read. */
function parse(value: string): Lab | null {
  const v = value.trim();
  const open = v.indexOf("(");
  if (open < 0) return null;
  const fn = v.slice(0, open).toLowerCase();
  const parts = v
    .slice(open + 1, v.lastIndexOf(")"))
    .replace(/[,/]/g, " ")
    .split(/\s+/)
    .filter(Boolean);
  if (fn === "rgb" || fn === "rgba") {
    const [r, g, b, a] = parts;
    return fromLinearRgb(
      linear(number(r, 255) / 255),
      linear(number(g, 255) / 255),
      linear(number(b, 255) / 255),
      a === undefined ? 1 : number(a),
    );
  }
  if (fn === "color" && parts[0] === "srgb") {
    const [, r, g, b, a] = parts;
    return fromLinearRgb(
      linear(number(r)),
      linear(number(g)),
      linear(number(b)),
      a === undefined ? 1 : number(a),
    );
  }
  if (fn === "oklab") {
    const [L, a, b, al] = parts;
    return { L: number(L), a: number(a, 0.4), b: number(b, 0.4), alpha: al ? number(al) : 1 };
  }
  if (fn === "oklch") {
    const [L, C, h, al] = parts;
    const hue = (Number.parseFloat(h ?? "0") * Math.PI) / 180;
    const chroma = number(C, 0.4);
    return {
      L: number(L),
      a: chroma * Math.cos(hue),
      b: chroma * Math.sin(hue),
      alpha: al ? number(al) : 1,
    };
  }
  return null;
}

const same = (x: Lab, y: Lab) =>
  Math.abs(x.L - y.L) < 0.002 &&
  Math.abs(x.a - y.a) < 0.002 &&
  Math.abs(x.b - y.b) < 0.002 &&
  Math.abs(x.alpha - y.alpha) < 0.002;

// --- The allowed set, as the browser computes it ----------------------------

interface Allowed {
  text: string;
  lab: Lab | null;
}

function buildAllowed(): Allowed[] {
  // The tokens are defined on the probe itself, so the test does not depend on
  // which of them Tailwind chose to emit.
  const probe = document.createElement("div");
  probe.style.display = "none";
  for (const token of colourTokens) probe.style.setProperty(token.name, token.value);
  document.body.append(probe);
  const resolve = (css: string) => {
    probe.style.color = "";
    probe.style.color = css;
    return getComputedStyle(probe).color;
  };
  const out = [
    ...colourTokens.map((t) => resolve(t.value)),
    ...TINTS.map((t) => resolve(t.css)),
  ].map((text) => ({ text, lab: parse(text) }));
  probe.remove();
  return out;
}

function isAllowed(value: string, allowed: Allowed[], own: string): boolean {
  const v = value.trim();
  if (v === "" || v === "transparent" || v === "none" || v.toLowerCase() === "currentcolor") {
    return true;
  }
  if (v.startsWith("url(")) return true;
  if (own !== "" && v === own) return true;
  if (allowed.some((a) => a.text === v)) return true;
  const lab = parse(v);
  if (!lab) return false;
  if (lab.alpha === 0) return true;
  const ownLab = own === "" ? null : parse(own);
  if (ownLab && same(lab, ownLab)) return true;
  return allowed.some((a) => a.lab && same(lab, a.lab));
}

// --- Reading the page -------------------------------------------------------

const PAINTS = new Set([
  "path",
  "rect",
  "circle",
  "ellipse",
  "line",
  "polyline",
  "polygon",
  "text",
  "tspan",
]);

function selector(el: Element): string {
  const path: string[] = [];
  for (let node: Element | null = el; node && node !== document.documentElement; ) {
    const cls = [...node.classList].slice(0, 2).join(".");
    path.unshift(`${node.localName}${node.id ? `#${node.id}` : ""}${cls ? `.${cls}` : ""}`);
    node = node.parentElement;
  }
  return path.slice(-3).join(" > ");
}

interface Reading {
  where: string;
  property: string;
  value: string;
  own: string;
}

function drawn(style: CSSStyleDeclaration, side: "top" | "right" | "bottom" | "left") {
  return (
    Number.parseFloat(style.getPropertyValue(`border-${side}-width`)) > 0 &&
    style.getPropertyValue(`border-${side}-style`) !== "none" &&
    style.getPropertyValue(`border-${side}-style`) !== "hidden"
  );
}

function readBox(el: Element, pseudo: string | null, where: string): Reading[] {
  const style = getComputedStyle(el, pseudo);
  const own = style.color;
  const out: Reading[] = [];
  const read = (property: string, value: string) => out.push({ where, property, value, own });
  // Its own colour is no exemption for itself.
  out.push({ where, property: "color", value: own, own: "" });
  read("background-color", style.backgroundColor);
  for (const side of ["top", "right", "bottom", "left"] as const) {
    if (drawn(style, side))
      read(`border-${side}-color`, style.getPropertyValue(`border-${side}-color`));
  }
  if (
    style.outlineStyle !== "none" &&
    style.outlineStyle !== "hidden" &&
    Number.parseFloat(style.outlineWidth) > 0
  ) {
    read("outline-color", style.outlineColor);
  }
  if (!pseudo && el instanceof SVGElement) {
    if (PAINTS.has(el.localName)) {
      // A line has no area, so its `fill` (black by default) paints nothing.
      if (el.localName !== "line") read("fill", style.fill);
      if (Number.parseFloat(style.strokeWidth) > 0) read("stroke", style.stroke);
    }
    if (el.localName === "stop") read("stop-color", style.stopColor);
  }
  return out;
}

function readPage(): Reading[] {
  const out: Reading[] = [];
  const all = [document.body, ...document.body.querySelectorAll("*")];
  for (const el of all) {
    if (el.localName === "script" || el.localName === "style") continue;
    const display = getComputedStyle(el).display;
    if (el.getClientRects().length === 0 && display !== "contents") continue;
    const where = selector(el);
    out.push(...readBox(el, null, where));
    for (const pseudo of ["::before", "::after"]) {
      const content = getComputedStyle(el, pseudo).content;
      if (content !== "none" && content !== "normal") {
        out.push(...readBox(el, pseudo, `${where}${pseudo}`));
      }
    }
  }
  return out;
}

// --- The test ---------------------------------------------------------------

describe("every colour in every view is a token", () => {
  let allowed: Allowed[];
  beforeAll(async () => {
    await boot();
    allowed = buildAllowed();
  }, 60_000);
  afterAll(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it("reads the tokens it compares against", () => {
    // A test that resolved nothing would pass every colour as "not allowed"
    // never, and so pass for nothing.
    expect(colourTokens.length).toBeGreaterThan(10);
    expect(allowed.length).toBe(colourTokens.length + TINTS.length);
    expect(allowed.every((a) => a.lab !== null)).toBe(true);
  });

  it("fails on a colour that is not one", () => {
    expect(isAllowed("rgb(1, 2, 3)", allowed, "rgb(255, 255, 255)")).toBe(false);
    expect(isAllowed("rgba(0, 0, 0, 0)", allowed, "rgb(255, 255, 255)")).toBe(true);
  });

  for (const state of STATES) {
    it(state.name, async () => {
      await state.enter();
      const failures = new Map<string, string>();
      let read = 0;
      for (const [width, height] of SIZES) {
        await page.viewport(width, height);
        await state.perSize?.();
        await pause();
        for (const r of readPage()) {
          read++;
          if (!isAllowed(r.value, allowed, r.own)) {
            failures.set(
              `${r.where} ${r.property} ${r.value}`,
              `${state.name} ${width}x${height}: ${r.where} ${r.property} = ${r.value}`,
            );
          }
        }
      }
      await state.leave?.();
      expect(read).toBeGreaterThan(100);
      expect([...failures.values()]).toEqual([]);
    }, 60_000);
  }
});
