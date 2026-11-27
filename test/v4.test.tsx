// 用量長條。

import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps } from '../src/ui/App';
import { App } from '../src/ui/App';
import { BAR_COLOR, barOf, barWidth } from '../src/ui/bar';
import { CHROME, CLAUDE, DAY, meta, ME, NOW, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const BLOCKS = /[█▏▎▍▌▋▊▉]+/;
const cells = (bar: string) => [...bar].reduce((n, ch) => n + (ch === '█' ? 8 : '▏▎▍▌▋▊▉'.indexOf(ch) + 1), 0) / 8;

describe('A-P1 barOf：長度跟用量成正比', () => {
  it.each([
    ['最大的佔滿', 8000, 8000, 20, 20],
    ['一半', 4000, 8000, 20, 10],
    ['6/8 字元', 300, 8000, 20, 0.75],
    ['超過最大值也不超出欄寬', 9000, 8000, 20, 20],
  ])('%s', (_l, mem, max, width, expected) => {
    expect(cells(barOf(mem, max, width))).toBeCloseTo(expected, 3);
  });

  it('用 1/8 字元的方塊', () => {
    expect(barOf(24, 64, 1)).toBe('▍'); // 3/8
    expect(barOf(60, 64, 2)).toBe('█▉'); // 15/8
    expect(barOf(64, 64, 2)).toBe('██');
  });

  it('0 沒有長條；大於 0 但不到 1/8 字元至少一格 ▏', () => {
    expect(barOf(0, 8000, 20)).toBe('');
    expect(barOf(0.5, 8000, 20)).toBe('▏');
  });

  it('欄寬是 0 或沒有最大值時不畫', () => {
    expect(barOf(100, 8000, 0)).toBe('');
    expect(barOf(100, 0, 20)).toBe('');
  });
});

describe('A-P2 barWidth：跟著終端寬度', () => {
  it.each([
    [79, 0],
    [80, 10],
    [120, 20],
    [200, 30],
  ])('%i 欄 → %i', (cols, w) => expect(barWidth(cols)).toBe(w));
});

describe('A-P3 單一顏色', () => {
  it('不是紅、黃這類狀態色', () => {
    expect(['red', 'yellow', 'redBright', 'yellowBright']).not.toContain(BAR_COLOR);
  });
});

const snapshot = () =>
  snapFrom(
    [
      { pid: 100, ppid: 1, comm: CLAUDE, mem: '1G', tty: 'ttys001' },
      { pid: 300, ppid: 1, comm: 'node', mem: '200M', args: 'node /x/bench.cjs', etime: '7-00:00:00' },
      { pid: 10, ppid: 1, comm: CHROME, mem: '4G' },
      { pid: 11, ppid: 10, comm: '/Applications/Google Chrome.app/Contents/Frameworks/x/Google Chrome Helper', mem: '4G' },
      { pid: 20, ppid: 1, comm: '/Applications/Slack.app/Contents/MacOS/Slack', mem: '2G' },
    ],
    { sessions: [meta(100, { updatedAt: NOW - 5 * DAY })] },
  );

function setup() {
  const deps: Deps = {
    collect: vi.fn(async () => snapshot()),
    terminate: vi.fn(async () => []),
    colimaStop: vi.fn(async () => ''),
    readTranscript: vi.fn(async () => []),
    uid: ME,
    selfPid: 9999,
  };
  return render(<App deps={deps} settings={{ ...config, refreshSeconds: 0 }} />);
}

describe('畫面', () => {
  it('每一列都有長條、從同一欄開始，最大的分組佔滿，其餘照比例', async () => {
    const ui = setup();
    await tick();
    for (const k of ['\u001B[B', '\u001B[B', '\r']) {
      ui.stdin.write(k);
      await tick();
    }
    const lines = ui.lastFrame()!.split('\n');
    const barLine = (needle: string) => lines.find((l) => l.includes(needle) && BLOCKS.test(l))!;
    const width = barWidth(100);
    const chrome = barLine('▾ Google Chrome');
    const slack = barLine('Slack');
    const claude = barLine('Claude Code');
    const proc = barLine('Google Chrome Helper');
    const reclaim = barLine('孤兒');
    if (![chrome, slack, claude, proc, reclaim].every(Boolean)) throw new Error(lines.join('\n'));
    const bar = (l: string) => BLOCKS.exec(l)![0];
    expect(cells(bar(chrome))).toBe(width); // 8 GB 最大
    expect(cells(bar(slack))).toBeCloseTo(width / 4, 0); // 2 GB
    expect(cells(bar(proc))).toBeCloseTo(width / 2, 0); // 4 GB 的行程
    // 從同一欄開始（同類字元的列直接比位置）
    const start = (l: string) => l.indexOf(bar(l));
    expect(start(slack)).toBe(start(proc));
    expect(start(claude)).toBe(start(slack));
  });

  it('不新增圖例或刻度', async () => {
    const ui = setup();
    await tick();
    const frame = ui.lastFrame()!;
    for (const gone of ['圖例', '比例', 'scale', '0%', '100%', '|']) expect(frame).not.toContain(gone);
  });
});
