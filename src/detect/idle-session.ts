import type { Config } from '../config';
import { basename, fmtAgeShort } from '../format';
import type { ClaudeSession, Reclaimable } from '../types';

/** 閒置超過門檻天數的 Claude session。正在跑（busy）的不算；讀不到 updatedAt 的不判定。 */
export function detectIdleSessions(sessions: ClaudeSession[], now: number, config: Config): Reclaimable[] {
  const threshold = config.idleSessionDays * 86400_000;
  return sessions.flatMap((s) => {
    const updatedAt = s.meta?.updatedAt;
    if (updatedAt === undefined || s.status === 'busy') return [];
    const idleMs = now - updatedAt;
    if (idleMs < threshold) return [];
    const where = s.background ? '背景' : s.tty;
    return [{
      id: `idle-session:${s.rootPid}`,
      kind: 'idle-session',
      title: `${where} ${s.title ?? basename(s.cwd)}`,
      reason: `閒置 ${fmtAgeShort(idleMs / 1000)}`,
      mem: s.mem,
      pids: s.pids,
      action: 'kill',
      session: s,
    } satisfies Reclaimable];
  });
}
