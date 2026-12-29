// @vitest-environment node
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import {
  check,
  clip,
  compare,
  FILES,
  judge,
  lines,
  parseChecksums,
  parseException,
  parseHandOff,
  parseSchema,
  parseWritten,
  runChild,
  touchesSrcTauri,
  verdict,
  withRecords,
} from "./guard.mjs";

const repository = fileURLToPath(new URL("../../../", import.meta.url));
const scratch = [];

function folder() {
  const made = mkdtempSync(path.join(tmpdir(), "kage-guard-test-"));
  scratch.push(made);
  return made;
}

afterAll(() => {
  for (const made of scratch) rmSync(made, { recursive: true, force: true });
});

const md5 = (text) => createHash("md5").update(text).digest("hex");

/** A small library: two migrations, three columns. */
function library() {
  return {
    checksums: [md5("one"), md5("two")],
    columns: [
      ["samples.id", "INTEGER", true],
      ["samples.our_level", "INTEGER", true],
      ["samples.our_rank", "TEXT", false],
    ],
    exceptions: [],
  };
}

function files({ checksums, columns, exceptions }) {
  return {
    checksums: `# saved\n${checksums.map((sum, i) => `${i + 1} ${sum}\n`).join("")}`,
    schema: `# columns\n${columns.map(([name, type]) => `${name} ${type}\n`).join("")}`,
    written: `# filled\n${columns
      .map(([name, , filled]) => (filled ? `filled ${name}\n` : `unfilled ${name} not yet\n`))
      .join("")}`,
    exceptions: `# the header\n${exceptions.map((line) => `${line}\n`).join("")}`,
    records: "// main's records.rs\n",
    writtenRs: "// written.rs\n",
    guard: "// guard\n",
  };
}

function handOff({ checksums, columns }) {
  return [
    "",
    "running 1 test",
    "test db::migrations::records::list_for_the_guard ... ",
    "kage-migrations 1",
    ...checksums.map((sum, i) => `checksum ${i + 1} ${sum}`),
    ...columns.map(([name, type]) => `column ${name} ${type}`),
    `end ${checksums.length} ${columns.length}`,
    "ok",
    "",
  ].join("\n");
}

const WRITTEN_OK =
  "test db::migrations::written::written_txt_matches_what_the_save_functions_fill ... ok\n";

function write(root, file, text) {
  const full = path.join(root, ...file.split("/"));
  mkdirSync(path.dirname(full), { recursive: true });
  writeFileSync(full, text);
}

const read = (root, file) => readFileSync(path.join(root, ...file.split("/")), "utf8");

const ran = (stdout, status = 0, more = {}) => ({
  status,
  stdout: Buffer.from(stdout),
  stderr: "",
  failure: null,
  ...more,
});

/**
 * Runs the whole check with the base's files read from one folder and the
 * change's from another, and no git or cargo.
 */
function guard(edit = () => {}, options = {}) {
  const before = library();
  Object.assign(before, options.before);
  const after = structuredClone(before);
  edit(after);
  const baseRoot = folder();
  const root = folder();
  for (const [name, text] of Object.entries(files(before))) write(baseRoot, FILES[name], text);
  for (const [name, text] of Object.entries(files(after))) write(root, FILES[name], text);
  // The change's records.rs differs, so the base's is swapped in.
  write(root, FILES.records, "// the change's records.rs\n");
  options.tamper?.(root, baseRoot);

  const calls = [];
  const log = [];
  const result = check({
    root,
    baseName: "74bc861",
    log: (line) => log.push(line),
    deps: {
      baseFile: (file) =>
        existsSync(path.join(baseRoot, file)) ? readFileSync(path.join(baseRoot, file)) : null,
      changed: () => true,
      cargo: (args) => {
        calls.push({ test: args[3], args, records: read(root, FILES.records) });
        return args[3].endsWith("list_for_the_guard") ? ran(handOff(after)) : ran(WRITTEN_OK);
      },
      release: (tag) => options.releases?.[tag] ?? { error: `${tag} could not be read` },
      ...options.deps,
    },
  });
  return { ...result, calls, log, root, output: lines(result) };
}

