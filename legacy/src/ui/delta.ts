// 跟這次開啟時第一次量到的值相比，每一列變了多少。純函式。

import { fmtMem } from '../format';
import type { Snapshot } from '../types';

/** 列 id → MB。id 跟 rows.ts 用的一樣，所以展開、游標、變化量對得上同一列。 */
export function baselineOf(snap: Snapshot): Map<string, number> {
  const out = new Map<string, number>();
  for (const g of snap.groups) {
    out.set(`group:${g.name}`, g.mem);
    for (const s of g.sessions ?? []) out.set(`session:${s.rootPid}`, s.mem);
  }
  for (const r of snap.reclaimable) out.set(`reclaim:${r.id}`, r.mem);
  return out;
}

/** "↑ 280 MB"、"↓ 1.20 GB"、"新"；變化小於門檻回空字串 */
export function deltaLabel(id: string, mem: number, baseline: Map<string, number>, minMb: number): string {
  const before = baseline.get(id);
  if (before === undefined) return '新';
  const delta = mem - before;
  if (Math.abs(delta) < minMb) return '';
  return `${delta > 0 ? '↑' : '↓'} ${fmtMem(Math.abs(delta))}`;
}
