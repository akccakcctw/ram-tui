// 決定一次「結束」實際會送訊號給誰。所有 kill 都要先經過這裡。

import { descendants } from './tree';
import type { Proc } from './types';

export interface KillPlan {
  targets: Proc[];
  skipped: { pid: number; reason: string }[];
  mem: number;
}

/** selfPid 與它所有上層（ram-tui 自己、啟動它的 shell、外面那個 Claude session…） */
export function protectedPids(selfPid: number, procs: Map<number, Proc>): Set<number> {
  const out = new Set<number>();
  let cur: number | undefined = selfPid;
  while (cur !== undefined && cur > 0 && !out.has(cur)) {
    out.add(cur);
    cur = procs.get(cur)?.ppid;
  }
  return out;
}

/**
 * pids 加上它們的整棵子孫，再濾掉不能碰的：
 * 不是目前使用者的、ram-tui 自己與上層、pid ≤ 1、已經不在的。
 */
export function planKill(
  pids: number[],
  procs: Map<number, Proc>,
  children: Map<number, number[]>,
  opts: { uid: number; selfPid: number },
): KillPlan {
  const guard = protectedPids(opts.selfPid, procs);
  const all = new Set<number>();
  for (const pid of pids) {
    all.add(pid);
    for (const d of descendants(pid, children)) all.add(d);
  }
  // 自己的子孫（例如 ram-tui 起的 top）也不碰。
  for (const d of descendants(opts.selfPid, children)) guard.add(d);

  const targets: Proc[] = [];
  const skipped: KillPlan['skipped'] = [];
  for (const pid of all) {
    const p = procs.get(pid);
    if (!p || p.uid < 0) skipped.push({ pid, reason: '已不在' });
    else if (pid <= 1) skipped.push({ pid, reason: '系統行程' });
    else if (p.uid !== opts.uid) skipped.push({ pid, reason: '不是你的行程' });
    else if (guard.has(pid)) skipped.push({ pid, reason: 'ram-tui 自己或它的上層' });
    else targets.push(p);
  }
  targets.sort((a, b) => b.mem - a.mem);
  return { targets, skipped, mem: targets.reduce((a, p) => a + p.mem, 0) };
}

/** 超過任一個門檻（剛好等於不算）就要按大寫 Y */
export function needsStrongConfirm(plan: KillPlan, limits: { bigKillProcs: number; bigKillMb: number }): boolean {
  return plan.targets.length > limits.bigKillProcs || plan.mem > limits.bigKillMb;
}
