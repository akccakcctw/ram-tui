// 長條旁加百分比。

import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps } from '../src/ui/App';
import { App } from '../src/ui/App';
import { BAR_COLOR, barOf, barWidth } from '../src/ui/bar';
import { pctOf } from '../src/ui/bar';
import { CHROME, ME, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const PCT = /(<1|\d+)%/;

// 總量 10 GB：Chrome 5G（含 helper 1G）、Slack 3G、Fresh 1.9G、Tiny 100M 單獨一組會併進「其他」
const snap = () =>
  snapFrom([
    { pid: 10, ppid: 1, comm: CHROME, mem: '4G' },
    { pid: 11, ppid: 10, comm: CHROME, mem: '1G' },
    { pid: 20, ppid: 1, comm: '/Applications/Slack.app/Contents/MacOS/Slack', mem: '3G' },
    { pid: 30, ppid: 1, comm: '/Applications/Fresh.app/Contents/MacOS/Fresh', mem: '1946M' },
    { pid: 40, ppid: 1, comm: '/Applications/Tiny.app/Contents/MacOS/Tiny', mem: '30M' },
  ]);

function setup(columns?: number) {
  const deps = { collect: vi.fn(async () => snap()), terminate: vi.fn(), colimaStop: vi.fn(), readTranscript: vi.fn(), uid: ME, selfPid: 9999 } as unknown as Deps;
  const ui = render(<App deps={deps} settings={{ ...config, refreshSeconds: 0 }} />);
  if (columns) {
    Object.defineProperty(ui.stdout, 'columns', { value: columns, configurable: true });
    ui.stdout.emit('resize');
  }
  return ui;
}
const line = (frame: string, needle: string) => frame.split('\n').find((l) => l.includes(needle))!;
const pct = (l: string) => PCT.exec(l)?.[0];
// 終端上的格數：中日韓全形字佔兩格
const cellsTo = (l: string, i: number) => [...l.slice(0, i)].reduce((n, ch) => n + (/[\u2E80-\u9FFF\uAC00-\uD7AF\uF900-\uFAFF\uFF00-\uFF60\uFFE0-\uFFE6]/.test(ch) ? 2 : 1), 0);

describe('A-P1 每一列有百分比', () => {
  it('分組、展開後的行程都有，佔標頭總量', async () => {
    const ui = setup();
    await tick();
    ui.stdin.write('\r');
    await tick();
    const frame = ui.lastFrame()!;
    expect(pct(line(frame, '▾ Google Chrome'))).toBe('50%');
    expect(pct(line(frame, 'Slack'))).toBe('30%');
    expect(pct(line(frame, 'Fresh'))).toBe('19%');
    const procs = frame.split('\n').filter((l) => /^\s+Google Chrome/.test(l));
    expect(procs.map(pct).sort()).toEqual(['10%', '40%']);
  });
});

describe('A-P2 小的不顯示成 0', () => {
  it('四捨五入是 0 的寫 <1%，0 寫 0%', () => {
    expect(pctOf(30, 10_000)).toBe('<1%');
    expect(pctOf(0, 10_000)).toBe('0%');
    expect(pctOf(5000, 10_000)).toBe('50%');
    expect(pctOf(10_000, 10_000)).toBe('100%');
  });
});

describe('A-P3 對齊', () => {
  it('各列的 % 結尾在同一欄', async () => {
    const ui = setup();
    await tick();
    const lines = ui.lastFrame()!.split('\n').filter((l) => PCT.test(l));
    expect(lines.length).toBeGreaterThanOrEqual(4);
    const ends = new Set(lines.map((l) => cellsTo(l, l.indexOf('%'))));
    expect(ends.size).toBe(1);
  });
});

describe('A-P4 窄終端也有', () => {
  it('不畫長條時百分比照樣在', async () => {
    const ui = setup(70);
    await tick();
    const frame = ui.lastFrame()!;
    expect(frame).not.toMatch(/[█▏▎▍▌▋▊▉]/);
    expect(pct(line(frame, 'Google Chrome'))).toBe('50%');
  });
});

describe('A-N1 長條不變', () => {
  it('長條函式、欄寬、顏色照舊', () => {
    expect(barOf(64, 64, 2)).toBe('██');
    expect([79, 80, 120, 200].map(barWidth)).toEqual([0, 10, 20, 30]);
    expect(BAR_COLOR).toBe('cyan');
  });
});
