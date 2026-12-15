#!/usr/bin/env node
// Owns the *version decision*. CI owns the build.
//
// That split is the point. A script that built releases locally would be
// back to cross-compiling for Windows (DEVELOPMENT.md §9), and CI alone cannot
// decide when something is worth calling 1.0. So this moves a number, pushes
// a tag, or asks CI for an alpha, and never invokes a compiler.
//
// The model, in one line: **package.json's version is what we are building
// toward**. Nothing publishes because a commit landed on main. An alpha is a
// manual run of ci.yml on main with `publish_release`, named
// <version>-alpha.N, where N counts commits since the one that declared the
// version. A stable release is a tag that `cut` pushes.
//
//   npm run release -- next 1.0.0   declare it, on a branch, for a pull request
//   npm run release -- cut          it is ready; tag v<declared>, CI ships it
//   npm run release -- alpha        ask CI to publish main's head as an alpha
//
// See DEVELOPMENT.md §15.

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline/promises";

const PKG = "package.json";

function git(...args) {
  return execFileSync("git", args, { encoding: "utf8" }).trim();
}

function fail(message) {
  console.error(`error: ${message}`);
  process.exit(1);
}

function declared() {
  return JSON.parse(readFileSync(PKG, "utf8")).version;
}

/** Stable tags only — anything with a `-` is a prerelease. */
function stableTags() {
  return git("tag", "-l", "v[0-9]*.[0-9]*.[0-9]*")
    .split("\n")
    .filter((t) => t && !t.includes("-"))
    .map((t) => t.slice(1));
}

function compare(a, b) {
  const [x, y] = [a, b].map((v) => v.split(".").map(Number));
  for (let i = 0; i < 3; i += 1) {
    if (x[i] !== y[i]) return x[i] - y[i];
  }
  return 0;
}

/**
 * Refuses to act on a tree that is not exactly what CI will see.
 *
 * Both subcommands start from main and are read back by a workflow that
 * builds from what they push (a tag for `cut`, a branch for `next`). Acting on
 * a dirty or stale tree means tagging a commit that does not contain what was
 * just looked at.
 */
function requireCleanMain() {
  if (git("status", "--porcelain")) {
    fail("working tree is not clean; commit or stash first");
  }
  const branch = git("rev-parse", "--abbrev-ref", "HEAD");
  if (branch !== "main") fail(`on ${branch}, not main`);
  git("fetch", "origin", "--quiet", "--tags");
  if (git("rev-parse", "HEAD") !== git("rev-parse", "origin/main")) {
    fail("main is not in sync with origin/main; pull or push first");
  }
}

function next(version) {
  if (!/^\d+\.\d+\.\d+$/.test(version)) {
    fail(`"${version}" is not a plain x.y.z version`);
  }
  requireCleanMain();

  const newest = stableTags().sort(compare).pop();
  if (newest && compare(version, newest) <= 0) {
    // Not pedantry: alphas of a version at or below the newest stable tag
    // sort *below* it, so every alpha would be invisible to the updater —
    // 0.9.0-alpha.1 < 0.9.0, and semver is what the updater compares on.
    fail(`${version} is not above the newest stable release ${newest}`);
  }

  const pkg = JSON.parse(readFileSync(PKG, "utf8"));
  if (pkg.version === version) fail(`already declared ${version}`);

  // Every refusal comes before anything is changed, so a refusal leaves the
  // tree clean and on main. `main` takes no direct push (it requires a pull
  // request and signed commits), so the declaration goes on a branch of its own.
  const branch = `release-next-${version}`;
  // `git branch --list` and `ls-remote` print nothing when the branch is
  // absent, where `rev-parse` would throw.
  if (git("branch", "--list", branch)) fail(`branch ${branch} already exists here`);
  if (git("ls-remote", "--heads", "origin", branch)) {
    fail(`branch ${branch} already exists on origin`);
  }

  git("switch", "-c", branch);
  let committed = false;
  try {
    pkg.version = version;
    writeFileSync(PKG, `${JSON.stringify(pkg, null, 2)}\n`);
    git("add", PKG);
    // No signing flag either way: the person's own git configuration decides.
    git("commit", "-m", `chore(release): work toward ${version}`);
    committed = true;
    git("push", "-u", "origin", branch);
  } catch (err) {
    console.error(`error: stopped on branch ${branch}: ${err.message}`);
    console.error(
      committed
        ? "the change is committed there but not pushed; nothing was deleted"
        : "the change is not committed; package.json may be edited on that branch; nothing was deleted",
    );
    process.exit(1);
  }
  git("switch", "main");

  console.log(`declared ${version} on branch ${branch}, and pushed it.`);
  console.log(`open the pull request: ${pullRequestUrl(branch)}`);
  console.log(
    `once it merges, an alpha is a manual run of ci.yml on main with publish_release; it is named ${version}-alpha.N, where N counts commits since the declaration.`,
  );
}

