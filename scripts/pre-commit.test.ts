import { expect, test } from "bun:test";
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

// Use real Git commits, including the temporary index used by `git commit -- path`.
function fixture(run: (repo: ReturnType<typeof repository>) => void) {
  const cwd = mkdtempSync(join(tmpdir(), "staged-lint-"));
  try {
    run(repository(cwd));
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

function repository(cwd: string) {
  const guard = join(cwd, "guard");
  const bin = join(cwd, ".venv/bin");
  mkdirSync(guard);
  mkdirSync(bin, { recursive: true });
  const env = {
    ...process.env, CARGO_NET_OFFLINE: "true", PIP_NO_INDEX: "1",
    PATH: guard + ":" + process.env.PATH, REAL_PYTHON: resolve(".venv/bin/python"),
    ATTEMPT: join(guard, "unexpected"),
  };
  const reject = 'echo "$0 $*" >> "$ATTEMPT"; exit 1';
  const shim = (path: string, command: string) => writeFileSync(path, "#!/bin/sh\n" + command + "\n", { mode: 0o755 });
  for (const name of readdirSync(".venv/bin")) {
    if (/^pip|^python/.test(name)) continue;
    symlinkSync(resolve(".venv/bin", name), join(bin, name));
  }
  for (const dir of [bin, guard]) {
    shim(join(dir, "pip"), reject);
    for (const name of ["python", "python3", "python3.13"]) {
      shim(join(dir, name), 'case "$*" in *"-m pip"*|*"-m venv"*) ' + reject + ';; esac\nexec "$REAL_PYTHON" "$@"');
    }
  }
  const git = (...args: string[]) => execFileSync("git", args, { cwd, env, encoding: "utf8" });
  const write = (path: string, content: string) => writeFileSync(join(cwd, path), content);
  const commit = (...args: string[]) => {
    const result = spawnSync("git", ["commit", "-qm", "fixture", ...args], { cwd, env, encoding: "utf8" });
    if (existsSync(env.ATTEMPT)) throw new Error(readFileSync(env.ATTEMPT, "utf8"));
    return { status: result.status, log: result.stdout + result.stderr };
  };
  git("init", "-q");
  git("config", "user.name", "Hook test");
  git("config", "user.email", "hook@example.invalid");
  git("config", "commit.gpgsign", "false");
  git("config", "core.hooksPath", ".githooks");
  for (const path of [".githooks", "scripts", "Makefile", "rust-toolchain.toml", ".github/workflows/ci.yml"]) {
    cpSync(path, join(cwd, path), { recursive: true });
  }
  write(".gitignore", "guard/\n.venv/\ntarget/\nCargo.lock\n");
  write(".venv/.stamp", "");
  rmSync(join(cwd, "scripts/score.py"));
  write("scripts/lint-baseline.txt", "");
  mkdirSync(join(cwd, "src"));
  write("Cargo.toml", '[package]\nname = "example"\nversion = "0.1.0"\nedition = "2021"\n');
  write("src/lib.rs", "pub fn example() {}\n");
  write("README.md", "# Example\n");
  write("example.py", "x = 1\n");
  git("add", ".");
  return { git, write, commit, cwd, allowCargo: () => rmSync(join(guard, "cargo")), forbidCargo: () => shim(join(guard, "cargo"), reject) };
}

test("an unstaged fix cannot hide a staged error or change either copy", () => fixture(({ git, write, commit, cwd }) => {
  write("example.py", "x = missing\n");
  git("add", "example.py");
  write("example.py", "x = 2\n");
  const result = commit();
  expect(result.status, result.log).toBe(1);
  expect(result.log).toContain("F821");
  expect(git("show", ":example.py")).toBe("x = missing\n");
  expect(readFileSync(join(cwd, "example.py"), "utf8")).toBe("x = 2\n");
}), 30000);

test("a path-only documentation commit ignores other changes and skips Rust compilation", () => fixture(({ git, write, commit, forbidCargo, allowCargo }) => {
  const initial = commit();
  expect(initial.status, initial.log).toBe(0);
  write("example.py", "x = missing\n");
  git("add", "example.py");
  write("src/lib.rs", "broken\n");
  write("README.md", "# Updated\n");
  forbidCargo();
  const docs = commit("--", "README.md");
  expect(docs.status, docs.log).toBe(0);
  expect(git("show", "HEAD:example.py")).toBe("x = 1\n");
  expect(git("show", ":example.py")).toBe("x = missing\n");
  allowCargo();
  const bad = commit();
  expect(bad.status, bad.log).toBe(1);
  expect(bad.log).toContain("F821");
}), 30000);

test("missing lint tools block commits with setup instructions", () => fixture(({ cwd, commit }) => {
  rmSync(join(cwd, ".venv"), { recursive: true });
  const result = commit();
  expect(result.status, result.log).toBe(1);
  expect(result.log).toContain("make setup");
}), 30000);
