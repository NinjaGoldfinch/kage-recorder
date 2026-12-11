// Fails on a colour literal in the window's source (`just colours`).
//
// Every colour in the window is a `ninja-design` token, written as a utility
// (`bg-surface`) or a variable (`var(--color-text)`), or a token at an alpha. A
// literal is a second palette that nobody decided. This walks `src/` for
// `.svelte`, `.ts` and `.css` files and reports each hex, colour function,
// named colour (in a value position) and Tailwind default-palette utility.
//
// Left out: the dev portal (`src/dev/`, `src/lib/components/dev/` and
// `src/lib/styles/dev.css`), which is not restyled, and `*.test.ts`, which does
// not ship: the screenshot suite draws its art tiles with `hsl()`, and a test of
// this very matcher has to write literals.
//
// Comments are stripped first (`/* */`, `<!-- -->` and `//`), so an issue number
// such as `#258` is not a hex. Before it walks, it checks itself on planted
// strings and exits 1 if the matcher misses one, so a regex that stopped
// matching cannot make the walk pass for nothing.
//
// Plain node, no dependency.

import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(import.meta.dirname, "..");

const EXCLUDED = ["src/dev/", "src/lib/components/dev/", "src/lib/styles/dev.css"];

const NAMED = (
  "aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet " +
  "brown burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk crimson cyan " +
  "darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey darkkhaki darkmagenta " +
  "darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen darkslateblue " +
  "darkslategray darkslategrey darkturquoise darkviolet deeppink deepskyblue dimgray dimgrey " +
  "dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro ghostwhite gold goldenrod gray " +
  "green greenyellow grey honeydew hotpink indianred indigo ivory khaki lavender lavenderblush " +
  "lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow lightgray " +
  "lightgreen lightgrey lightpink lightsalmon lightseagreen lightskyblue lightslategray " +
  "lightslategrey lightsteelblue lightyellow lime limegreen linen magenta maroon " +
  "mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue " +
  "mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin " +
  "navajowhite navy oldlace olive olivedrab orange orangered orchid palegoldenrod palegreen " +
  "paleturquoise palevioletred papayawhip peachpuff peru pink plum powderblue purple " +
  "rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown seagreen seashell sienna " +
  "silver skyblue slateblue slategray slategrey snow springgreen steelblue tan teal thistle " +
  "tomato turquoise violet wheat white whitesmoke yellow yellowgreen"
).split(" ");

const PALETTE =
  "slate|gray|zinc|neutral|stone|red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose";
const UTILITY =
  "bg|text|border|ring|outline|fill|stroke|from|via|to|accent|caret|decoration|divide|shadow";

const HEX = /#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})(?![\w-])/g;
const FUNCTION = /\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(\s*[-+.\d]/g;
const TAILWIND = new RegExp(
  `(?<![\\w-])(?:${UTILITY})-(?:(?:${PALETTE})-\\d{2,3}|white|black)(?![\\w-])`,
  "g",
);
const NAME = new RegExp(`(?<![\\w-])(?:${NAMED.join("|")})(?![\\w-])`, "g");

/** The text with its comments blanked out and every newline kept, so a line
 *  number still means the same line. */
export function stripComments(text) {
  const blank = (m) => m.replace(/[^\n]/g, " ");
  return text
    .replace(/\/\*[\s\S]*?\*\//g, blank)
    .replace(/<!--[\s\S]*?-->/g, blank)
    .replace(/(?<![:\\\w"'`])\/\/.*$/gm, blank);
}

/** The parts of a file where a bare word can be a colour: a CSS value, a
 *  `style` attribute, and a Tailwind arbitrary value. Each is [offset, text]. */
function valueContexts(text, file) {
  const out = [];
  const add = (re, group) => {
    for (const m of text.matchAll(re)) {
      out.push([m.index + m[0].indexOf(m[group]), m[group]]);
    }
  };
  if (file.endsWith(".css")) {
    add(/:\s*([^;{}]+)/g, 1);
  } else if (file.endsWith(".svelte")) {
    for (const block of text.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)) {
      for (const m of block[1].matchAll(/:\s*([^;{}]+)/g)) {
        out.push([block.index + block[0].indexOf(block[1]) + m.index + 1, m[1]]);
      }
    }
    add(/\bstyle\s*=\s*"([^"]*)"/g, 1);
    add(/\bstyle:[\w-]+\s*=\s*"([^"]*)"/g, 1);
  }
  add(/\[([^\]\s]+)\]/g, 1);
  return out;
}

/** Every literal in `text`, as `{ line, literal }`. */
export function scan(text, file) {
  const clean = stripComments(text);
  const found = [];
  const lineOf = (index) => clean.slice(0, index).split("\n").length;
  for (const re of [HEX, FUNCTION, TAILWIND]) {
    for (const m of clean.matchAll(re)) found.push({ line: lineOf(m.index), literal: m[0] });
  }
  for (const [offset, value] of valueContexts(clean, file)) {
    const bare = value.replace(/var\([^)]*\)/g, (v) => " ".repeat(v.length));
    for (const m of bare.matchAll(NAME)) {
      found.push({ line: lineOf(offset + m.index), literal: m[0] });
    }
  }
  return found;
}

