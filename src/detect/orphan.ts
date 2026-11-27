import type { Config } from '../config';
import { basename, fmtAgeShort, shortPath, truncate } from '../format';
import { descendants } from '../tree';
import type { Proc, Reclaimable } from '../types';

/**
 * 上層行程已經不在（ppid = 1）的 node／python／瀏覽器行程。
 * 多半是某個 session 起的腳本，session 結束了它還在跑。
 * Claude session 本身（背景 session 的 pty host 也是 ppid = 1）不算；
 * launchd 管的 LaunchAgent（ppid 也是 1，例如用 `pnpm start` 常駐的服務）也不算。
 */
export function detectOrphans(
  procs: Map<number, Proc>,
  children: Map<number, number[]>,
  claudeRootOf: (pid: number) => number | undefined,
  uid: number,
  config: Config,
  launchdPids: Set<number> = new Set(),
): Reclaimable[] {
  const out: Reclaimable[] = [];
  for (const p of procs.values()) {
    if (p.ppid !== 1 || p.uid !== uid) continue;
    if (claudeRootOf(p.pid) !== undefined) continue;
    if (launchdPids.has(p.pid)) continue;
    if (!config.orphanMatch.some((re) => re.test(p.comm))) continue;
    if (config.orphanIgnore.some((re) => re.test(p.args))) continue;
    const pids = [p.pid, ...descendants(p.pid, children)];
    const mem = pids.reduce((a, pid) => a + (procs.get(pid)?.mem ?? 0), 0);
    if (mem < config.orphanMinMb) continue;
    out.push({
      id: `orphan:${p.pid}`,
      kind: 'orphan',
      title: truncate(commandLabel(p), 70),
      reason: `孤兒 ${fmtAgeShort(p.etimeSec)}`,
      mem,
      pids,
      action: 'kill',
    });
  }
  return out;
}

/** `/很長/的/路徑/node /a/b/bench.cjs run05` → `node bench.cjs run05`：執行檔與腳本都只留檔名 */
function commandLabel(p: Proc): string {
  const exe = basename(p.comm);
  const rest = p.args.startsWith(p.comm) ? p.args.slice(p.comm.length) : p.args.split(/\s+/).slice(1).join(' ');
  const shown = rest.trim().split(/\s+/).map((a) => (a.includes('/') && !a.startsWith('-') ? basename(a) : a));
  return shortPath([exe, ...shown].join(' ').trim());
}
