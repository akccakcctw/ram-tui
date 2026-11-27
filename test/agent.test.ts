// 給 agent 用的非互動介面：JSON 輸出、--yes／--force 才送、結束碼。
import { describe, expect, it, vi } from 'vitest';
import { runAgent } from '../src/agent';
import type { Deps } from '../src/ui/App';
import { CHROME, CLAUDE, DAY, meta, ME, NOW, snapFrom } from './helpers';

const snapshot = () =>
  snapFrom(
    [
      { pid: 100, ppid: 1, comm: CLAUDE, mem: '1.5G', tty: 'ttys001' },
      { pid: 101, ppid: 100, comm: 'node', mem: '600M' },
      { pid: 10, ppid: 1, comm: CHROME, mem: '500M' },
      { pid: 11, ppid: 10, comm: CHROME, mem: '100M' },
      { pid: 30, ppid: 1, comm: '/opt/homebrew/bin/node', mem: '200M' },
      { pid: 40, ppid: 1, comm: '/bin/zsh', mem: '5M', uid: 0 },
    ],
    { sessions: [meta(100, { updatedAt: NOW - 5 * DAY })] },
  );

async function run(argv: string[], over: Partial<Deps> = {}) {
  const deps: Deps = {
    collect: vi.fn(async () => snapshot()),
    terminate: vi.fn(async () => []),
    colimaStop: vi.fn(async () => 'done'),
    readTranscript: vi.fn(async () => [{ role: '你' as const, at: '2026-11-02 06:15', text: 'hi' }]),
    uid: ME,
    selfPid: 9999,
    ...over,
  };
  let stdout = '';
  let stderr = '';
  const code = await runAgent(argv, deps, { stdout: (s) => (stdout += s), stderr: (s) => (stderr += s) });
  return { code, stdout, stderr, deps, json: () => JSON.parse(stdout) };
}

describe('agent 介面', () => {
  it('--help 印出指令與結束碼', async () => {
    const r = await run(['--help']);
    expect(r.code).toBe(0);
    expect(r.stdout).toContain('ram-tui snapshot');
    expect(r.stdout).toContain('結束碼');
  });

  it('snapshot 印 JSON：可釋放清單帶 id，Claude 分組帶 session', async () => {
    const r = await run(['snapshot']);
    expect(r.code).toBe(0);
    const s = r.json();
    expect(s.reclaimable.map((x: { id: string }) => x.id)).toEqual(['idle-session:100', 'orphan:30']);
    const claude = s.groups.find((g: { name: string }) => g.name === 'Claude Code');
    expect(claude.sessions[0]).toMatchObject({ rootPid: 100, pids: [100, 101], sessionId: 's-100' });
  });

  it('kill 不加 --yes 只印計畫，不送', async () => {
    const r = await run(['kill', '10']);
    expect(r.code).toBe(0);
    expect(r.json()).toMatchObject({ sent: false, memMb: 600 });
    expect(r.json().targets.map((t: { pid: number }) => t.pid)).toEqual([10, 11]);
    expect(r.deps.terminate).not.toHaveBeenCalled();
  });

  it('kill --yes 送出；目標可以是 reclaimable id', async () => {
    const r = await run(['kill', 'orphan:30', '--yes']);
    expect(r.code).toBe(0);
    expect(r.json()).toMatchObject({ sent: true, failed: [] });
    expect(r.deps.terminate).toHaveBeenCalledWith([expect.objectContaining({ pid: 30 })]);
  });

  it('超過門檻要 --force，否則結束碼 3 不送', async () => {
    const r = await run(['kill', '100', '--yes']);
    expect(r.code).toBe(3);
    expect(r.json().needsForce).toBe(true);
    expect(r.deps.terminate).not.toHaveBeenCalled();
    const forced = await run(['kill', '100', '--yes', '--force']);
    expect(forced.code).toBe(0);
    expect(forced.deps.terminate).toHaveBeenCalled();
  });

  it('別人的行程、自己的上層不送；全部被擋時結束碼 2', async () => {
    expect((await run(['kill', '40', '--yes'])).code).toBe(2);
    const self = await run(['kill', '30', '--yes'], { selfPid: 30 });
    expect(self.code).toBe(2);
    expect(self.json().skipped).toEqual([{ pid: 30, reason: 'ram-tui 自己或它的上層' }]);
    expect(self.deps.terminate).not.toHaveBeenCalled();
  });

  it('有行程沒送出去時結束碼 1', async () => {
    const r = await run(['kill', '30', '--yes'], { terminate: vi.fn(async () => [{ pid: 30, error: 'EPERM' }]) });
    expect(r.code).toBe(1);
    expect(r.json().failed).toEqual([{ pid: 30, error: 'EPERM' }]);
  });

  it('transcript 用 session 裡任一 pid 找到 session', async () => {
    const r = await run(['transcript', '101']);
    expect(r.code).toBe(0);
    expect(r.json()).toMatchObject({ session: { rootPid: 100 }, messages: [{ text: 'hi' }] });
  });

  it('colima-stop 沒有 --yes 不動作', async () => {
    const r = await run(['colima-stop']);
    expect(r.code).toBe(3);
    expect(r.deps.colimaStop).not.toHaveBeenCalled();
  });

  it('不認得的指令、找不到的 id：結束碼 2', async () => {
    expect((await run(['nope'])).code).toBe(2);
    expect((await run(['kill', 'orphan:999'])).code).toBe(2);
  });
});

describe('agent 介面：擋掉危險與拼錯的輸入', () => {
  it('pid 0、1 不接受，也不去量測', async () => {
    for (const pid of ['0', '1']) {
      const r = await run(['kill', pid, '--yes', '--force']);
      expect(r.code).toBe(2);
      expect(r.deps.collect).not.toHaveBeenCalled();
      expect(r.deps.terminate).not.toHaveBeenCalled();
    }
  });

  it('拼錯或不認得的參數回 2，不會變成只印計畫', async () => {
    for (const argv of [['kill', '30', '--yse'], ['kill', '30', '-y'], ['kill', '--yes=1', '30'], ['snapshot', '--bogus'], ['colima-stop', '--yes', '--force']]) {
      const r = await run(argv);
      expect(r.code).toBe(2);
      expect(r.deps.terminate).not.toHaveBeenCalled();
      expect(r.deps.colimaStop).not.toHaveBeenCalled();
    }
  });

  it('--force 沒有 --yes 只印計畫', async () => {
    const r = await run(['kill', '100', '--force']);
    expect(r.code).toBe(0);
    expect(r.deps.terminate).not.toHaveBeenCalled();
  });

  it('transcript 只收十進位 pid，多的參數回 2', async () => {
    expect((await run(['transcript', '1e2'])).code).toBe(2);
    expect((await run(['transcript', '0x64'])).code).toBe(2);
    expect((await run(['transcript', '101', '102'])).code).toBe(2);
    expect((await run(['snapshot', 'extra'])).code).toBe(2);
  });
});
