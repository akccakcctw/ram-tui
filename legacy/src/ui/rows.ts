// 把 snapshot 攤平成畫面上一列一列（依目前的展開狀態）。純函式。

import { config } from '../config';
import { basename, fmtAgeShort, shortPath } from '../format';
import { CLAUDE_GROUP } from '../model';
import type { ClaudeSession, Group, Proc, Reclaimable, Snapshot } from '../types';

export type Row =
  | { id: string; kind: 'spacer' }
  | { id: string; kind: 'group'; depth: 0; group: Group; expanded: boolean }
  | { id: string; kind: 'session'; depth: 1; session: ClaudeSession; expanded: boolean }
  | { id: string; kind: 'proc'; depth: 1 | 2; proc: Proc }
  | { id: string; kind: 'reclaim'; depth: 0; item: Reclaimable }
  /** 超過上限沒列出的行程，收成一列。owner 是它所屬的分組或 session，lastPid 是全部列出時的最後一個 */
  | { id: string; kind: 'more'; depth: 1 | 2; owner: string; count: number; mem: number; lastPid: number };

/** 每個分組或 session 多列出了幾批（第一批不算）。沒有記錄就是 0 */
export type Pages = ReadonlyMap<string, number>;

/** 列出 (1＋多列的批數) × config.maxProcsPerGroup 個，其餘收成一列「… 另外 N 個」 */
function pushProcs(rows: Row[], procs: Proc[], depth: 1 | 2, ownerId: string, pages: Pages) {
  const shown = procs.slice(0, config.maxProcsPerGroup * (1 + (pages.get(ownerId) ?? 0)));
  for (const proc of shown) rows.push({ id: `proc:${proc.pid}`, kind: 'proc', depth, proc });
  const rest = procs.slice(shown.length);
  if (rest.length)
    rows.push({ id: `more:${ownerId}`, kind: 'more', depth, owner: ownerId, count: rest.length, mem: rest.reduce((n, p) => n + p.mem, 0), lastPid: rest.at(-1)!.pid });
}

export function buildRows(snap: Snapshot, expanded: Set<string>, pages: Pages = new Map()): Row[] {
  // 可以釋放的放最上面，跟分組之間隔一行空白；版面自己說明分段，不加標題。
  const rows: Row[] = snap.reclaimable.map((item) => ({ id: `reclaim:${item.id}`, kind: 'reclaim', depth: 0, item }));
  if (rows.length) rows.push({ id: 'spacer', kind: 'spacer' });
  for (const group of snap.groups) {
    const id = `group:${group.name}`;
    const open = expanded.has(id);
    rows.push({ id, kind: 'group', depth: 0, group, expanded: open });
    if (!open) continue;
    if (group.name === CLAUDE_GROUP && group.sessions) {
      for (const session of group.sessions) {
        const sid = `session:${session.rootPid}`;
        const sOpen = expanded.has(sid);
        rows.push({ id: sid, kind: 'session', depth: 1, session, expanded: sOpen });
        if (!sOpen) continue;
        const procs = session.pids.map((pid) => snap.procs.get(pid)!).sort((a, b) => b.mem - a.mem);
        pushProcs(rows, procs, 2, sid, pages);
      }
    } else {
      pushProcs(rows, group.procs, 1, id, pages);
    }
  }
  return rows;
}

export function selectable(row: Row): boolean {
  return row.kind !== 'spacer';
}

/** 一列的三欄：名稱、用量、補充說明 */
/** dim／warn：session 狀態用顏色說，不寫成字（閒置淡色、等回覆黃色、執行中正常色） */
export type Tone = 'dim' | 'warn' | undefined;

export function describe(row: Exclude<Row, { kind: 'spacer' }>): { name: string; mem: number; extra: string; tone?: Tone } {
  switch (row.kind) {
    case 'group':
      return {
        name: `${row.expanded ? '▾' : '▸'} ${row.group.name}`,
        mem: row.group.mem,
        extra: '', // 佔比由長條表達
      };
    case 'session': {
      const s = row.session;
      return {
        name: `  ${row.expanded ? '▾' : '▸'} ${s.background ? '背景' : s.tty} ${s.title ?? basename(s.cwd)}`,
        mem: s.mem,
        extra: fmtAgeShort(s.etimeSec),
        tone: s.status === 'busy' ? undefined : s.status === 'waiting' ? 'warn' : 'dim',
      };
    }
    case 'proc':
      return {
        name: `${'  '.repeat(row.depth)}  ${basename(row.proc.comm)}`,
        mem: row.proc.mem,
        extra: `${fmtAgeShort(row.proc.etimeSec)}  ${row.proc.pid}  ${shortPath(row.proc.args || row.proc.comm)}`,
      };
    case 'more':
      return {
        name: `${'  '.repeat(row.depth)}  … 另外 ${row.count} 個`,
        mem: row.mem,
        extra: '',
        tone: 'dim',
      };
    case 'reclaim':
      return {
        name: `${row.item.advisory ? '?' : '●'} ${row.item.title}`,
        mem: row.item.mem,
        extra: row.item.reason,
      };
  }
}
