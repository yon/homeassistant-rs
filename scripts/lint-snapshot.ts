import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

// checkout-index runs smudge filters, even from unstaged .gitattributes. Ask
// for raw blobs by object ID instead. Never pass filenames through a line protocol.
function git(args: string[], stdin?: string): Buffer {
  const result = Bun.spawnSync(["git", ...args], {
    stdin: stdin ? Buffer.from(stdin) : "ignore", stderr: "inherit",
  });
  if (result.exitCode !== 0) throw new Error(`git ${args[0]} failed`);
  return result.stdout;
}

const root = process.argv[2];
const index = new TextDecoder("utf-8", { fatal: true }).decode(git(["ls-files", "--stage", "-z"]));
const files = index.split("\0").filter(Boolean).flatMap(entry => {
  const match = /^(\d+) ([0-9a-f]+) 0\t(.+)$/s.exec(entry);
  if (!match) throw new Error("Cannot lint an unresolved index");
  const [, mode, oid, path] = match;
  // As in project lint, read regular files only. Do not follow symlinks or gitlinks.
  if (mode === "120000" || mode === "160000") return [];
  if (mode !== "100644" && mode !== "100755") throw new Error(`Unexpected mode: ${mode}`);
  return [{ oid, path, mode }];
});

// One batch avoids starting Git once per file. Each response is a header,
// exactly the indicated number of bytes (possibly binary), then a newline.
const blobs = git(["cat-file", "--batch"], files.map(file => file.oid + "\n").join(""));
let offset = 0;
for (const { oid, path, mode } of files) {
  const end = blobs.indexOf(10, offset);
  const [id, kind, size] = blobs.toString("ascii", offset, end).split(" ");
  const start = end + 1;
  offset = start + Number(size);
  if (end < 0 || id !== oid || kind !== "blob" || blobs[offset] !== 10) {
    throw new Error(`Invalid or missing staged blob for ${path}`);
  }
  const dest = join(root, path);
  mkdirSync(dirname(dest), { recursive: true });
  writeFileSync(dest, blobs.subarray(start, offset), { flag: "wx", mode: mode === "100755" ? 0o755 : 0o644 });
  offset++;
}
