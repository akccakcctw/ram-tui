import type { Config } from '../config';
import type { ClaudeSession, Reclaimable, Snapshot } from '../types';
import { detectIdleColima } from './colima';
import { detectIdleSessions } from './idle-session';
import { detectOrphans } from './orphan';
import { detectWhisper } from './whisper';

/** 新的偵測規則：在 detect/ 底下加一個檔案，然後加進這裡。 */
export function detectReclaimable(
  snap: Snapshot,
  sessions: ClaudeSession[],
  claudeRootOf: (pid: number) => number | undefined,
  config: Config,
  uid: number,
  launchdPids: Set<number> = new Set(),
): Reclaimable[] {
  const vmGroup = snap.groups.find((g) => g.name === 'Docker VM');
  const found = [
    ...detectIdleSessions(sessions, snap.at, config),
    ...detectOrphans(snap.procs, snap.children, claudeRootOf, uid, config, launchdPids),
    ...detectIdleColima(snap.colima, vmGroup, snap.at, config),
    ...detectWhisper(snap.procs, snap.children),
  ];
  return found.sort((a, b) => Number(a.advisory ?? false) - Number(b.advisory ?? false) || b.mem - a.mem);
}
