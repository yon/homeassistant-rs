import { expect, test } from "bun:test";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

// Reduced from config_entries_wrapper.py so fixing that file won't retire this regression.
const original = `async def _update_entity_state(entity):
    if entity:
        if entity.enabled:
            try:
                val = entity.native_value
                state = str(val) if val is not None else 'unknown'
            except:
                state = 'unknown'
            return state
`;
const allowance = "wrapper.py E722 3e13f4fbc88997e0";

function lint(source: string) {
  mkdirSync("target", { recursive: true });
  const cwd = mkdtempSync("target/lint-test-");
  try {
    execFileSync("git", ["init", "-q"], { cwd });
    mkdirSync(`${cwd}/scripts`);
    mkdirSync(`${cwd}/.github/workflows`, { recursive: true });
    writeFileSync(`${cwd}/wrapper.py`, source);
    writeFileSync(`${cwd}/scripts/lint-baseline.txt`, allowance);
    copyFileSync("scripts/lint-alpha.py", `${cwd}/scripts/lint-alpha.py`);
    copyFileSync(".github/workflows/ci.yml", `${cwd}/.github/workflows/ci.yml`);
    writeFileSync(`${cwd}/README.md`, "# Test\n");
    writeFileSync(`${cwd}/test.sh`, "#!/bin/sh\nexit 0\n");
    return spawnSync(process.execPath, [resolve("scripts/lint-project.ts"), resolve(".venv/bin")],
      { cwd, encoding: "utf8" });
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

test("unrelated blank lines preserve historical allowances", () => {
  const result = lint(`\n\n${original}`);
  expect(result.status, result.stderr).toBe(0);
});

test("fixing a bare handler cannot excuse the same fallback in another function", () => {
  const fixed = original.replace("except:", "except AttributeError:");
  const result = lint(fixed + "\n" + original.replace("_update_entity_state", "read_other"));
  expect(result.status).toBe(1);
  expect(result.stderr).toContain("wrapper.py:17:13: E722");
  expect(result.stderr).toContain(allowance);
});

test("a different operation in the same function needs its own allowance", () => {
  const result = lint(original.replace("entity.native_value", "entity.other_value"));
  expect(result.status).toBe(1);
  expect(result.stderr).toContain("wrapper.py:7:13: E722");
  expect(result.stderr).toContain(allowance);
});
