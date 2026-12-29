// The first two slots are reserved even if the remaining backlog never fits.
// After the baseline and those slots, at least ten full 10-minute checks fit
// in 155 minutes. Move the starting position by that many each UTC day.
export function schedule<T>(oldestFirst: readonly T[], dev: T, now: number): T[] {
  const older = [...oldestFirst];
  const newest = older.pop();
  if (newest === undefined) return [dev];
  const day = Math.floor(now / 86_400_000);
  const start = older.length ? (day * 10) % older.length : 0;
  return [dev, newest, ...older.slice(start), ...older.slice(0, start)];
}
