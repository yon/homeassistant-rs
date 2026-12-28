import { spawn } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";

const upstream = "https://github.com/home-assistant/core.git";
const checker = join(import.meta.dir, "check.ts");
const lockDir = "reference-watch-locks";
const reportPath = "reference-watch.json";
const inputs = ["core", "commit", "python", "frontend", "test", "uv", "testSha256", "lockSha256"] as const;
const fields = [...inputs, "outcome", "observation"] as const;
type Pin = Record<typeof inputs[number], string>;
type Result = Pin & { track: "stable" | "candidate"; outcome: string; observation: unknown };
type Target = { track: "stable" | "next" | "dev"; ref: string; commit: string };
type Check = Target & { result?: Result; lock?: string; changed?: string[]; error?: string; diagnostic?: string };
const checks: Check[] = [];
let manifest: Pin;

// Actions uploads just this directory. Preserve earlier local reports as well.
const output = process.env.GITHUB_OUTPUT || existsSync(reportPath) || existsSync(lockDir)
  ? mkdtempSync(join(tmpdir(), "ha-watch-")) : process.cwd();
if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, "directory=" + output + "\n");
console.log("Watch report:", join(output, reportPath));

// Translate HA's b0 and rc1 suffixes so prereleases sort before the final tag.
function version(tag: string) {
  const match = /^(\d{4}\.\d+\.\d+)(?:(b|rc)(\d+))?$/.exec(tag);
  if (!match) return;
  const [, base, stage, n] = match;
  return stage ? `${base}-${stage}.${n}` : base;
}

function discover(stable: Target): Target[] {
  const remote = Bun.spawnSync(["git", "ls-remote", upstream, "refs/tags/*", "refs/heads/dev"],
    { stderr: "inherit", timeout: 60_000 });
  if (remote.exitCode !== 0 || remote.signalCode) throw Error("Could not list upstream tags and dev");
  const refs = new Map<string, string>();
  for (const line of remote.stdout.toString().trim().split("\n")) {
    const [sha, ref] = line.split("\t");
    if (!ref || !/^[0-9a-f]{40}$/.test(sha)) throw Error("Invalid or missing upstream refs");
    refs.set(ref, sha);
  }
  // Annotated tags point to tag objects. Use the peeled commit instead.
  const resolve = (ref: string) => refs.get(`${ref}^{}`) ?? refs.get(ref);
  if (resolve(`refs/tags/${stable.ref}`) !== stable.commit) {
    throw Error("Stable tag missing or different from the reviewed commit");
  }
  const releases: (Target & { version: string })[] = [];
  for (const name of refs.keys()) {
    if (!name.startsWith("refs/tags/")) continue;
    const ref = name.slice("refs/tags/".length);
    const v = version(ref);
    if (v && Bun.semver.order(v, stable.ref) > 0) {
      releases.push({ track: "next", ref, commit: resolve(name) ?? "", version: v });
    }
  }
  releases.sort((a, b) => Bun.semver.order(a.version, b.version));
  return [...releases.map(({ track, ref, commit }) => ({ track, ref, commit })),
    { track: "dev", ref: "dev", commit: refs.get("refs/heads/dev") ?? "" }];
}

function record(check: Check) {
  checks.push(check);
  writeFileSync(join(output, reportPath), JSON.stringify({ upstream, manifest, checks }, null, 2) + "\n");
  const label = check.ref === "dev" ? "dev (early warning)" : check.ref;
  const status = check.error ? `FAILED: ${check.error}` :
    check.changed ? `Review: ${check.changed.join(", ") || "no changes"}` : "Baseline passed";
  const line = `- ${label} ${check.commit}: ${status}`;
  console.log(line);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, line + "\n");
  if (check.error) process.exitCode = 1;
}

// Keep time for upload even when an upstream dependency or case stalls.
const deadline = Date.now() + 155 * 60_000;
class ProbeFailure extends Error {
  constructor(reason: string, readonly diagnostic: string) { super(reason); }
}

function failure(error: unknown) {
  if (error instanceof ProbeFailure) return { error: error.message, diagnostic: error.diagnostic };
  return { error: String(error) };
}

