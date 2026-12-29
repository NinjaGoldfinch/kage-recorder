// The migration guard: compares a change's migrations with those of its base.
//
//   node guard.mjs <base commit>      CI and by hand
//   node guard.mjs < request.json     an agent-factory stage
//
// It fails when a checksum on the base is changed, moved or gone, when a column
// is gone or has another type, and when a column that was filled no longer is,
// unless a line the change adds to `exceptions.txt` says why.
// docs/data-model.md, "The migration guard", has the rules.
//
// This file is run on its own from the base commit, so it imports nothing but
// Node. Run by hand it builds and runs the change's code.

import { spawnSync } from "node:child_process";
import {
  lstatSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DIR = "src-tauri/src/db/migrations";
export const FILES = {
  guard: ".factory/stages/migration_guard/guard.mjs",
  records: `${DIR}/records.rs`,
  writtenRs: `${DIR}/written.rs`,
  checksums: `${DIR}/checksums.txt`,
  schema: `${DIR}/schema.txt`,
  written: `${DIR}/written.txt`,
  exceptions: `${DIR}/exceptions.txt`,
};
/** What is read from the base commit. */
const BASE_FILES = ["records", "checksums", "schema", "written", "exceptions"];

const LIST_TEST = "db::migrations::records::list_for_the_guard";
const WRITTEN_TEST = "db::migrations::written::written_txt_matches_what_the_save_functions_fill";

const MAX_FILE_BYTES = 1024 * 1024;
const MAX_FINDINGS = 100;
const MAX_SUMMARY = 500;
const MAX_MESSAGE = 2000;
const MAX_LINE = 200;
/** Both cargo runs together; the CI step is stopped at ten minutes. */
const CARGO_MS = 9 * 60 * 1000;
const MAX_OUTPUT = 64 * 1024 * 1024;

// --- text --------------------------------------------------------------------

/** `text` without control characters, cut to `max`. */
export function clip(text, max = MAX_LINE) {
  // biome-ignore lint/suspicious/noControlCharactersInRegex: removing them is the point
  const clean = String(text).replace(/[\u0000-\u0009\u000b-\u001f\u007f]/g, " ");
  return clean.length > max ? `${clean.slice(0, max - 3)}...` : clean;
}

/** `head`, then as many of `items` as fit in `max`, then "and N more". */
function listWithin(head, items, max) {
  let text = head;
  for (let i = 0; i < items.length; i++) {
    const next = `${text}${i ? ", " : ""}${items[i]}`;
    const left = items.length - i - 1;
    const tail = left ? `, and ${left} more`.length : 0;
    if (next.length + tail + 1 > max) {
      return `${text}${i ? ", and " : ""}${items.length - i} more.`;
    }
    text = next;
  }
  return `${text}.`;
}

// --- parsers -----------------------------------------------------------------

/** The lines that say something, with their numbers. */
function entries(text) {
  return String(text)
    .split("\n")
    .map((line, i) => ({ text: line.replace(/\r$/, ""), line: i + 1 }))
    .filter((e) => e.text.trim() !== "" && !e.text.startsWith("#"));
}

function bad(file, entry, what) {
  return new Error(`${file}:${entry.line}: ${what}: ${clip(entry.text)}`);
}

export function parseChecksums(text) {
  return entries(text).map((entry, i) => {
    const match = /^(\d+) ([0-9a-f]{32})$/.exec(entry.text);
    if (!match || Number(match[1]) !== i + 1) {
      throw bad(FILES.checksums, entry, `not checksum ${i + 1}`);
    }
    return { md5: match[2], line: entry.line };
  });
}

const COLUMN = "[A-Za-z_]\\w*\\.[A-Za-z_]\\w*";

export function parseSchema(text) {
  const columns = new Map();
  for (const entry of entries(text)) {
    const match = new RegExp(`^(${COLUMN}) (\\S.*)$`).exec(entry.text);
    if (!match || columns.has(match[1])) throw bad(FILES.schema, entry, "not a new column");
    columns.set(match[1], { type: match[2], line: entry.line });
  }
  return columns;
}

export function parseWritten(text) {
  const columns = new Map();
  for (const entry of entries(text)) {
    const match = new RegExp(`^(filled|unfilled) (${COLUMN})(?: (.+))?$`).exec(entry.text);
    if (!match || columns.has(match[2])) throw bad(FILES.written, entry, "not a new column");
    columns.set(match[2], { filled: match[1] === "filled", line: entry.line });
  }
  return columns;
}

/** One line of `exceptions.txt`, or `null` when it is none of the three forms. */
export function parseException(text) {
  const release = "(v\\d+\\.\\d+\\.\\d+)";
  let match = new RegExp(`^unwritten (${COLUMN}) replaced-by (${COLUMN}) since ${release}$`).exec(
    text,
  );
  if (match) return { kind: "unwritten", subject: match[1], by: match[2], tag: match[3] };
  match = new RegExp(`^dropped (${COLUMN}) since ${release}$`).exec(text);
  if (match) return { kind: "dropped", subject: match[1], tag: match[2] };
  match = new RegExp(`^owner (${COLUMN}|migration\\.\\d+|migrations) +(\\S.*)$`).exec(text);
  if (match) return { kind: "owner", subject: match[1], reason: match[2] };
  return null;
}

/** The list `records.rs` prints. Anything unfinished or repeated is an error. */
export function parseHandOff(output) {
  const checksums = [];
  const columns = new Map();
  let state = "before";
  for (const raw of String(output).split("\n")) {
    const line = raw.replace(/\r$/, "");
    const fail = (what) => new Error(`${what}: ${clip(line)}`);
    if (line.startsWith("kage-migrations ")) {
      if (line !== "kage-migrations 1") throw fail("an unknown list version");
      if (state !== "before") throw fail("the list appears twice");
      state = "in";
    } else if (line.startsWith("checksum ") || line.startsWith("column ")) {
      if (state !== "in") throw fail("a line outside the list");
      const checksum = /^checksum (\d+) ([0-9a-f]{32})$/.exec(line);
      const column = new RegExp(`^column (${COLUMN}) (\\S.*)$`).exec(line);
      if (checksum && Number(checksum[1]) === checksums.length + 1) checksums.push(checksum[2]);
      else if (column && !columns.has(column[1])) columns.set(column[1], column[2]);
      else throw fail("an unreadable line");
    } else if (state === "in" && line.startsWith("end ")) {
      if (line !== `end ${checksums.length} ${columns.size}`) throw fail("the counts differ");
      state = "after";
    }
  }
  if (state !== "after") throw new Error("the list did not finish");
  if (checksums.length === 0 || columns.size === 0) throw new Error("the list is empty");
  return { checksums, columns };
}

/** Whether `git diff -z` or `git ls-files -z`, both limited to src-tauri, named anything. */
export function touchesSrcTauri(diffed, untracked) {
  return [diffed, untracked].some((out) => String(out).split("\0").some(Boolean));
}

// --- the comparison ----------------------------------------------------------

/**
 * Compares a change with its base. Pure.
 *
 * `base` holds the base's parsed `checksums`, `schema`, `written` and
 * `exceptions` lines; `change` the hand-off's `checksums` and `columns`, and the
 * change's parsed `written` and `exceptions` lines. `releases` maps a tag to
 * `{ written }`, `{ error }` or `{ unread: true }`.
 */
export function compare({ base, change, releases }) {
  const findings = [];
  const excepted = [];
  let unread = 0;
  const find = (file, line, message) => findings.push({ file, line: Math.max(1, line), message });

  // Append only: the base's lines, unchanged, come first.
  const kept = base.exceptions.every((e, i) => change.exceptions[i]?.text === e.text);
  if (!kept) {
    find(
      FILES.exceptions,
      1,
      "A line on main was edited, moved or removed. Restore main's lines, and add new ones after them.",
    );
  }
  const added = (kept ? change.exceptions.slice(base.exceptions.length) : []).map((e) => ({
    ...e,
    parsed: parseException(e.text),
    used: false,
  }));

  // What differs, each with the subject an exception has to name.
  const problems = [];
  const sums = change.checksums;
  const allDiffer = base.checksums.length > 0 && !base.checksums.some((c) => sums.includes(c.md5));
  base.checksums.forEach((c, i) => {
    if (sums[i] === c.md5) return;
    const at = sums.indexOf(c.md5);
    problems.push({
      kind: allDiffer ? "all" : at < 0 ? "changed" : "moved",
      subject: `migration.${i + 1}`,
      line: c.line,
      label: at < 0 ? `${i + 1}` : `${i + 1} (now at position ${at + 1})`,
    });
  });
  for (const [column, was] of base.schema) {
    const type = change.columns.get(column);
    const filled = base.written.get(column)?.filled;
    const problem = { subject: column, line: was.line, type: was.type, now: type };
    if (type === undefined) problems.push({ ...problem, kind: "gone" });
    else {
      if (type !== was.type) problems.push({ ...problem, kind: "retyped" });
      if (filled && !change.written.get(column)?.filled) {
        problems.push({ ...problem, kind: "unfilled", line: base.written.get(column).line });
      }
    }
  }

  // Each new line has to be well formed and excuse something.
  const excused = new Set();
  for (const line of added) {
    const { parsed } = line;
    const where = `\`${clip(line.text)}\``;
    const refuse = (why) => find(FILES.exceptions, line.line, `${where}: ${why}`);
    if (!parsed) {
      refuse(
        "not one of `unwritten A replaced-by B since vX.Y.Z`, `dropped A since vX.Y.Z` (a stable " +
          "release, with no suffix) or `owner <table.column | migration.N | migrations> <reason>`.",
      );
      continue;
    }
    const matches = problems.filter((p) => {
      if (parsed.kind === "unwritten") return p.kind === "unfilled" && p.subject === parsed.subject;
      if (parsed.kind === "dropped") return p.kind === "gone" && p.subject === parsed.subject;
      if (parsed.subject === "migrations") return p.kind === "all";
      return p.subject === parsed.subject;
    });
    if (matches.length === 0) {
      refuse("it excuses nothing in this change. Remove it.");
      continue;
    }
    // A line that names the right thing answers for it, right or wrong: only
    // the line is reported.
    for (const p of matches) excused.add(p);
    if (parsed.kind === "unwritten" && !change.written.get(parsed.by)?.filled) {
      refuse(`${parsed.by} is not filled in this change, so it replaces nothing.`);
      continue;
    }
    if (parsed.kind !== "owner") {
      const release = releases.get(parsed.tag) ?? { error: `${parsed.tag} was not read` };
      if (release.unread) unread += 1;
      else if (release.error) {
        refuse(clip(release.error, 600));
        continue;
      } else {
        const column = release.written.get(parsed.subject);
        if (parsed.kind === "dropped") {
          if (!column || column.filled) {
            refuse(
              `${parsed.tag} ${column ? "still fills" : "does not list"} ${parsed.subject}. Keep ` +
                "it until a stable release has stopped filling it.",
            );
            continue;
          }
        } else {
          const missing = [parsed.subject, parsed.by].find((c) => !release.written.get(c)?.filled);
          if (missing) {
            refuse(
              `${parsed.tag} does not fill ${missing}. Keep writing ${parsed.subject} until a ` +
                "stable release fills both.",
            );
            continue;
          }
        }
      }
    }
    excepted.push({ line: line.line, text: clip(line.text), ...parsed });
  }

  // What nothing answers for, one finding for each kind.
  const open = (kind) => problems.filter((p) => p.kind === kind && !excused.has(p));
  const ask = `add to ${FILES.exceptions}:`;
  const report = (kind, file, message) => {
    const list = open(kind);
    if (list.length) find(file, list[0].line, message(list));
  };
  const names = (list, show) => list.map(show).join(", ");
  report("all", FILES.checksums, () => {
    return (
      "Every checksum differs from main's, so the likely cause is a `rusqlite_migration` bump " +
      "that changed how it prints a migration. If `migrations.rs` has no changed SQL, " +
      `${ask} owner migrations <reason>. Otherwise restore the migrations.`
    );
  });
  report("changed", FILES.checksums, (list) => {
    const one = list.length === 1;
    return (
      `Migration${one ? "" : "s"} ${names(list, (p) => p.label)} ${one ? "is" : "are"} on main ` +
      `and ${one ? "was" : "were"} changed or removed. Restore ${one ? "it" : "them"} exactly as ` +
      `${one ? "it was" : "they were"}, and append another migration for the change.`
    );
  });
  report("moved", FILES.checksums, (list) => {
    return (
      `Migrations on main are out of order: ${names(list, (p) => p.label)}. Restore the order, ` +
      "and put a new migration last."
    );
  });
  report("gone", FILES.schema, (list) => {
    return (
      `On main and missing here: ${names(list, (p) => `${p.subject} ${clip(p.type, 60)}`)}. Restore ` +
      `${list.length === 1 ? "it" : "them"}. If the approved plan drops ` +
      `${list.length === 1 ? "it" : "one"}, ${ask} dropped ${list[0].subject} since <release ` +
      "that had stopped filling it>"
    );
  });
  report("retyped", FILES.schema, (list) => {
    return (
      `Another type than on main: ${names(list, (p) => `${p.subject} is ${clip(p.type, 60)} on main and ${clip(p.now, 60)} here`)}. ` +
      `Restore the type. If the approved plan changes it, ${ask} owner ${list[0].subject} <reason>`
    );
  });
  report("unfilled", FILES.written, (list) => {
    return (
      `Filled on main and no longer: ${names(list, (p) => p.subject)}. Keep writing ` +
      `${list.length === 1 ? "it" : "them"}. If the approved plan replaces ` +
      `${list.length === 1 ? "it" : "one"}, ${ask} unwritten ${list[0].subject} replaced-by ` +
      "<column> since <release that fills both>"
    );
  });

  const counts = [
    [open("all").length, "every checksum differs", "every checksum differs"],
    [open("changed").length, "migration is changed or gone", "migrations are changed or gone"],
    [open("moved").length, "migration moved", "migrations moved"],
    [open("gone").length, "column is gone", "columns are gone"],
    [open("retyped").length, "column has another type", "columns have another type"],
    [open("unfilled").length, "column is no longer filled", "columns are no longer filled"],
  ]
    .filter(([n]) => n > 0)
    .map(([n, one, many]) => (one === many ? one : `${n} ${n === 1 ? one : many}`));

  return { findings, excepted, unread, counts };
}

// --- the verdict -------------------------------------------------------------

/** agent-factory's verdict: `repair` when there is any finding, never `stop`. */
export function verdict(summary, findings) {
  const shown =
    findings.length > MAX_FINDINGS ? findings.slice(0, MAX_FINDINGS - 1) : findings.slice();
  if (findings.length > shown.length) {
    shown.push({ message: `${findings.length - shown.length} more findings were left out.` });
  }
  return {
    protocol: 1,
    outcome: findings.length ? "repair" : "pass",
    summary: clip(summary, MAX_SUMMARY),
    findings: shown.map(({ file, line, message }) => ({
      ...(file ? { file } : {}),
      ...(line ? { line } : {}),
      message: clip(message, MAX_MESSAGE),
    })),
  };
}

/** The verdict of a finished comparison. */
export function judge(baseName, result) {
  const { findings } = result;
  let summary = `Compared with main at ${baseName}: `;
  if (findings.length) {
    summary += result.counts.length
      ? `${result.counts.join(", ")}.`
      : `${findings.length} finding${findings.length === 1 ? "" : "s"}.`;
    return verdict(summary, findings);
  }
  summary += "nothing shipped changed without an exception.";
  if (result.unread) {
    const many = result.unread === 1 ? "exception" : "exceptions";
    summary += ` The release in ${result.unread} ${many} was not checked here; Windows CI checks it.`;
  }
  if (result.excepted.length) {
    const names = result.excepted.map((e) => clip(`${e.kind} ${e.subject}`, 100));
    summary = listWithin(`${summary} Passed by: `, names, MAX_SUMMARY);
  }
  return verdict(summary, []);
}

// --- the worktree ------------------------------------------------------------

/** The bytes of a file of the change. Only a plain file, where it should be. */
export function readPlain(root, relative) {
  const full = path.join(realpathSync.native(root), ...relative.split("/"));
  const stat = lstatSync(full, { throwIfNoEntry: false });
  if (!stat) throw new Error(`${relative} is missing`);
  if (!stat.isFile()) throw new Error(`${relative} is not a plain file`);
  if (realpathSync.native(full) !== full) throw new Error(`${relative} is reached through a link`);
  if (stat.size > MAX_FILE_BYTES) throw new Error(`${relative} is too large`);
  return readFileSync(full);
}

/** Puts a new file at `file`, never writing through what is there. */
function replace(file, bytes) {
  try {
    unlinkSync(file);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  if (bytes !== null) writeFileSync(file, bytes, { flag: "wx" });
}

/** Runs `run` with the base's `records.rs` in place of the change's. */
export function withRecords(root, baseBytes, run, log) {
  const file = path.join(root, ...FILES.records.split("/"));
  const stat = lstatSync(file, { throwIfNoEntry: false });
  const own = stat ? readPlain(root, FILES.records) : null;
  if (own?.equals(baseBytes)) return run();
  if (own) {
    const saved = path.join(mkdtempSync(path.join(tmpdir(), "kage-records-")), "records.rs");
    writeFileSync(saved, own);
    log(`The change's records.rs is saved at ${saved} while main's is in place.`);
  }
  try {
    replace(file, baseBytes);
    return run();
  } finally {
    replace(file, own);
  }
}

// --- the run -----------------------------------------------------------------

/**
 * Runs a child without a shell. `failure` says why it did not finish, or is
 * `null` when it exited by itself.
 */
export function runChild(command, args, { cwd, env, timeout, maxBuffer = MAX_OUTPUT } = {}) {
  const result = spawnSync(command, args, {
    cwd,
    env: { ...process.env, ...env },
    timeout: Math.max(1, timeout),
    killSignal: "SIGKILL",
    maxBuffer,
  });
  let failure = null;
  if (result.error?.code === "ETIMEDOUT") failure = "ran out of time";
  else if (result.error?.code === "ENOBUFS") failure = "printed too much";
  else if (result.error) failure = result.error.message;
  else if (result.signal) failure = `was ended by ${result.signal}`;
  return {
    status: result.status,
    stdout: result.stdout ?? Buffer.alloc(0),
    stderr: result.stderr?.toString() ?? "",
    failure,
  };
}

/** The end of a child's output, short enough for a finding. */
function tail(result) {
  // Some of each: a panic is on stdout and a compiler error on stderr.
  const end = (text) => String(text).trimEnd().slice(-800);
  return clip([end(result.stdout), end(result.stderr)].filter(Boolean).join("\n"), 1700);
}

/**
 * The whole check, with everything outside the worktree's files passed in:
 *
 * - `baseFile(path)`: the file's bytes on the base, or `null`;
 * - `changed()`: whether anything under src-tauri differs from the base;
 * - `cargo(args, timeout)`: a `runChild` result, from src-tauri;
 * - `release(tag)`: `{ text }` of its written.txt, `{ error }` or `{ unread }`.
 *
 * Answers the verdict and the accepted exceptions.
 */
export function check({ root, baseName, deps, log = console.log, cargoMs = CARGO_MS }) {
  const problem = (file, message) => ({ ...(file ? { file, line: 1 } : {}), message });
  const stop = (summary, findings) => ({
    verdict: verdict(`Compared with main at ${baseName}: ${summary}`, findings),
    excepted: [],
  });

  const missing = [];
  const bytes = {};
  for (const [name, file] of Object.entries(FILES)) {
    try {
      bytes[name] = readPlain(root, file);
    } catch (error) {
      missing.push(problem(file, `${clip(error.message)}. Restore it.`));
    }
  }
  if (missing.length) return stop("a file the check needs is not usable.", missing);

  const base = {};
  for (const name of BASE_FILES) {
    base[name] = deps.baseFile(FILES[name]);
    if (base[name] === null) {
      missing.push(problem(FILES[name], `The base commit has no ${FILES[name]} to compare with.`));
    }
  }
  if (missing.length) return stop("the base lacks a file the check needs.", missing);

  if (!deps.changed()) {
    return stop("nothing under src-tauri/ differs, so nothing was built.", []);
  }

  const before = {
    checksums: parseChecksums(base.checksums),
    schema: parseSchema(base.schema),
    written: parseWritten(base.written),
    exceptions: entries(base.exceptions),
  };
  const exceptions = entries(bytes.exceptions);

  const deadline = Date.now() + cargoMs;
  const cargo = (test, extra) =>
    deps.cargo(
      ["test", "--locked", "--lib", test, "--", "--exact", ...extra],
      deadline - Date.now(),
    );
  const built = withRecords(
    root,
    base.records,
    () => {
      const list = cargo(LIST_TEST, ["--nocapture"]);
      if (list.failure || list.status !== 0) return { list };
      return { list, written: cargo(WRITTEN_TEST, []) };
    },
    log,
  );

  const during = "with main's copy of records.rs in place";
  const { list, written } = built;
  if (list.failure || list.status !== 0) {
    const why = list.failure ?? `failed with status ${list.status}`;
    return stop("the lists could not be built.", [
      problem(FILES.records, `The list test ${why}, ${during}:\n${tail(list)}`),
    ]);
  }
  let handOff;
  try {
    handOff = parseHandOff(list.stdout);
  } catch (error) {
    return stop("the list is unreadable.", [
      problem(FILES.records, `${error.message}, ${during}:\n${tail(list)}`),
    ]);
  }
  const ran = String(written.stdout)
    .split("\n")
    .some((line) => line.trimEnd() === `test ${WRITTEN_TEST} ... ok`);
  if (written.failure || written.status !== 0 || !ran) {
    const why = written.failure ?? (written.status ? "failed" : "did not run");
    return stop("what is filled could not be checked.", [
      problem(FILES.writtenRs, `The test ${WRITTEN_TEST} ${why}, ${during}:\n${tail(written)}`),
    ]);
  }

  const releases = new Map();
  for (const line of exceptions.slice(before.exceptions.length)) {
    const tag = parseException(line.text)?.tag;
    if (!tag || releases.has(tag)) continue;
    const release = deps.release(tag);
    try {
      releases.set(
        tag,
        release.text === undefined ? release : { written: parseWritten(release.text) },
      );
    } catch (error) {
      releases.set(tag, { error: `${tag}: ${error.message}` });
    }
  }

  const result = compare({
    base: before,
    change: {
      ...handOff,
      written: parseWritten(readPlain(root, FILES.written)),
      exceptions,
    },
    releases,
  });
  const answer = judge(baseName, result);
  return { verdict: answer, excepted: answer.outcome === "pass" ? result.excepted : [] };
}

// --- git and cargo -----------------------------------------------------------

const GIT_ENV = { GIT_OPTIONAL_LOCKS: "0", GIT_TERMINAL_PROMPT: "0" };

function tryGit(root, args, timeout = 60_000) {
  return runChild("git", args, { cwd: root, env: GIT_ENV, timeout, maxBuffer: 16 * 1024 * 1024 });
}

function git(root, args, timeout) {
  const result = tryGit(root, args, timeout);
  if (result.failure || result.status !== 0) {
    const why = result.failure ?? result.stderr.trim();
    throw new Error(`git ${args[0]} failed: ${clip(why, 600)}`);
  }
  return result.stdout;
}

function commit(root, name) {
  return git(root, ["rev-parse", "--verify", "--end-of-options", `${name}^{commit}`])
    .toString()
    .trim();
}

/** The file at a commit, or `null` when the commit does not have it. */
function show(root, id, file) {
  if (git(root, ["ls-tree", id, "--", file]).length === 0) return null;
  return git(root, ["show", `${id}:${file}`]);
}

/** The release's written.txt. Fetches the one tag when it is not here. */
function readRelease(root, tag) {
  try {
    const local = tryGit(root, ["rev-parse", "--verify", "--quiet", `refs/tags/${tag}^{commit}`]);
    let id = local.stdout.toString().trim();
    if (local.status !== 0) {
      const shallow = git(root, ["rev-parse", "--is-shallow-repository"]).toString().trim();
      // `--depth` in a full clone would cut the developer's history.
      const depth = shallow === "true" ? ["--depth=1"] : [];
      git(root, ["fetch", "--no-tags", ...depth, "origin", `refs/tags/${tag}`], 120_000);
      id = commit(root, "FETCH_HEAD");
    }
    const text = show(root, id, FILES.written);
    if (text === null) {
      return { error: `${tag} has no written.txt: it is from before these files existed.` };
    }
    return { text };
  } catch (error) {
    return { error: `${tag} could not be read: ${error.message}` };
  }
}

/** The real `deps` of `check`. In the factory there are no tags to read. */
function realDeps(root, base, factory) {
  return {
    baseFile: (file) => show(root, base, file),
    changed: () =>
      touchesSrcTauri(
        git(root, ["diff", "--name-only", "-z", "--no-renames", base, "--", "src-tauri"]),
        git(root, ["ls-files", "-z", "--others", "--exclude-standard", "--", "src-tauri"]),
      ),
    cargo: (args, timeout) =>
      runChild("cargo", args, {
        cwd: path.join(root, "src-tauri"),
        env: { CARGO_TERM_COLOR: "never" },
        timeout,
      }),
    release: (tag) => (factory ? { unread: true } : readRelease(root, tag)),
  };
}

function run(baseName, factory) {
  try {
    const root = runChild("git", ["rev-parse", "--show-toplevel"], { timeout: 60_000 });
    if (root.failure || root.status !== 0) throw new Error("not in a git repository");
    const top = realpathSync.native(root.stdout.toString().trim());
    const base = commit(top, baseName);
    return check({ root: top, baseName: base.slice(0, 7), deps: realDeps(top, base, factory) });
  } catch (error) {
    return {
      verdict: verdict("The check could not run.", [{ message: `${error.message}` }]),
      excepted: [],
    };
  }
}

/** The lines for a log. The last is always the outcome. */
export function lines({ verdict: answer, excepted }) {
  const at = ({ file, line }) => (file ? `${file}:${line}: ` : "");
  return [
    answer.summary,
    ...answer.findings.map((f) => `${at(f)}${f.message}`),
    ...excepted.map((e) => `${at({ file: FILES.exceptions, line: e.line })}excepted: ${e.text}`),
    `migration guard: ${answer.outcome}`,
  ];
}

function main() {
  const argument = process.argv[2];
  if (argument === undefined && process.stdin.isTTY) {
    console.error("usage: node guard.mjs <base commit>");
    process.exit(2);
  }
  // Handled so that Node lives to put records.rs back.
  process.on("SIGINT", () => {});
  process.on("SIGTERM", () => {});

  const request = argument === undefined ? JSON.parse(readFileSync(0, "utf8")) : null;
  const result = run(request ? request.task.base_commit : argument, request !== null);
  if (request) writeFileSync(request.result_file, JSON.stringify(result.verdict));
  console.log(lines(result).join("\n"));
  process.exitCode = !request && result.verdict.outcome !== "pass" ? 1 : 0;
}

function isRunAsScript() {
  if (!process.argv[1]) return false;
  try {
    return (
      realpathSync.native(process.argv[1]) === realpathSync.native(fileURLToPath(import.meta.url))
    );
  } catch {
    return false;
  }
}

if (isRunAsScript()) main();