// --- The matcher, checked on strings it has to catch ------------------------

function selfCheck() {
  const planted = [
    ["a.css", "a { color: #fff }", "#fff"],
    ["a.css", "a { color: #ffff }", "#ffff"],
    ["a.css", "a { color: #ff0000 }", "#ff0000"],
    ["a.css", "a { color: #ff000080 }", "#ff000080"],
    ["a.css", "a { color: rgb(1 2 3) }", "rgb("],
    ["a.css", "a { color: rgba(1, 2, 3, .5) }", "rgba("],
    ["a.css", "a { color: hsl(10 20% 30%) }", "hsl("],
    ["a.css", "a { color: oklch(0.7 0.1 250) }", "oklch("],
    ["a.css", "a { color: red }", "red"],
    ["a.css", "a { border: 1px solid white }", "white"],
    ["a.svelte", '<div style="color: tomato">x</div>', "tomato"],
    ["a.svelte", "<style>.a { background: navy; }</style>", "navy"],
    ["a.svelte", '<div class="bg-[red]">x</div>', "red"],
    ["a.svelte", '<div class="bg-slate-500">x</div>', "bg-slate-500"],
    ["a.svelte", '<div class="text-white">x</div>', "text-white"],
    ["a.ts", 'const c = "#abc123";', "#abc123"],
  ];
  const clean = [
    ["a.css", "/* #258 and #ff0000 are comments */ a { color: var(--color-text) }"],
    ["a.svelte", "<!-- #ff0000, issue #258 --><p>Red and white</p>"],
    ["a.ts", "// rgb(1 2 3) is a comment\nconst a = 1;"],
    ["a.ts", 'const url = "https://example.com/#top";'],
    ["a.css", "a { color: transparent; border-color: currentColor }"],
    ["a.css", "a { background: color-mix(in oklab, var(--color-win) 15%, transparent) }"],
    ["a.svelte", '<div class="bg-surface text-text border-border-strong">x</div>'],
  ];
  const failures = [];
  for (const [file, text, literal] of planted) {
    const hits = scan(text, file).map((h) => h.literal);
    if (!hits.some((h) => h === literal || h.startsWith(literal))) {
      failures.push(`missed ${literal} in ${JSON.stringify(text)}`);
    }
  }
  for (const [file, text] of clean) {
    const hits = scan(text, file);
    if (hits.length > 0) {
      failures.push(`flagged ${hits[0].literal} in ${JSON.stringify(text)}`);
    }
  }
  if (failures.length > 0) {
    console.error(`colour-literals: the matcher fails its own check:\n  ${failures.join("\n  ")}`);
    process.exit(1);
  }
}

// --- The walk ---------------------------------------------------------------

function* walk(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) yield* walk(full);
    else yield full;
  }
}

function included(file) {
  const rel = path.relative(root, file).replaceAll("\\", "/");
  if (!/\.(svelte|ts|css)$/.test(rel)) return false;
  if (/\.test\.ts$/.test(rel)) return false;
  return !EXCLUDED.some((x) => (x.endsWith("/") ? rel.startsWith(x) : rel === x));
}

function main() {
  selfCheck();
  let count = 0;
  let files = 0;
  for (const file of walk(path.join(root, "src"))) {
    if (!included(file)) continue;
    files++;
    for (const { line, literal } of scan(readFileSync(file, "utf8"), file)) {
      console.error(`${path.relative(root, file).replaceAll("\\", "/")}:${line}: ${literal}`);
      count++;
    }
  }
  if (files === 0) {
    console.error("colour-literals: found no files to check");
    process.exit(1);
  }
  if (count > 0) {
    console.error(
      `colour-literals: ${count} colour literal${count === 1 ? "" : "s"} outside the tokens`,
    );
    process.exit(1);
  }
  console.log(`colour-literals: ${files} files, no colour literal`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