const messages = (result) => result.verdict.findings.map((f) => f.message).join("\n");

/** A release's written.txt, in the shape `deps.release` answers. */
const release = (...columns) => ({ text: columns.join("\n") });

const stopFillingLevel = (change) => {
  change.columns[1][2] = false;
  change.columns[2][2] = true;
};
const dropLevel = (change) => {
  change.columns.splice(1, 1);
};
const excepting = (line, edit) => (change) => {
  edit(change);
  change.exceptions.push(line);
};
const unfilledLevel = { columns: [...library().columns] };
unfilledLevel.columns[1] = ["samples.our_level", "INTEGER", false];

describe("what the guard finds", () => {
  it("passes a new migration, column and table", () => {
    const result = guard((change) => {
      change.checksums.push(md5("three"));
      change.columns.push(["samples.new", "TEXT", true], ["new_table.id", "INTEGER", false]);
    });
    expect(result.verdict).toEqual({
      protocol: 1,
      outcome: "pass",
      summary: "Compared with main at 74bc861: nothing shipped changed without an exception.",
      findings: [],
    });
    expect(result.output.at(-1)).toBe("migration guard: pass");
  });

  it.each([
    ["changed", (c) => c.checksums.splice(1, 1, md5("edited")), /Migration 2 is on main and was/],
    ["gone", (c) => c.checksums.pop(), /Migration 2 is on main and was changed or removed/],
    ["moved", (c) => c.checksums.reverse(), /out of order: 1 \(now at position 2\)/],
    [
      "all different",
      (c) => c.checksums.splice(0, 2, md5("a"), md5("b")),
      /Every checksum differs.*owner migrations <reason>/,
    ],
    ["column gone", dropLevel, /On main and missing here: samples.our_level INTEGER/],
    [
      "column retyped",
      (c) => c.columns[1].splice(1, 1, "BLOB"),
      /samples.our_level is INTEGER on main and BLOB here/,
    ],
    ["no longer filled", stopFillingLevel, /Filled on main and no longer: samples.our_level/],
  ])("reports a checksum or column that is %s", (_, edit, expected) => {
    const result = guard(edit);
    expect(result.verdict.outcome).toBe("repair");
    expect(result.verdict.findings).toHaveLength(1);
    expect(messages(result)).toMatch(expected);
    expect(result.output.at(-1)).toBe("migration guard: repair");
  });
});

