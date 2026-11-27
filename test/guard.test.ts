import { describe, expect, it } from 'vitest';
import { planKill } from '../src/guard';
import { CLAUDE, ME, snapFrom } from './helpers';

// 1 ─ 50 shell ─ 60 claude（外面那個 session）─ 70 ram-tui ─ 71 top
//   └ 100 claude（別的 session）─ 101 node ─ 102 chrome
//   └ 200 root 的行程
const snap = snapFrom([
  { pid: 50, ppid: 1, comm: '/bin/zsh', mem: '5M' },
  { pid: 60, ppid: 50, comm: CLAUDE, mem: '300M' },
  { pid: 70, ppid: 60, comm: 'node', mem: '60M' },
  { pid: 71, ppid: 70, comm: '/usr/bin/top', mem: '5M' },
  { pid: 100, ppid: 1, comm: CLAUDE, mem: '300M' },
  { pid: 101, ppid: 100, comm: 'node', mem: '80M' },
  { pid: 102, ppid: 101, comm: 'chrome', mem: '200M' },
  { pid: 200, ppid: 1, comm: '/usr/sbin/systemstats', mem: '10M', uid: 0 },
]);
const plan = (pids: number[]) => planKill(pids, snap.procs, snap.children, { uid: ME, selfPid: 70 });

describe('planKill', () => {
  it('帶上整棵子孫，由大到小', () => {
    const p = plan([100]);
    expect(p.targets.map((t) => t.pid)).toEqual([100, 102, 101]);
    expect(p.mem).toBe(580);
    expect(p.skipped).toEqual([]);
  });

  it('不碰別的使用者的行程', () => {
    const p = plan([200]);
    expect(p.targets).toEqual([]);
    expect(p.skipped).toEqual([{ pid: 200, reason: '不是你的行程' }]);
  });

  it('不碰 ram-tui 自己、它的上層、它自己起的子行程', () => {
    const p = plan([50, 60, 70, 71]);
    expect(p.targets).toEqual([]);
    expect(p.skipped.map((s) => s.reason)).toEqual(Array(4).fill('ram-tui 自己或它的上層'));
  });

  it('混在一起時只留下能碰的', () => {
    const p = plan([60, 100, 200]);
    expect(p.targets.map((t) => t.pid).sort()).toEqual([100, 101, 102]);
  });

  it('已經不在的 pid 不送', () => {
    expect(plan([12345]).skipped).toEqual([{ pid: 12345, reason: '已不在' }]);
  });
});