/** `owner/name` of origin on GitHub, or null if origin is somewhere else. */
function githubRepo() {
  const remote = git("remote", "get-url", "origin");
  const m = remote.match(/github\.com[:/]([^/]+)\/(.+?)(?:\.git)?\/?$/);
  return m ? `${m[1]}/${m[2]}` : null;
}

/** Where to open a pull request for `branch`, or just its name if the remote is not GitHub. */
function pullRequestUrl(branch) {
  const repo = githubRepo();
  if (!repo) return `branch ${branch} on ${git("remote", "get-url", "origin")}`;
  return `https://github.com/${repo}/compare/main...${branch}?expand=1`;
}

function cut() {
  requireCleanMain();
  const version = declared();
  const tag = `v${version}`;

  if (stableTags().includes(version)) fail(`${tag} already exists`);
  // The tag is what CI builds from, and it builds the commit the tag points
  // at — so tagging a commit whose package.json says something else would
  // ship a release named after a version it does not contain.
  git("tag", "-a", tag, "-m", `Kage ${version}`);
  git("push", "origin", tag);
  console.log(`pushed ${tag}; CI will publish the stable release`);
  console.log(`now run: npm run release -- next <the version after ${version}>`);
}

function gh(...args) {
  return execFileSync("gh", args, { encoding: "utf8" }).trim();
}

/** Runs `gh` with the terminal attached; true when it exits 0. */
function ghLive(...args) {
  try {
    execFileSync("gh", args, { stdio: "inherit" });
    return true;
  } catch {
    return false;
  }
}