describe("exceptions", () => {
  const unwritten = "unwritten samples.our_level replaced-by samples.our_rank since v0.2.0";
  const dropped = "dropped samples.our_level since v0.3.0";

  it("passes unwritten when the release fills both, and names it", () => {
    const result = guard(excepting(unwritten, stopFillingLevel), {
      releases: {
        "v0.2.0": release("filled samples.our_level", "filled samples.our_rank"),
      },
    });
    expect(result.verdict.outcome).toBe("pass");
    expect(result.verdict.summary).toContain("Passed by: unwritten samples.our_level.");
    expect(result.output).toContain(`${FILES.exceptions}:2: excepted: ${unwritten}`);
  });

  it.each([
    [
      ["filled samples.our_level", "unfilled samples.our_rank later"],
      /does not fill samples.our_rank/,
    ],
    [
      ["unfilled samples.our_level later", "filled samples.our_rank"],
      /does not fill samples.our_level/,
    ],
    [["filled samples.our_level"], /does not fill samples.our_rank/],
  ])("refuses unwritten for a wrong release: %j", (columns, expected) => {
    const result = guard(excepting(unwritten, stopFillingLevel), {
      releases: { "v0.2.0": release(...columns) },
    });
    expect(result.verdict.findings).toHaveLength(1);
    expect(result.verdict.findings[0]).toMatchObject({ file: FILES.exceptions, line: 2 });
    expect(messages(result)).toMatch(expected);
  });

  it("passes dropped when the release had stopped filling the column", () => {
    const result = guard(excepting(dropped, dropLevel), {
      before: unfilledLevel,
      releases: { "v0.3.0": release("unfilled samples.our_level replaced") },
    });
    expect(result.verdict.outcome).toBe("pass");
    expect(result.verdict.summary).toContain("dropped samples.our_level");
  });

  it.each([
    [["filled samples.our_level"], /v0.3.0 still fills samples.our_level/],
    [["filled samples.id"], /v0.3.0 does not list samples.our_level/],
  ])("refuses dropped for a wrong release: %j", (columns, expected) => {
    const result = guard(excepting(dropped, dropLevel), {
      releases: { "v0.3.0": release(...columns) },
    });
    expect(messages(result)).toMatch(expected);
  });

  it("refuses a release that cannot be read or predates the files", () => {
    const missing = guard(excepting(dropped, dropLevel));
    expect(messages(missing)).toMatch(/v0.3.0 could not be read/);
    const old = guard(excepting(dropped, dropLevel), {
      releases: { "v0.3.0": { error: "v0.3.0 has no written.txt" } },
    });
    expect(messages(old)).toMatch(/has no written.txt/);
  });

  it("refuses an alpha release", () => {
    const result = guard(excepting("dropped samples.our_level since v0.3.0-alpha.1", dropLevel));
    expect(messages(result)).toMatch(/a stable release, with no suffix/);
  });

  it("passes a release it cannot read here, and says so", () => {
    const result = guard(excepting(dropped, dropLevel), {
      releases: { "v0.3.0": { unread: true } },
    });
    expect(result.verdict.outcome).toBe("pass");
    expect(result.verdict.summary).toContain(
      "The release in 1 exception was not checked here; Windows CI checks it.",
    );
  });

  it.each([
    ["owner samples.our_level because I said", dropLevel],
    ["owner samples.our_level because I said", (c) => c.columns[1].splice(1, 1, "BLOB")],
    ["owner migration.2 because I said", (c) => c.checksums.splice(1, 1, md5("edited"))],
    ["owner migrations the bump", (c) => c.checksums.splice(0, 2, md5("a"), md5("b"))],
  ])("takes the owner's decision: %s", (line, edit) => {
    const result = guard(excepting(line, edit));
    expect(result.verdict.outcome).toBe("pass");
    expect(result.verdict.summary).toContain("Passed by: owner ");
  });

  it("refuses `owner migrations` unless every checksum differs", () => {
    const result = guard(
      excepting("owner migrations why", (c) => c.checksums.splice(1, 1, md5("edited"))),
    );
    expect(messages(result)).toMatch(/excuses nothing/);
    expect(messages(result)).toMatch(/Migration 2 is on main/);
  });

  it("lets an old line excuse nothing", () => {
    const result = guard(
      (change) => {
        change.columns[1][1] = "BLOB";
      },
      { before: { exceptions: ["owner samples.our_level an earlier change"] } },
    );
    expect(result.verdict.outcome).toBe("repair");
  });

  it.each([
    ["edited", (c) => c.exceptions.splice(0, 1, "owner samples.id another")],
    ["removed", (c) => c.exceptions.splice(0, 1)],
  ])("refuses a line of main's that is %s", (_, edit) => {
    const result = guard(edit, { before: { exceptions: ["owner samples.id reason"] } });
    expect(messages(result)).toMatch(/A line on main was edited, moved or removed/);
  });

  it.each([
    ["owner samples.our_level", /not one of/],
    ["please", /not one of/],
    ["owner samples.id no reason to", /excuses nothing/],
  ])("refuses a malformed or unused line: %s", (line, expected) => {
    expect(messages(guard(excepting(line, () => {})))).toMatch(expected);
  });

  it("keeps the names of many exceptions within the summary", () => {
    const excepted = Array.from({ length: 60 }, (_, i) => ({
      kind: "owner",
      subject: `a_table.a_column_${i}`,
    }));
    const { summary } = judge("74bc861", { findings: [], excepted, unread: 0, counts: [] });
    expect(summary.length).toBeLessThanOrEqual(500);
    expect(summary).toMatch(/owner a_table.a_column_0, .*, and \d+ more\.$/);
  });
});

