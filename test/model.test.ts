import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { config } from '../src/config';
import { buildSnapshot, CLAUDE_GROUP, isClaudeCli, OTHER_GROUP } from '../src/model';
import { parseTop } from '../src/parse';
import { descendants } from '../src/tree';
import { CHROME, CHROME_HELPER, CLAUDE, meta, NOW, snapFrom } from './helpers';

const fixture = (name: string) => readFileSync(new URL(`./fixtures/${name}`, import.meta.url), 'utf8');

describe('實際擷取的 top／ps', () => {
  const top = fixture('top.txt');
  const snap = buildSnapshot(
    { top, psComm: fixture('ps-comm.txt'), psArgs: '', swap: fixture('swap.txt'), sessions: [], colima: { running: false }, now: NOW, uid: 501 },
    config,
  );

  it('合計是 top 的 footprint 加總，分組加起來等於合計', () => {
    const topSum = [...parseTop(top).mem.values()].reduce((a, b) => a + b, 0);
    expect(snap.total).toBeCloseTo(topSum, 3);
    expect(snap.groups.reduce((a, g) => a + g.mem, 0)).toBeCloseTo(snap.total, 3);
  });

  it('分得出 Chrome、Slack、Claude Code、其他，由大到小', () => {
    const names = snap.groups.map((g) => g.name);
    expect(names).toEqual(expect.arrayContaining(['Google Chrome', 'Slack', CLAUDE_GROUP, OTHER_GROUP]));
    const mems = snap.groups.map((g) => g.mem);
    expect(mems).toEqual([...mems].sort((a, b) => b - a));
  });

  it('每個 session 的根是 claude，而且它整棵子孫都算在它身上', () => {
    const sessions = snap.groups.find((g) => g.name === CLAUDE_GROUP)!.sessions!;
    expect(sessions.length).toBeGreaterThan(5);
    for (const s of sessions) {
      expect(isClaudeCli(snap.procs.get(s.rootPid)!.comm)).toBe(true);
      expect(new Set(s.pids)).toEqual(new Set([s.rootPid, ...descendants(s.rootPid, snap.children)]));
    }
  });
});

describe('分組', () => {
  it('Chrome 的 helper 歸 Google Chrome，Docker VM 與 whisper-server 自己一組', () => {
    const snap = snapFrom([
      { pid: 10, ppid: 1, comm: CHROME, mem: '500M' },
      { pid: 11, ppid: 10, comm: CHROME_HELPER, mem: '300M' },
      { pid: 20, ppid: 1, comm: '/System/Library/Frameworks/Virtualization.framework/Versions/A/XPCServices/com.apple.Virtualization.VirtualMachine.xpc/Contents/MacOS/com.apple.Virtualization.VirtualMachine', mem: '2G' },
      { pid: 21, ppid: 1, comm: '/opt/homebrew/bin/limactl', mem: '50M' },
      { pid: 30, ppid: 11, comm: '/Users/me/.local/bin/whisper-server', mem: '2G' },
    ]);
    const byName = Object.fromEntries(snap.groups.map((g) => [g.name, g.pids.sort()]));
    expect(byName['Google Chrome']).toEqual([10, 11]);
    expect(byName['Docker VM']).toEqual([20, 21]);
    expect(byName['whisper-server']).toEqual([30]);
  });

  it('小於 100 MB 的分組併進「其他」，Claude Code 再小也不併', () => {
    const snap = snapFrom([
      { pid: 10, ppid: 1, comm: '/Applications/Tiny.app/Contents/MacOS/Tiny', mem: '30M' },
      { pid: 11, ppid: 1, comm: '/Applications/Big.app/Contents/MacOS/Big', mem: '200M' },
      { pid: 12, ppid: 1, comm: CLAUDE, mem: '20M' },
    ]);
    const names = snap.groups.map((g) => g.name);
    expect(names).toEqual(expect.arrayContaining(['Big', OTHER_GROUP, CLAUDE_GROUP]));
    expect(names).not.toContain('Tiny');
    expect(snap.groups.find((g) => g.name === OTHER_GROUP)!.pids).toEqual([10]);
  });

  it('MCP 與 MCP 開的瀏覽器算在 Claude session 裡，不算 Chrome', () => {
    const snap = snapFrom([
      { pid: 100, ppid: 50, comm: CLAUDE, mem: '300M', tty: 'ttys001' },
      { pid: 101, ppid: 100, comm: 'node', mem: '80M' },
      { pid: 102, ppid: 101, comm: CHROME, mem: '200M' },
    ]);
    const claude = snap.groups.find((g) => g.name === CLAUDE_GROUP)!;
    expect(claude.mem).toBe(580);
    expect(claude.sessions![0]!.pids.sort()).toEqual([100, 101, 102]);
    expect(snap.groups.some((g) => g.name === 'Google Chrome')).toBe(false);
  });

  it('top 有、ps 已消失的行程照算進合計，不出錯；ps 有、top 沒有的用量是 0', () => {
    const snap = snapFrom([
      { pid: 10, ppid: 1, comm: CHROME, mem: '100M' },
      { pid: 11, ppid: 1, comm: CHROME },
    ]);
    const raw = snap; // 補一個只在 top 出現的
    expect(raw.total).toBe(100);
    const withGhost = snapFrom([{ pid: 10, ppid: 1, comm: CHROME, mem: '100M' }], {
      top: 'PID MEM COMMAND\n10 100M Google Chrome\n999 1G gone',
    });
    expect(withGhost.total).toBe(1124);
    expect(withGhost.groups.find((g) => g.name === OTHER_GROUP)!.pids).toContain(999);
    expect(snap.procs.get(11)!.mem).toBe(0);
  });
});

describe('Claude session 的 session 檔', () => {
  const procs = [
    { pid: 100, ppid: 50, comm: CLAUDE, mem: '300M', tty: 'ttys001' },
    // 背景 session：pty host 是根，json 記的是底下那個 claude
    { pid: 200, ppid: 1, comm: '/Users/me/.local/share/claude/ClaudeCode.app/Contents/MacOS/claude', mem: '40M' },
    { pid: 201, ppid: 200, comm: CLAUDE, mem: '300M' },
  ];

  it('讀得到就帶狀態與目錄；背景 session 用子行程的 pid 找', () => {
    const snap = snapFrom(procs, { sessions: [meta(100, { status: 'busy' }), meta(201, { cwd: '/x/bg' })] });
    const sessions = snap.groups.find((g) => g.name === CLAUDE_GROUP)!.sessions!;
    const byRoot = Object.fromEntries(sessions.map((s) => [s.rootPid, s]));
    expect(byRoot[100]).toMatchObject({ status: 'busy', tty: 'ttys001', background: false });
    expect(byRoot[200]).toMatchObject({ cwd: '/x/bg', background: true });
  });

  it('沒有 session 檔、或檔案記的 pid 已經不在：照樣列出，狀態未知', () => {
    const snap = snapFrom(procs, { sessions: [meta(99999)] });
    const sessions = snap.groups.find((g) => g.name === CLAUDE_GROUP)!.sessions!;
    expect(sessions).toHaveLength(2);
    expect(sessions.every((s) => s.status === '未知' && s.cwd === '?')).toBe(true);
  });
});

describe('descendants', () => {
  it('自己是自己的子行程（pid 0）時不會繞不完', async () => {
    const { descendants } = await import('../src/tree');
    expect(descendants(0, new Map([[0, [0, 5]], [5, [6]]]))).toEqual([5, 6]);
  });
});
