import type { Config } from '../config';
import { fmtAgeShort } from '../format';
import type { ColimaInfo, Group, Reclaimable } from '../types';

/** colima 在跑，而 nginx 超過門檻時數沒被存取。量不到最後存取時間就不判定。 */
export function detectIdleColima(colima: ColimaInfo, vmGroup: Group | undefined, now: number, config: Config): Reclaimable[] {
  if (!colima.running || colima.lastAccessMs === undefined) return [];
  const idleMs = now - colima.lastAccessMs;
  if (idleMs < config.colimaIdleHours * 3600_000) return [];
  return [{
    id: 'colima',
    kind: 'colima',
    title: 'colima',
    reason: `nginx ${fmtAgeShort(idleMs / 1000)}未用`,
    mem: vmGroup?.mem ?? 0,
    pids: vmGroup?.pids ?? [],
    action: 'colima-stop',
  }];
}
