import { describe, expect, it } from "vitest";
import { alphaVerdict, replacesAlpha } from "./alpha-manifest.mjs";

describe("replacesAlpha", () => {
  it.each([
    ["0.1.0", "0.1.0-alpha.32"],
    ["0.2.0-alpha.1", "0.1.0"],
    ["0.1.0-alpha.10", "0.1.0-alpha.9"],
    ["0.1.0-alpha.33", "0.1.0-alpha.32"],
    ["0.10.0", "0.9.0"],
    ["1.0.0", "0.99.99"],
  ])("takes %s over %s, and not the other way", (newer, older) => {
    expect(replacesAlpha(newer, older)).toBe(true);
    expect(replacesAlpha(older, newer)).toBe(false);
  });

  it.each(["0.1.0", "0.1.0-alpha.32"])("replaces the same version, %s", (version) => {
    expect(replacesAlpha(version, version)).toBe(true);
  });

  it("orders semver's own chain of examples", () => {
    const chain = [
      "1.0.0-alpha",
      "1.0.0-alpha.1",
      "1.0.0-alpha.beta",
      "1.0.0-beta",
      "1.0.0-beta.2",
      "1.0.0-beta.11",
      "1.0.0-rc.1",
      "1.0.0",
    ];
    for (let i = 1; i < chain.length; i += 1) {
      expect(replacesAlpha(chain[i], chain[i - 1]), chain[i]).toBe(true);
      expect(replacesAlpha(chain[i - 1], chain[i]), chain[i - 1]).toBe(false);
    }
  });

  it("compares words by ASCII order, so capitals sort first", () => {
    expect(replacesAlpha("1.0.0-alpha", "1.0.0-Beta")).toBe(true);
    expect(replacesAlpha("1.0.0-Beta", "1.0.0-alpha")).toBe(false);
  });

  it("ignores build metadata", () => {
    expect(replacesAlpha("1.0.0+1", "1.0.0+2")).toBe(true);
    expect(replacesAlpha("1.0.0+2", "1.0.0+1")).toBe(true);
  });

  it.each([
    "not-a-version",
    "",
    "1.2",
    "1.2.3.4",
    "v1.2.3",
    " 1.2.3",
    "1.2.3\n",
    "01.2.3",
    "1.2.3-alpha.01",
    "1.2.3-",
    "1.2.3-alpha..1",
    undefined,
  ])("refuses %j on either side", (bad) => {
    expect(() => replacesAlpha(bad, "1.0.0")).toThrow("built: not a semver version");
    expect(() => replacesAlpha("1.0.0", bad)).toThrow("current: not a semver version");
  });
});

describe("alphaVerdict", () => {
  const manifest = (version) => JSON.stringify({ version, notes: "a\nb" });

  it("answers replace or keep", () => {
    expect(alphaVerdict(manifest("0.1.0"), manifest("0.1.0-alpha.32"))).toBe("replace");
    expect(alphaVerdict(manifest("0.1.0"), manifest("0.1.0"))).toBe("replace");
    expect(alphaVerdict(manifest("0.1.0"), manifest("0.2.0-alpha.1"))).toBe("keep");
  });

  it.each([
    ["", "not JSON"],
    ["<html>", "not JSON"],
    ["null", "not a JSON object"],
    ['"0.1.0"', "not a JSON object"],
    ["[]", "not a JSON object"],
    ["{}", "no version string"],
    ['{"version":1}', "no version string"],
    ['{"version":"1.2"}', "not a semver version"],
  ])("names the manifest it cannot read: %j", (bad, why) => {
    const good = manifest("1.0.0");
    expect(() => alphaVerdict(bad, good)).toThrow(`built manifest: ${why}`);
    expect(() => alphaVerdict(good, bad)).toThrow(`manifest on the alpha prerelease: ${why}`);
  });
});
