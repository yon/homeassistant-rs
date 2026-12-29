import { join } from 'node:path';

export class ProbeFailure extends Error {
  constructor(reason: string, readonly diagnostic: string) { super(reason); }
}

export function buildImage(source = import.meta.dir) {
  const build = Bun.spawnSync(['docker', 'build', '--quiet', '--file', join(import.meta.dir, 'watch.Dockerfile'), source],
    { stderr: 'inherit', timeout: 600_000 });
  const image = build.stdout.toString().trim();
  if (build.exitCode !== 0 || build.signalCode || !/^sha256:[a-f0-9]{64}$/.test(image)) {
    throw Error('Could not build the isolated stock checker');
  }
  return image;
}

// No mounts, host environment, shared caches or repository credentials. The
// container receives only its own target. Treat its two output files as data.
export function probe(image: string, commit: string | undefined, timeout: number) {
  if (timeout <= 0) throw Error('Comparison budget exhausted');
  const name = `ha-reference-${crypto.randomUUID()}`;
  const child = Bun.spawnSync(['docker', 'run', '--rm', '--name', name, '--cap-drop=ALL',
    '--security-opt=no-new-privileges', '--pids-limit=256', image, ...(commit ? ['--candidate', commit] : [])],
    { timeout, killSignal: 'SIGKILL', maxBuffer: 4 * 1024 * 1024 });
  if (child.exitCode !== 0 || child.signalCode) {
    // Killing the Docker client does not necessarily stop the container.
    Bun.spawnSync(['docker', 'rm', '-f', name], { timeout: 15_000 });
    const diagnostic = child.stderr.toString().slice(-8192);
    const reason = child.signalCode ? 'Timed out' : /not found:|no tests ran|not collected/i.test(diagnostic) ? 'Missing case'
      : /FAILED .*::|AssertionError: assert/.test(diagnostic) ? 'Assertion failed'
      : /Failed: git /.test(diagnostic) ? 'Source unavailable'
      : /Failed: uv /.test(diagnostic) ? 'Environment setup failed' : 'Stock check failed';
    throw new ProbeFailure(reason, diagnostic);
  }
  const [json, lock, extra] = child.stdout.toString().split('\0');
  if (extra !== undefined || (commit ? !lock : lock !== undefined)) throw Error('Invalid stock output');
  const result = JSON.parse(json);
  if (commit && new Bun.CryptoHasher('sha256').update(lock).digest('hex') !== result.lockSha256) {
    throw Error('Candidate lock does not match the reported digest');
  }
  return { result, lock };
}
