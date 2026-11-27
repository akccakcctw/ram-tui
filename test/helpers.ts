import { config } from '../src/config';
import { buildSnapshot, type RawInput } from '../src/model';
import type { SessionMeta } from '../src/types';

export const ME = 501;
export const NOW = Date.parse('2026-11-05T00:00:00Z');
export const DAY = 86400_000;

export interface P {
  pid: number;
  ppid: number;
  comm: string;
  mem?: string;
  uid?: number;
  etime?: string;
  tty?: string;
  args?: string;
}

/** 用幾個行程拼出 top／ps 的文字輸出，走跟真機一樣的解析路徑 */
export function rawFrom(procs: P[], extra: Partial<RawInput> = {}): RawInput {
  const top = [
    'PhysMem: 15G used (3000M wired, 5000M compressor), 100M unused.',
    '',
    'PID    MEM   COMMAND',
    ...procs.filter((p) => p.mem !== undefined).map((p) => `${p.pid}  ${p.mem}  ${p.comm.slice(0, 16)}`),
  ].join('\n');
  const psComm = procs
    .map((p) => `${p.pid} ${p.ppid} ${p.uid ?? ME} ${p.etime ?? '01:00'} ${p.tty ?? '??'} ${p.comm}`)
    .join('\n');
  const psArgs = procs.map((p) => `${p.pid} ${p.args ?? p.comm}`).join('\n');
  return {
    top,
    psComm,
    psArgs,
    swap: 'vm.swapusage: total = 8192.00M  used = 4096.00M  free = 4096.00M  (encrypted)',
    sessions: [],
    colima: { running: false },
    now: NOW,
    uid: ME,
    ...extra,
  };
}

export function snapFrom(procs: P[], extra: Partial<RawInput> = {}, cfg = config) {
  return buildSnapshot(rawFrom(procs, extra), cfg);
}

export function meta(pid: number, m: Partial<SessionMeta> = {}): SessionMeta {
  return { pid, sessionId: `s-${pid}`, cwd: '/Users/me/work', status: 'idle', updatedAt: NOW, ...m };
}

export const CLAUDE = '/Users/me/.local/share/claude/versions/2.1.314';
export const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
export const CHROME_HELPER =
  '/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/1/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)';