describe("reading", () => {
  it("strips a carriage return in every parser", () => {
    const sum = md5("x");
    expect(parseChecksums(`1 ${sum}\r\n`)).toEqual([{ md5: sum, line: 1 }]);
    expect(parseSchema("a.b TEXT\r\n").get("a.b").type).toBe("TEXT");
    expect(parseWritten("filled a.b\r\n").get("a.b").filled).toBe(true);
    const list = handOff(library()).replaceAll("\n", "\r\n");
    expect(parseHandOff(list).columns.size).toBe(3);
  });

  it.each([
    ["is unfinished", (t) => t.replace(/end .*/, ""), /did not finish/],
    ["appears twice", (t) => t + t, /twice/],
    ["has a line before it", (t) => `column a.b TEXT\n${t}`, /outside/],
    ["has a line after it", (t) => `${t}checksum 1 ${md5("x")}\n`, /outside/],
    ["has the wrong counts", (t) => t.replace(/end .*/, "end 9 9"), /counts differ/],
  ])("refuses a list that %s", (_, edit, expected) => {
    expect(() => parseHandOff(edit(handOff(library())))).toThrow(expected);
  });

  it("refuses files it cannot read", () => {
    expect(() => parseChecksums("2 abc")).toThrow();
    expect(() => parseSchema("nonsense")).toThrow();
    expect(() => parseWritten("filled a.b\nfilled a.b")).toThrow();
    expect(parseException("unwritten a.b replaced-by a.c since v1")).toBeNull();
  });

  it("sees a change under src-tauri in either list", () => {
    expect(touchesSrcTauri("", "")).toBe(false);
    expect(touchesSrcTauri("src-tauri/a.rs\0", "")).toBe(true);
    expect(touchesSrcTauri(Buffer.from(""), Buffer.from("src-tauri/b.rs\0"))).toBe(true);
  });

  it("reads the repository's own files, which pass compared with themselves", () => {
    const text = (name) => readFileSync(path.join(repository, FILES[name]), "utf8");
    const schema = parseSchema(text("schema"));
    const base = {
      checksums: parseChecksums(text("checksums")),
      schema,
      written: parseWritten(text("written")),
      exceptions: [],
    };
    expect([...base.written.keys()]).toEqual([...schema.keys()]);
    const change = {
      checksums: base.checksums.map((c) => c.md5),
      columns: new Map([...schema].map(([name, { type }]) => [name, type])),
      written: base.written,
      exceptions: [],
    };
    expect(compare({ base, change, releases: new Map() }).findings).toEqual([]);
  });
});

describe("the verdict", () => {
  it("holds only the allowed keys, within the lengths", () => {
    const answer = verdict("s".repeat(900), [{ message: "m".repeat(3000), extra: 1 }]);
    expect(Object.keys(answer)).toEqual(["protocol", "outcome", "summary", "findings"]);
    expect(answer.summary).toHaveLength(500);
    expect(Object.keys(answer.findings[0])).toEqual(["message"]);
    expect(answer.findings[0].message).toHaveLength(2000);
  });

  it("holds at most 100 findings and says how many were left out", () => {
    const many = Array.from({ length: 250 }, (_, i) => ({ file: "a", line: 1, message: `${i}` }));
    const answer = verdict("x", many);
    expect(answer.findings).toHaveLength(100);
    expect(answer.findings.at(-1).message).toBe("151 more findings were left out.");
    expect(verdict("x", many.slice(0, 100)).findings.at(-1).message).toBe("99");
  });

  it("cuts control characters and long lines", () => {
    expect(clip("a\u001b[31mb")).toBe("a [31mb");
    expect(clip("x".repeat(999))).toHaveLength(200);
  });
});

