import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, readFileSync } from "node:fs";
import { relative } from "node:path";

const bin = process.argv[2] ?? ".venv/bin";
const baseline = "scripts/lint-baseline.txt";

function run(command: string, args: string[], diagnostics = false): string {
  const result = spawnSync(command, args, { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
  if (result.error) throw result.error;
  if (result.status !== 0 && !(diagnostics && result.status === 1 && result.stdout.trim() !== "[]")) {
    process.stderr.write(result.stdout);
    throw new Error(`${command} failed: ${result.signal ?? result.status}`);
  }
  return result.stdout;
}

// Git includes new work locally without descending into the upstream checkout.
const files = run("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard",
  "--", ".", ":!vendor", ":!**/node_modules/**"])
  .split("\0").filter(path => path && lstatSync(path, { throwIfNoEntry: false })?.isFile())
  .map(path => `./${path}`);
const matching = (pattern: RegExp) => files.filter(path => pattern.test(path));
const shell: string[] = [];
for (const file of files) {
  if (/\.(?:sh|bash|ksh)$/i.test(file) ||
      /^#!.*[ /](?:ba|da|k)?sh(?:\s|$)/.test(await Bun.file(file).slice(0, 128).text())) {
    shell.push(file);
  }
}

// These tools return JSON arrays and exit 1 for findings. Never baseline a tool failure.
type Location = { file: string; line: number; column: number; message: string };
type Diagnostic = Location & { rule: string };
type Ruff = { filename: string; location: { row: number; column: number }; code: string; message: string };
function check<T>(tool: string, options: string[], paths: string[]): T[] {
  if (!paths.length) throw new Error(`No inputs for ${tool}`);
  const findings = JSON.parse(run(`${bin}/${tool}`, [...options, ...paths], true));
  if (!Array.isArray(findings)) throw new Error(`Unexpected ${tool} output`);
  return findings;
}

// hass_wrapper.rs executes each snippet with these specific globals. Never
// disable undefined-name checks for the rest of the file or other modules.
const injected = new Map([
  ["./crates/ha-py-bridge/embedded_python/application_credentials.py", ["_hass", "_credentials_json"]],
  ["./crates/ha-py-bridge/embedded_python/config_entries_wrapper.py", ["_registries"]],
  ["./crates/ha-py-bridge/embedded_python/entity_service.py", ["_entity_registry", "_LOGGER", "_hass"]],
]);
const python = matching(/\.pyi?$/i);
const ruff = (paths: string[], builtins: string[] = []) => check<Ruff>("ruff", ["check", "--isolated",
  "--no-cache", "--target-version=py313", "--select=E4,E7,E9,F", "--output-format=json",
  "--config", `builtins=${JSON.stringify(builtins)}`], paths);
const reports = ruff(python.filter(path => !injected.has(path)));
for (const [path, names] of injected) {
  if (python.includes(path)) reports.push(...ruff([path], names));
}
const findings: Diagnostic[] = [
  ...reports.map(({ filename, location, code, message }) => ({
    file: relative(process.cwd(), filename), line: location.row, column: location.column, rule: code, message,
  })),
  // Long links and comparison tables are intentional.
  ...check<Diagnostic>("rumdl", ["check", "--no-cache", "--no-config", "--disable=MD013", "--output-format=json"], matching(/\.(md|markdown)$/i)),
  ...check<Location & { code: number }>("shellcheck", ["--norc", "-f", "json"], shell)
    .map(item => ({ ...item, file: relative(process.cwd(), item.file), rule: `SC${item.code}` })),
];

// Python's tokenizer distinguishes nested blocks from keywords inside strings
// and comments. Positions locate Ruff findings but never enter the key.
function handlerContexts(file: string): Map<number, string> {
  const contexts = new Map<number, string>();
  const scopes: string[] = [];
  const tries: number[] = [];
  const tokens: string[] = [];
  let definition = "";
  const output = run(`${bin}/python`, ["-I", "-m", "tokenize", file]);
  for (const row of output.trimEnd().split("\n")) {
    const match = /^(\d+),\d+-\d+,\d+:\s+(\w+)\s+(.+?)\s*$/.exec(row);
    if (!match) throw new Error(`Unexpected token in ${file}: ${row}`);
    const [, line, kind, value] = match;
    if (kind === "COMMENT" || kind === "NL") continue;
    if (kind === "INDENT") {
      scopes.push(definition);
    } else if (kind === "DEDENT") {
      tries.length = scopes.length;
      scopes.pop();
    }
    if (tokens.at(-1) === "NEWLINE") definition = "";
    if (kind === "NAME") {
      if (value === "'def'" || value === "'class'") definition = value;
      else if (definition === "'def'" || definition === "'class'") definition += value;
      if (value === "'try'") tries[scopes.length] = tokens.length;
      if (value === "'except'") {
        const start = tries[scopes.length];
        if (start === undefined) throw new Error(`No try for ${file}:${line}`);
        contexts.set(Number(line), JSON.stringify([scopes.filter(Boolean), tokens.slice(start)]));
      }
    }
    tokens.push(kind === "NEWLINE" ? kind : `${kind}:${value}`);
  }
  return contexts;
}

// Match individual findings, not line numbers or a file-wide allowance. Keep
// duplicate keys: a second occurrence is a new finding. Delete fixed entries.
const remaining = readFileSync(baseline, "utf8").split("\n").filter(Boolean);
const sources = new Map<string, string[]>();
const handlers = new Map<string, Map<number, string>>();
let failed = false;
for (const { file, line, column, rule, message } of findings) {
  const lines = sources.get(file) ?? readFileSync(file, "utf8").split(/\r?\n/);
  sources.set(file, lines);
  let source = lines[line - 1];
  if (rule === "E722") {
    if (!handlers.has(file)) handlers.set(file, handlerContexts(file));
    const context = handlers.get(file)?.get(line);
    if (!context) throw new Error(`Missing handler context for ${file}:${line}`);
    source = `${context}\n${source}\n${lines[line]}`;
  }
  const fingerprint = createHash("sha256").update(`${message}\0${source}`).digest("hex").slice(0, 16);
  const key = `${file} ${rule} ${fingerprint}`;
  const index = remaining.indexOf(key);
  if (index === -1) {
    console.error(`${file}:${line}:${column}: ${rule} ${message}`);
    failed = true;
  } else {
    remaining.splice(index, 1);
  }
}
if (remaining.length) {
  console.error(`Remove resolved findings from ${baseline}:\n${remaining.join("\n")}`);
  failed = true;
}
if (failed) process.exit(1);
console.log(`No new Markdown, Python or shell findings (${findings.length} baselined).`);

console.log(run(`${bin}/python`, ["scripts/lint-alpha.py", "--", ...matching(/\.(rs|py)$|\/Cargo\.toml$/)]).trim());
const workflows = matching(/^\.\/\.github\/workflows\/.*\.ya?ml$/);
if (!workflows.length) throw new Error("No workflows to lint");
process.stdout.write(run(`${bin}/actionlint`, [`-shellcheck=${bin}/shellcheck`, "-pyflakes=", ...workflows]));
const typescript = matching(/\.(tsx?|[cm]ts)$/i);
if (typescript.length) process.stdout.write(run(`${bin}/oxlint`, ["--deny-warnings", "--no-ignore", ...typescript]));
