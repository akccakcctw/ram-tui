// 按 ? 看說明。

import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps } from '../src/ui/App';
import { App } from '../src/ui/App';
import type { Snapshot } from '../src/types';
import { CHROME, ME, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));

function setup(snaps: Snapshot[], refreshSeconds = 0) {
  let i = 0;
  const collect = vi.fn(async () => snaps[Math.min(i++, snaps.length - 1)]!);
  const deps = { collect, terminate: vi.fn(), colimaStop: vi.fn(), readTranscript: vi.fn(), uid: ME, selfPid: 9999 } as unknown as Deps;
  const ui = render(<App deps={deps} settings={{ ...config, refreshSeconds }} />);
  return { ui, collect };
}

const snap = () =>
  snapFrom([
    { pid: 10, ppid: 1, comm: CHROME, mem: '1G' },
    { pid: 11, ppid: 10, comm: CHROME, mem: '500M' },
    { pid: 40, ppid: 1, comm: '/Applications/Fresh.app/Contents/MacOS/Fresh', mem: '400M' },
  ]);

describe('A-P2 按 ? 看說明', () => {
  it('列出每一個鍵與畫面各部分的意思', async () => {
    const { ui } = setup([snap()]);
    await tick();
    ui.stdin.write('?');
    await tick();
    const frame = ui.lastFrame()!;
    for (const key of ['↑ ↓', 'PgUp PgDn', 'enter', 'k', 's', 'c', 'r', 'q', '?']) expect(frame).toContain(key);
    for (const word of ['可以釋放', '變化量', '↑', '↓', '新', '基準', 'footprint', '其他']) expect(frame).toContain(word);
    expect(frame).not.toContain('Chrome');
  });
});

describe('A-P3 離開說明', () => {
  it('任意鍵回清單，游標與展開狀態不變', async () => {
    const { ui } = setup([snap()]);
    await tick();
    ui.stdin.write('\u001B[B'); // 往下一列
    await tick();
    ui.stdin.write('\r'); // 展開
    await tick();
    const before = ui.lastFrame()!;
    ui.stdin.write('?');
    await tick();
    expect(ui.lastFrame()).not.toBe(before);
    ui.stdin.write('x');
    await tick();
    expect(ui.lastFrame()).toBe(before);
  });

  it('說明畫面按 q 只回清單，不離開', async () => {
    const { ui } = setup([snap()]);
    await tick();
    const before = ui.lastFrame()!;
    ui.stdin.write('?');
    await tick();
    ui.stdin.write('q');
    await tick();
    expect(ui.lastFrame()).toBe(before);
    ui.stdin.write('?');
    await tick();
    expect(ui.lastFrame()).toContain('footprint');
  });
});

describe('A-P4 找得到 ?', () => {
  it('清單底部提示有 ? 說明', async () => {
    const { ui } = setup([snap()]);
    await tick();
    expect(ui.lastFrame()!.split('\n').at(-1)).toContain('? 說明');
  });
});

describe('A-N1 說明開著不重量', () => {
  it('說明開著時不自動重量，回清單後才繼續', async () => {
    const { ui, collect } = setup([snap()], 0.05);
    await tick();
    ui.stdin.write('?');
    await tick();
    const n = collect.mock.calls.length;
    await tick(200);
    expect(collect.mock.calls.length).toBe(n);
    ui.stdin.write('x');
    await tick(200);
    expect(collect.mock.calls.length).toBeGreaterThan(n);
  });
});
