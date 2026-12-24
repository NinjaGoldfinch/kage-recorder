// Whether a release's update manifest replaces the alpha channel's `alpha.json`.
//
// `alpha.json` names the newest release, stable or alpha, and never goes back a
// version. "Newer" is semver's precedence, which `sort -V` does not follow: it
// puts `v0.1.0` below `v0.1.0-alpha.32`. The app decides the same question with
// Rust's `semver` crate (`update::is_newer`), and the two must agree.
//
// The `release` job installs no npm packages, so this file imports nothing. It
// does no I/O and runs nothing on load: `ci.yml` reads the two files.

const NUMBER = "(?:0|[1-9][0-9]*)";
const IDENTIFIER = `(?:${NUMBER}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)`;
const SEMVER = new RegExp(
  `^(${NUMBER})\\.(${NUMBER})\\.(${NUMBER})` +
    `(?:-(${IDENTIFIER}(?:\\.${IDENTIFIER})*))?` +
    "(?:\\+[0-9A-Za-z-]+(?:\\.[0-9A-Za-z-]+)*)?$",
);

// Build metadata takes no part in precedence, so it is not returned.
function parse(version, name) {
  const match = typeof version === "string" ? SEMVER.exec(version) : null;
  if (!match) {
    throw new Error(`${name}: not a semver version: ${JSON.stringify(version)}`);
  }
  const [, major, minor, patch, prerelease] = match;
  return {
    core: [major, minor, patch],
    prerelease: prerelease === undefined ? [] : prerelease.split("."),
  };
}

// Numbers compare as integers and sort below words; words compare by ASCII
// order, which `<` on strings gives and `localeCompare` does not.
function compareIdentifiers(a, b) {
  const [x, y] = [a, b].map((id) => (/^[0-9]+$/.test(id) ? BigInt(id) : id));
  if (typeof x !== typeof y) return typeof x === "bigint" ? -1 : 1;
  if (x < y) return -1;
  return x > y ? 1 : 0;
}

function compare(a, b) {
  for (let i = 0; i < 3; i += 1) {
    const order = compareIdentifiers(a.core[i], b.core[i]);
    if (order !== 0) return order;
  }
  const [x, y] = [a.prerelease, b.prerelease];
  // A release is newer than any prerelease of the same numbers.
  if (x.length === 0 || y.length === 0) return Math.sign(y.length - x.length);
  for (let i = 0; i < Math.min(x.length, y.length); i += 1) {
    const order = compareIdentifiers(x[i], y[i]);
    if (order !== 0) return order;
  }
  return Math.sign(x.length - y.length);
}

/**
 * Whether the version just built replaces the one `alpha.json` names: true when
 * it is newer or the same, because a re-run builds a new installer with a new
 * signature. Throws when either is not a semver version.
 */
export function replacesAlpha(built, current) {
  return compare(parse(built, "built"), parse(current, "current")) >= 0;
}

function versionOf(text, name) {
  let manifest;
  try {
    manifest = JSON.parse(text);
  } catch (error) {
    throw new Error(`${name}: not JSON: ${error.message}`);
  }
  if (typeof manifest !== "object" || manifest === null || Array.isArray(manifest)) {
    throw new Error(`${name}: not a JSON object`);
  }
  if (typeof manifest.version !== "string") {
    throw new Error(`${name}: no version string`);
  }
  parse(manifest.version, name);
  return manifest.version;
}

/**
 * `"replace"` or `"keep"`, from the JSON text of the manifest just built and of
 * the one on the `alpha` prerelease. Throws, naming the manifest, when either
 * cannot be read.
 */
export function alphaVerdict(builtText, currentText) {
  const built = versionOf(builtText, "built manifest");
  const current = versionOf(currentText, "manifest on the alpha prerelease");
  return replacesAlpha(built, current) ? "replace" : "keep";
}