async function probe(cwd: string, args: string[]) {
  const timeout = Math.min(10 * 60_000, deadline - Date.now());
  if (timeout <= 0) throw Error("Comparison budget exhausted");
  let diagnostic = "";
  let timedOut = false;
  const code = await new Promise<number | null>((resolve, reject) => {
    const child = spawn(process.execPath, [checker, ...args], { cwd, detached: true });
    const capture = (chunk: Buffer) => { diagnostic = (diagnostic + chunk.toString()).slice(-8192); };
    child.stderr.on("data", capture);
    child.stdout.on("data", capture);
    const timer = setTimeout(() => {
      timedOut = true;
      // Stop the checker and its Git, uv or pytest descendants as one POSIX job.
      if (child.pid) process.kill(-child.pid, "SIGKILL");
    }, timeout);
    child.once("error", error => { clearTimeout(timer); reject(error); });
    child.once("close", status => { clearTimeout(timer); resolve(status); });
  });
  if (code === 0 && !timedOut) return;
  const reason = timedOut ? "Timed out" : /not found:|no tests ran|not collected/i.test(diagnostic) ? "Missing case"
    : /FAILED .*::|AssertionError: assert/.test(diagnostic) ? "Assertion failed"
    : /Failed: git /.test(diagnostic) ? "Source unavailable"
    : /Failed: uv /.test(diagnostic) ? "Environment setup failed" : "Stock check failed";
  throw new ProbeFailure(reason, diagnostic);
}

async function run(target: Target, pin: Pin) {
  if (!target.commit) throw Error("Missing upstream commit");
  console.log(`Checking ${target.track}: ${target.ref} at ${target.commit}`);
  const stable = target.track === "stable";
  const args = stable ? [] : ["--candidate", target.commit];
  const cwd = mkdtempSync(join(tmpdir(), "ha-watch-check-"));
  try {
    await probe(cwd, args);
    const path = join(cwd, stable ? "reference-result.json" : "reference-candidate.json");
    if (!existsSync(path)) throw Error("Missing stock result");
    const result: Result = JSON.parse(readFileSync(path, "utf8"));
    if (result.track !== (stable ? "stable" : "candidate")) throw Error("Wrong result track");
    if (result.commit !== target.commit || result.test !== pin.test) throw Error("Wrong commit or test");
    if (result.outcome !== "passed") throw Error("Required case did not pass");
    if (inputs.some(key => typeof result[key] !== "string" || !result[key]) ||
        result.observation == null || result.observation === "" ||
        !/^[a-f0-9]{64}$/.test(result.testSha256) ||
        !/^[a-f0-9]{64}$/.test(result.lockSha256)) throw Error("Incomplete stock result");
    if (result.uv !== pin.uv) throw Error("Wrong uv version");
    if (stable && inputs.some(k => pin[k] !== result[k])) throw Error("Baseline differs from the reviewed manifest");
    const lock = stable ? undefined : saveLock(cwd, target, result.lockSha256);
    return { result, lock };
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

function saveLock(cwd: string, target: Target, expected: string) {
  const lockPath = join(cwd, "reference-candidate.lock");
  if (!existsSync(lockPath)) throw Error("Missing candidate lock");
  const bytes = readFileSync(lockPath);
  if (!bytes.length || new Bun.CryptoHasher("sha256").update(bytes).digest("hex") !== expected) {
    throw Error("Candidate lock does not match the reported digest");
  }
  mkdirSync(join(output, lockDir), { recursive: true });
  const path = `${lockDir}/${target.ref}-${target.commit}.lock`;
  writeFileSync(join(output, path), bytes, { flag: "wx" });
  return path;
}

try {
  manifest = JSON.parse(readFileSync(join(import.meta.dir, "manifest.json"), "utf8"));
  if (!/^\d{4}\.\d+\.\d+$/.test(manifest.core) || !/^[0-9a-f]{40}$/.test(manifest.commit) ||
      inputs.some(key => typeof manifest[key] !== "string" || !manifest[key])) {
    throw Error("Invalid stable manifest");
  }
  const stable: Target = { track: "stable", ref: manifest.core, commit: manifest.commit };
  const { result: baseline } = await run(stable, manifest);
  record({ ...stable, result: baseline });
  for (const target of discover(stable)) {
    try {
      const { result, lock } = await run(target, manifest);
      const changed = fields.filter(k => !isDeepStrictEqual(result[k], baseline[k]));
      record({ ...target, result, lock, changed });
    } catch (error) {
      record({ ...target, ...failure(error) });
    }
  }
} catch (error) {
  record({ track: checks.length ? "next" : "stable",
    ref: checks.length ? "discovery" : "baseline", commit: "", ...failure(error) });
}
