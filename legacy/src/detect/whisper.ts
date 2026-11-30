import { basename, truncate } from '../format';
import { descendants } from '../tree';
import type { Proc, Reclaimable } from '../types';

/** whisper-server 在跑時列出來提醒。工具不知道你有沒有在開會，所以不判定可釋放。 */
export function detectWhisper(procs: Map<number, Proc>, children: Map<number, number[]>): Reclaimable[] {
  const out: Reclaimable[] = [];
  for (const p of procs.values()) {
    if (basename(p.comm) !== 'whisper-server') continue;
    const parent = procs.get(p.ppid);
    const launcher = parent ? truncate(launcherName(parent), 50) : '未知';
    const pids = [p.pid, ...descendants(p.pid, children)];
    out.push({
      id: `whisper:${p.pid}`,
      kind: 'whisper',
      title: `whisper-server（${launcher}）`,
      reason: '開會中？',
      mem: pids.reduce((a, pid) => a + (procs.get(pid)?.mem ?? 0), 0),
      pids,
      action: 'kill',
      advisory: true,
    });
  }
  return out;
}

/** `node /path/bridge.mjs …` → bridge.mjs；沒有參數就用執行檔名 */
function launcherName(p: Proc): string {
  const script = p.args.split(/\s+/).slice(1).find((a) => /\.(m?js|cjs|ts|py)$/.test(a));
  return script ? basename(script) : basename(p.comm);
}
