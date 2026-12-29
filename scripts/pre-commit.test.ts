import { expect, test } from "bun:test";
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

// Use real Git commits, including the temporary index used by `git commit -- path`.
function fixture(run: (repo: ReturnType<typeof repository>) => void) {
  const cwd = mkdtempSync(join(tmpdir(), "staged lint "));
  try {
    run(repository(cwd));
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

function repository(cwd: string) {
  const env = { ...process.env, CARGO_NET_OFFLINE: "true", PIP_NO_INDEX: "1" };
  const git = (...args: string[]) => execFileSync("git", args, { cwd, env, encoding: "utf8" });
  const write = (path: string, content: string) => writeFileSync(join(cwd, path), content);
  const commit = (...args: string[]) => {
    const result = spawnSync("git", ["commit", "-qm", "fixture", ...args], { cwd, env, encoding: "utf8" });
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
  write(".gitignore", ".venv/\ntarget/\nCargo.lock\n");
  symlinkSync(resolve(".venv"), join(cwd, ".venv"));
  rmSync(join(cwd, "scripts/score.py"));
  write("scripts/lint-baseline.txt", "");
  mkdirSync(join(cwd, "src"));
  write("Cargo.toml", '[package]\nname = "example"\nversion = "0.1.0"\nedition = "2021"\n');
  write("src/lib.rs", "pub fn example() {}\n");
  write("README.md", "# Example\n");
  write("example.py", "x = 1\n");
  git("add", ".");
  return { git, write, commit, cwd };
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

test("a path-only documentation commit ignores other changes and skips Rust compilation", () => fixture(({ git, write, commit }) => {
  const initial = commit();
  expect(initial.status, initial.log).toBe(0);
  write("example.py", "x = missing\n");
  git("add", "example.py");
  write("src/lib.rs", "broken\n");
  write("README.md", "# Updated\n");
  const docs = commit("--", "README.md");
  expect(docs.status, docs.log).toBe(0);
  expect(docs.log).not.toContain("cargo clippy");
  expect(git("show", "HEAD:example.py")).toBe("x = 1\n");
  expect(git("show", ":example.py")).toBe("x = missing\n");
  const bad = commit();
  expect(bad.status, bad.log).toBe(1);
  expect(bad.log).toContain("F821");
}), 30000);

test("missing lint tools block commits with setup instructions", () => fixture(({ cwd, commit }) => {
  rmSync(join(cwd, ".venv"));
  const result = commit();
  expect(result.status, result.log).toBe(1);
  expect(result.log).toContain("make setup");
  expect(result.log).not.toContain("pip install");
}), 30000);