// One reader for the whole run, queueing lines as they come: a second reader
// would miss lines the first had buffered, and a question asked after input
// has ended must still get an answer (an empty one).
let reader;
const lines = [];
const waiting = [];
let ended = false;
async function ask(question) {
  if (!reader) {
    reader = createInterface({ input: process.stdin });
    reader.on("line", (line) => (waiting.length ? waiting.shift()(line) : lines.push(line)));
    reader.on("close", () => {
      ended = true;
      while (waiting.length) waiting.shift()("");
    });
  }
  process.stdout.write(question);
  const line = lines.length
    ? lines.shift()
    : ended
      ? ""
      : await new Promise((r) => waiting.push(r));
  if (!process.stdin.isTTY) process.stdout.write(`${line}\n`);
  return line.trim();
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * The alpha that a publish run on `sha` would be: the same sum as ci.yml's
 * "Pick version" step, done on origin/main rather than on the working tree,
 * because the run builds origin/main whatever is checked out here.
 */
function alphaVersion(sha) {
  const version = JSON.parse(git("show", `${sha}:${PKG}`)).version;
  const anchor = git("log", "-1", "--format=%H", `-S"version": "${version}"`, sha, "--", PKG);
  if (!anchor) fail(`no commit on main declares ${version}; run: npm run release -- next <x.y.z>`);
  const n = Number(git("rev-list", "--count", `${anchor}..${sha}`)) + 1;
  return { version, alpha: `${version}-alpha.${n}` };
}

/**
 * Asks CI to publish main's head as an alpha, then follows the run.
 *
 * Nothing here decides anything CI does not decide again: the `version` job
 * still picks the number and refuses what it refuses. This only says the
 * number first, refuses the cases that would fail or quietly re-publish, and
 * saves the walk through the Actions page.
 */
async function alpha() {
  const repo = githubRepo();
  if (!repo) fail("origin is not on GitHub");
  try {
    gh("auth", "status");
  } catch {
    fail("gh is not signed in; run: gh auth login");
  }

  git("fetch", "origin", "--quiet", "--tags", "main");
  const sha = git("rev-parse", "origin/main");
  const { version, alpha: name } = alphaVersion(sha);
  const tag = `v${name}`;

  // A stable tag for the declared version means CI would refuse to publish:
  // its alphas sort below it and no install would ever be offered one.
  if (stableTags().includes(version)) {
    fail(
      `v${version} is already released; declare the next one first: npm run release -- next <x.y.z>`,
    );
  }
  // The same commit gives the same number, and a second run would replace
  // that alpha's files rather than make a new one.
  if (git("tag", "-l", tag)) {
    fail(`${tag} is already published, and main has not moved since; land a commit first`);
  }

  const subject = git("log", "-1", "--format=%s", sha);
  console.log(`main is ${sha.slice(0, 12)}  ${subject}`);
  console.log(`this publishes ${tag} as a prerelease`);

  // The push run on this commit is a hint, not a gate: the publish run tests
  // again, and Release waits for that.
  const [pushRun] = JSON.parse(
    gh(
      "run",
      "list",
      "--repo",
      repo,
      "--workflow",
      "ci.yml",
      "--commit",
      sha,
      "--event",
      "push",
      "--limit",
      "1",
      "--json",
      "status,conclusion,url",
    ),
  );
  if (!pushRun) {
    console.log("CI on this commit: no push run found");
  } else if (pushRun.status !== "completed") {
    console.log(`CI on this commit: still running (${pushRun.url})`);
  } else {
    console.log(`CI on this commit: ${pushRun.conclusion} (${pushRun.url})`);
  }

  const typed = await ask(`type ${name} to publish it, anything else to stop: `);
  if (typed !== name) fail("stopped; nothing was started");

  // Allows for this machine's clock being a little ahead of GitHub's.
  const started = Date.now() - 30_000;
  gh("workflow", "run", "ci.yml", "--repo", repo, "--ref", "main", "-f", "publish_release=true");

  // `gh workflow run` does not say which run it started; the newest manual
  // run on main created after the dispatch is it.
  let run;
  for (let i = 0; i < 20 && !run; i += 1) {
    await sleep(3000);
    run = JSON.parse(
      gh(
        "run",
        "list",
        "--repo",
        repo,
        "--workflow",
        "ci.yml",
        "--branch",
        "main",
        "--event",
        "workflow_dispatch",
        "--limit",
        "5",
        "--json",
        "databaseId,headSha,createdAt,url",
      ),
    ).find((r) => Date.parse(r.createdAt) >= started);
  }
  if (!run) fail("the run did not appear within a minute; look under Actions → CI");
  console.log(`started ${run.url}`);
  if (run.headSha !== sha) {
    // main moved between the fetch and the dispatch.
    const moved = alphaVersion(run.headSha).alpha;
    console.log(
      `main moved to ${run.headSha.slice(0, 12)} before the run started; it will publish v${moved}`,
    );
  }
  const published = `v${alphaVersion(run.headSha).alpha}`;

  const id = String(run.databaseId);
  let ok = ghLive("run", "watch", id, "--repo", repo, "--exit-status", "--interval", "30");
  while (!ok) {
    const failed = JSON.parse(gh("run", "view", id, "--repo", repo, "--json", "jobs"))
      .jobs.filter((j) => j.conclusion === "failure")
      .map((j) => j.name);
    console.log(`failed: ${failed.join(", ") || "(no job reports a failure)"}`);
    console.log("a re-run builds the same commit and publishes the same alpha");
    const again = await ask("re-run the failed jobs? [y/N] ");
    if (!/^y(es)?$/i.test(again)) fail(`stopped; ${run.url}`);
    gh("run", "rerun", id, "--repo", repo, "--failed");
    await sleep(5000);
    ok = ghLive("run", "watch", id, "--repo", repo, "--exit-status", "--interval", "30");
  }

  reader?.close();
  console.log(`published ${published}: https://github.com/${repo}/releases/tag/${published}`);
}

const [command, argument] = process.argv.slice(2);
switch (command) {
  case "next":
    if (!argument) fail("usage: npm run release -- next <x.y.z>");
    next(argument);
    break;
  case "cut":
    cut();
    break;
  case "alpha":
    await alpha();
    break;
  default:
    console.error("usage: npm run release -- next <x.y.z> | cut | alpha");
    process.exit(1);
}