describe("the run", () => {
  it("builds both lists with the base's records.rs, then puts the change's back", () => {
    const result = guard();
    expect(result.calls.map((c) => c.records)).toEqual([
      "// main's records.rs\n",
      "// main's records.rs\n",
    ]);
    expect(result.calls[0].args).toContain("--nocapture");
    expect(result.calls[1].args).not.toContain("--nocapture");
    expect(read(result.root, FILES.records)).toBe("// the change's records.rs\n");
    const saved = /saved at (.*records\.rs) while/.exec(result.log[0])[1];
    scratch.push(path.dirname(saved));
    expect(readFileSync(saved, "utf8")).toBe("// the change's records.rs\n");
  });

  it("restores records.rs after an error, and removes it when there was none", () => {
    const root = folder();
    const fail = () => {
      throw new Error("boom");
    };
    write(root, FILES.records, "own");
    expect(() => withRecords(root, Buffer.from("main"), fail, () => {})).toThrow("boom");
    expect(read(root, FILES.records)).toBe("own");

    rmSync(path.join(root, FILES.records));
    expect(() => withRecords(root, Buffer.from("main"), fail, () => {})).toThrow("boom");
    expect(existsSync(path.join(root, FILES.records))).toBe(false);
  });

  it("reports a records.rs that does not compile, and does not run the second test", () => {
    const result = guard(undefined, {
      deps: {
        cargo: () => ran("", 101, { stderr: "error[E0425]: cannot find function `list`" }),
      },
    });
    expect(result.verdict.outcome).toBe("repair");
    expect(messages(result)).toMatch(
      /failed with status 101, with main's copy of records.rs in place:\n[\s\S]*E0425/,
    );
    expect(read(result.root, FILES.records)).toBe("// the change's records.rs\n");
  });

  it.each([
    ["did not run", ran("running 0 tests\n")],
    ["failed", ran("", 101)],
    ["ran out of time", ran("", null, { failure: "ran out of time" })],
  ])("requires the written test by name: it %s", (why, answer) => {
    const after = library();
    const result = guard(undefined, {
      deps: {
        cargo: (args) => (args[3].includes("records") ? ran(handOff(after)) : answer),
      },
    });
    expect(result.verdict.outcome).toBe("repair");
    expect(messages(result)).toContain(`fill ${why}`);
  });

  it("builds nothing when nothing under src-tauri differs", () => {
    const result = guard(undefined, { deps: { changed: () => false } });
    expect(result.verdict.outcome).toBe("pass");
    expect(result.calls).toEqual([]);
  });

  it.each(["records", "schema", "written", "exceptions"])("needs %s on the base", (name) => {
    const result = guard(undefined, {
      tamper: (_, baseRoot) => rmSync(path.join(baseRoot, FILES[name])),
      deps: { changed: () => false },
    });
    expect(result.verdict.outcome).toBe("repair");
    expect(messages(result)).toContain(`The base commit has no ${FILES[name]}`);
  });

  it.each(["records", "schema", "written", "exceptions", "guard"])(
    "refuses a folder in place of %s",
    (name) => {
      const result = guard(undefined, {
        tamper: (root) => {
          rmSync(path.join(root, FILES[name]));
          mkdirSync(path.join(root, FILES[name]));
        },
      });
      expect(messages(result)).toContain(`${FILES[name]} is not a plain file`);
      expect(result.calls).toEqual([]);
    },
  );

  it.for(["records", "schema", "written", "exceptions"])(
    "refuses a symlink in place of %s",
    (name, { skip }) => {
      let linked = true;
      const result = guard(undefined, {
        tamper: (root) => {
          const file = path.join(root, FILES[name]);
          const target = path.join(folder(), "target");
          cpSync(file, target);
          rmSync(file);
          try {
            symlinkSync(target, file);
          } catch {
            linked = false;
          }
        },
      });
      if (!linked) skip();
      expect(messages(result)).toContain(`${FILES[name]} is not a plain file`);
      expect(result.calls).toEqual([]);
    },
  );

  it("ends a child that outlives its time", () => {
    const result = runChild(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], {
      timeout: 500,
    });
    expect(result.failure).toBe("ran out of time");
  });

  it("ends a child that prints too much", () => {
    const result = runChild(process.execPath, ["-e", "process.stdout.write('x'.repeat(10000))"], {
      timeout: 30_000,
      maxBuffer: 100,
    });
    expect(result.failure).toBe("printed too much");
  });
});
