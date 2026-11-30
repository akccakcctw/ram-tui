import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps, Settings } from '../src/ui/App';
import { App } from '../src/ui/App';
import { CHROME, CLAUDE, DAY, meta, ME, NOW, snapFrom } from './helpers';

const ENTER = '\r';
const DOWN = '\u001B[B';
const tick = () => new Promise((r) => setTimeout(r, 30));

// 游標一開始在可釋放項目的第一列（session 100 閒置 5 天）。
// 分組：Claude Code 2.1 GB（session 100）> Docker VM 1 GB > Google Chrome 500 MB > 其他
const snapshot = () =>
  snapFrom(
    [
      { pid: 100, ppid: 1, comm: CLAUDE, mem: '1.5G', tty: 'ttys001' },
      { pid: 101, ppid: 100, comm: 'node', mem: '600M' },
      { pid: 20, ppid: 1, comm: '/opt/homebrew/bin/limactl', mem: '1G' },
      { pid: 10, ppid: 1, comm: CHROME, mem: '500M' },
      { pid: 50, ppid: 1, comm: '/bin/zsh', mem: '5M' },
    ],
    { sessions: [meta(100, { updatedAt: NOW - 5 * DAY })], colima: { running: true, lastAccessMs: NOW } },
  );

// 最早那幾條測的是一般確認：門檻放寬、自動重量關掉，跟這一版的新行為分開測。
const LOOSE: Settings = { ...config, refreshSeconds: 0, bigKillProcs: 1000, bigKillMb: 1e9 };

function setup(over: Partial<Deps> = {}, settings: Settings = LOOSE) {
  const deps: Deps = {
    collect: vi.fn(async () => snapshot()),
    terminate: vi.fn(async () => []),
    colimaStop: vi.fn(async () => 'done'),
    readTranscript: vi.fn(async () => [{ role: '你' as const, at: '2026-11-02 06:15', text: '拿掉 10/24' }]),
    uid: ME,
    selfPid: 9999,
    ...over,
  };
  const ui = render(<App deps={deps} settings={settings} />);
  return { deps, ui };
}

async function press(ui: ReturnType<typeof render>, ...keys: string[]) {
  for (const k of keys) {
    ui.stdin.write(k);
    await tick();
  }
}

describe('畫面', () => {
  it('可釋放的在最上面、空一行、接著依 app 分組由大到小', async () => {
    const { ui } = setup();
    await tick();
    const frame = ui.lastFrame()!;
    const order = ['Claude Code', 'Docker VM', 'Google Chrome', '其他'].map((n) => frame.indexOf(n));
    expect(order.every((i) => i >= 0)).toBe(true);
    expect(order).toEqual([...order].sort((a, b) => a - b));
    const lines = frame.split('\n');
    const reclaimAt = lines.findIndex((l) => l.includes('閒置 5 天'));
    expect(reclaimAt).toBe(1);
    expect(lines[reclaimAt + 1]!.trim()).toBe('');
    expect(lines[reclaimAt + 2]).toContain('Claude Code');
  });
});

describe('k：結束', () => {
  it('先列出會被結束的行程，按 y 以外的鍵取消，什麼都不送', async () => {
    const { ui, deps } = setup();
    await tick();
    await press(ui, 'x');
    expect(ui.lastFrame()).toMatch(/結束 ttys001 work　2 個行程 · 2\.09 GB/);
    await press(ui, 'n');
    expect(deps.terminate).not.toHaveBeenCalled();
    expect(ui.lastFrame()).toContain('已取消');
  });

  it('按 y 才送，送的是整棵行程樹', async () => {
    const { ui, deps } = setup();
    await tick();
    await press(ui, 'x', 'y');
    expect(deps.terminate).toHaveBeenCalledTimes(1);
    const targets = vi.mocked(deps.terminate).mock.calls[0]![0].map((t) => t.pid).sort();
    expect(targets).toEqual([100, 101]);
    expect(ui.lastFrame()).toContain('已結束 2 個行程');
  });

  it('ram-tui 自己跑在那個 session 裡時，那個 session 不會被結束', async () => {
    const { ui, deps } = setup({ selfPid: 101 });
    await tick();
    await press(ui, 'x');
    expect(ui.lastFrame()).toContain('不能結束：ram-tui 自己或它的上層');
    await press(ui, 'y');
    expect(deps.terminate).not.toHaveBeenCalled();
  });

  it('「其他」不能整組結束', async () => {
    const { ui, deps } = setup();
    await tick();
    await press(ui, DOWN, DOWN, DOWN, DOWN, 'x');
    expect(ui.lastFrame()).toContain('「其他」要展開後選單一行程');
    expect(deps.terminate).not.toHaveBeenCalled();
  });
});

describe('enter、s、r', () => {
  it('enter 展開成 session；s 顯示那個 session 最後的對話；任意鍵回去', async () => {
    const { ui, deps } = setup();
    await tick();
    await press(ui, DOWN, ENTER);
    expect(ui.lastFrame()).toMatch(/ttys001 work/);
    await press(ui, DOWN, 's');
    expect(deps.readTranscript).toHaveBeenCalledWith(expect.objectContaining({ rootPid: 100 }));
    expect(ui.lastFrame()).toContain('拿掉 10/24');
    expect(ui.lastFrame()).toContain('ttys001 work　任意鍵返回');
    await press(ui, 'x');
    expect(ui.lastFrame()).toContain('閒置 5 天');
  });

  it('找不到對話紀錄時說出來', async () => {
    const { ui } = setup({ readTranscript: vi.fn(async () => '找不到對話紀錄：/x.jsonl') });
    await tick();
    await press(ui, DOWN, ENTER, DOWN, 's');
    expect(ui.lastFrame()).toContain('找不到對話紀錄：/x.jsonl');
  });

  it('r 重新量一次，展開狀態保留', async () => {
    const { ui, deps } = setup();
    await tick();
    await press(ui, DOWN, ENTER, 'r');
    await tick();
    expect(deps.collect).toHaveBeenCalledTimes(2);
    expect(ui.lastFrame()).toMatch(/ttys001 work/);
  });
});

describe('c：停 colima', () => {
  it('確認後才執行 colima stop', async () => {
    const { ui, deps } = setup();
    await tick();
    await press(ui, 'c');
    expect(ui.lastFrame()).toContain('colima stop？y 確定，其他鍵取消');
    await press(ui, 'n');
    expect(deps.colimaStop).not.toHaveBeenCalled();
    await press(ui, 'c', 'y');
    await tick();
    expect(deps.colimaStop).toHaveBeenCalledTimes(1);
    expect(ui.lastFrame()).toContain('colima 已停');
  });
});
