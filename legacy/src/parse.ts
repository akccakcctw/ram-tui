// 把 top／ps／sysctl 的文字輸出變成資料。全部是純函式，測試直接餵實際擷取的輸出。

import type { Proc, SessionMeta } from './types';

const UNIT_TO_MB: Record<string, number> = {
  B: 1 / (1024 * 1024),
  K: 1 / 1024,
  M: 1,
  G: 1024,
  T: 1024 * 1024,
};

/** "645M"、"8754K"、"1.5G"、"512B"、"123M+" → MB。認不得就回 undefined。 */
export function parseMem(text: string): number | undefined {
  const m = /^([\d.]+)([BKMGT])?[+-]?$/.exec(text.trim());
  if (!m) return undefined;
  const value = Number.parseFloat(m[1]!);
  if (Number.isNaN(value)) return undefined;
  return value * UNIT_TO_MB[m[2] ?? 'B']!;
}

export interface TopResult {
  /** pid → MB */
  mem: Map<number, number>;
  /** PhysMem 那一行冒號後面的文字 */
  physMem?: string;
}

export function parseTop(text: string): TopResult {
  const mem = new Map<number, number>();
  let physMem: string | undefined;
  for (const line of text.split('\n')) {
    if (line.startsWith('PhysMem:')) {
      physMem = line.slice('PhysMem:'.length).trim();
      continue;
    }
    const m = /^\s*(\d+)\s+(\S+)/.exec(line);
    if (!m) continue;
    const value = parseMem(m[2]!);
    if (value === undefined) continue;
    mem.set(Number(m[1]), value);
  }
  return { mem, physMem };
}

/** ps 的 etime：[[dd-]hh:]mm:ss → 秒 */
export function parseEtime(text: string): number {
  const m = /^(?:(\d+)-)?(?:(\d+):)?(\d+):(\d+)$/.exec(text.trim());
  if (!m) return 0;
  const [, d, h, min, s] = m;
  return Number(d ?? 0) * 86400 + Number(h ?? 0) * 3600 + Number(min) * 60 + Number(s);
}

export type PsRow = Omit<Proc, 'mem' | 'args'>;

/** `ps -axww -o pid=,ppid=,uid=,etime=,tty=,comm=` */
export function parsePsComm(text: string): PsRow[] {
  const rows: PsRow[] = [];
  for (const line of text.split('\n')) {
    const m = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\S+)\s+(\S+)\s+(.*?)\s*$/.exec(line);
    if (!m) continue;
    rows.push({
      pid: Number(m[1]),
      ppid: Number(m[2]),
      uid: Number(m[3]),
      etimeSec: parseEtime(m[4]!),
      tty: m[5]!,
      comm: m[6]!,
    });
  }
  return rows;
}

/** `ps -axww -o pid=,args=` */
export function parsePsArgs(text: string): Map<number, string> {
  const args = new Map<number, string>();
  for (const line of text.split('\n')) {
    const m = /^\s*(\d+)\s+(.*?)\s*$/.exec(line);
    if (m) args.set(Number(m[1]), m[2]!);
  }
  return args;
}

/** `sysctl vm.swapusage` → "10.3 / 11.0 GB"（已用 / 總量） */
export function parseSwap(text: string): string | undefined {
  const total = /total = ([\d.]+)M/.exec(text);
  const used = /used = ([\d.]+)M/.exec(text);
  if (!total || !used) return undefined;
  const gb = (mb: string) => (Number(mb) / 1024).toFixed(1);
  return `${gb(used[1]!)} / ${gb(total[1]!)} GB`;
}

/** 讀不懂就回 undefined，不丟例外 */
export function parseSessionMeta(text: string): SessionMeta | undefined {
  try {
    const o = JSON.parse(text) as Record<string, unknown>;
    if (typeof o.pid !== 'number') return undefined;
    return {
      pid: o.pid,
      sessionId: typeof o.sessionId === 'string' ? o.sessionId : undefined,
      cwd: typeof o.cwd === 'string' ? o.cwd : undefined,
      status: typeof o.status === 'string' ? o.status : undefined,
      updatedAt: typeof o.updatedAt === 'number' ? o.updatedAt : undefined,
      name: typeof o.name === 'string' ? o.name : undefined,
    };
  } catch {
    return undefined;
  }
}

/** `launchctl list` 的第一欄：launchd 以使用者身分常駐的服務（LaunchAgent）現在的 pid。沒在跑的是 `-`。 */
export function parseLaunchctlList(text: string): Set<number> {
  const pids = new Set<number>();
  for (const line of text.split('\n')) {
    const pid = Number(line.split('\t')[0]);
    if (Number.isInteger(pid) && pid > 1) pids.add(pid);
  }
  return pids;
}
