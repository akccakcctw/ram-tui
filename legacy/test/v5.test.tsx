// 變化量的基準看得到，按 r 重設。

import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps } from '../src/ui/App';
import { App } from '../src/ui/App';
import type { Snapshot } from '../src/types';
import { CHROME, ME, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const MIN = 60_000;
const at = (snap: Snapshot, ms: number) => ({ ...snap, at: ms });
const T0 = new Date(2026, 10, 5, 11, 15, 0).getTime();

const chrome = (mem: string, extra = false) =>
  snapFrom([
    { pid: 10, ppid: 1, comm: CHROME, mem },
    ...(extra ? [{ pid: 40, ppid: 1, comm: '/Applications/Fresh.app/Contents/MacOS/Fresh', mem: '400M' }] : []),
  ]);

function setup(snaps: Snapshot[], refreshSeconds = 0) {
  let i = 0;
  const collect = vi.fn(async () => snaps[Math.min(i++, snaps.length - 1)]!);
  const deps: Deps = { collect, terminate: vi.fn(), colimaStop: vi.fn(), readTranscript: vi.fn(), uid: ME, selfPid: 9999 } as unknown as Deps;
  const ui = render(<App deps={deps} settings={{ ...config, refreshSeconds }} />);
  return { ui, collect };
}

describe('A-P1 標頭看得到基準', () => {
  it('剛打開：基準就是這一次', async () => {
    const { ui } = setup([at(chrome('1G'), T0)]);
    await tick();
    expect(ui.lastFrame()!.split('\n')[0]).toMatch(/ {3}11:15 → 11:15:00$/);
  });

  it('之後：基準時間不變、量測時間往前', async () => {
    const { ui } = setup([at(chrome('1G'), T0), at(chrome('1.2G'), T0 + 5 * MIN)], 0.05);
    await tick(150);
    expect(ui.lastFrame()!.split('\n')[0]).toMatch(/ {3}11:15 → 11:20:00$/);
  });
});

describe('A-P2 r 重設基準', () => {
  it('按 r 後變化量清空（含「新」），基準時間換成這一次；之後跟新基準比', async () => {
    const { ui } = setup([
      at(chrome('1G'), T0),
      at(chrome('1.2G', true), T0 + 5 * MIN),
      at(chrome('1.2G', true), T0 + 6 * MIN),
      at(chrome('1.5G', true), T0 + 7 * MIN),
    ]);
    await tick();
    ui.stdin.write('r');
    await tick();
    let frame = ui.lastFrame()!;
    // r 那一次量到 1.2G＋Fresh；重設之後沒有任何變化量
    expect(frame.split('\n')[0]).toMatch(/11:20 → 11:20:00$/);
    expect(frame.split('\n').slice(0, -1).join('\n')).not.toMatch(/[↑↓]|新/); // 底部按鍵列的「刷新」不算
    ui.stdin.write('r');
    await tick();
    frame = ui.lastFrame()!;
    expect(frame.split('\n')[0]).toMatch(/11:21 → 11:21:00$/);
    expect(frame.split('\n').slice(0, -1).join('\n')).not.toMatch(/[↑↓]|新/);
  });

  it('重設之後的變化量跟新基準比', async () => {
    // 1G 開啟 → r 時量到 1.2G 成為新基準 → 自動重量量到 1.5G：變化量是 1.5G − 1.2G，不是 1.5G − 1G
    const { ui } = setup([at(chrome('1G'), T0), at(chrome('1.2G'), T0 + 5 * MIN), at(chrome('1.5G'), T0 + 7 * MIN)], 0.05);
    await tick(20);
    ui.stdin.write('r');
    await tick(200);
    expect(ui.lastFrame()).toMatch(/Google Chrome\s+1\.50 GB\s+↑ 307 MB/);
  });
});

describe('A-N1 自動重量不動基準', () => {
  it('自動重量好幾次，變化量仍跟開啟時比', async () => {
    const { ui, collect } = setup([at(chrome('1G'), T0), at(chrome('1.2G'), T0 + MIN), at(chrome('1.5G'), T0 + 2 * MIN)], 0.05);
    await tick(250);
    expect(collect.mock.calls.length).toBeGreaterThanOrEqual(3);
    const frame = ui.lastFrame()!;
    expect(frame).toMatch(/Google Chrome\s+1\.50 GB\s+↑ 512 MB/);
    expect(frame.split('\n')[0]).toMatch(/11:15 → 11:17:00$/);
  });
});

describe('A-N2 不加說明文字', () => {
  it('標頭沒有基準、變化、開啟這類字', async () => {
    const { ui } = setup([at(chrome('1G'), T0)]);
    await tick();
    const header = ui.lastFrame()!.split('\n')[0]!;
    for (const word of ['基準', '變化', '開啟', '自', 'since']) expect(header).not.toContain(word);
  });
});
