// 展開時說出沒列出的行程。

import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps } from '../src/ui/App';
import { App } from '../src/ui/App';
import { CHROME, CLAUDE, meta, ME, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const HELPER = '/Applications/Google Chrome.app/Contents/Frameworks/x/Google Chrome Helper';
const CAP = config.maxProcsPerGroup;

// Chrome：主程式 2G＋(CAP+5) 個 helper 各 100M → 展開列 CAP 個，另外 6 個（5×100M＋最小的那個也是 100M）
const snap = () =>
  snapFrom(
    [
      { pid: 10, ppid: 1, comm: CHROME, mem: '2G' },
      ...Array.from({ length: CAP + 5 }, (_, i) => ({ pid: 1000 + i, ppid: 10, comm: HELPER, mem: '100M' })),
      { pid: 100, ppid: 1, comm: CLAUDE, mem: '1G', tty: 'ttys001' },
      ...Array.from({ length: CAP + 3 }, (_, i) => ({ pid: 2000 + i, ppid: 100, comm: 'node', mem: '50M' })),
      { pid: 20, ppid: 1, comm: '/Applications/Slack.app/Contents/MacOS/Slack', mem: '1G' },
      { pid: 21, ppid: 20, comm: '/Applications/Slack.app/Contents/MacOS/Slack Helper', mem: '200M' },
    ],
    { sessions: [meta(100)] },
  );

function setup() {
  const deps = { collect: vi.fn(async () => snap()), terminate: vi.fn(async () => []), colimaStop: vi.fn(), readTranscript: vi.fn(), uid: ME, selfPid: 9999 } as unknown as Deps;
  const ui = render(<App deps={deps} settings={{ ...config, refreshSeconds: 0 }} />);
  Object.defineProperty(ui.stdout, 'rows', { value: 200, configurable: true });
  ui.stdout.emit('resize');
  return ui;
}
const press = async (ui: ReturnType<typeof render>, ...keys: string[]) => {
  for (const k of keys) {
    ui.stdin.write(k);
    await tick();
  }
};
const lines = (ui: ReturnType<typeof render>) => ui.lastFrame()!.split('\n');
const selected = (ui: ReturnType<typeof render>) => lines(ui).find((l) => l.startsWith('›')) ?? '';
async function goto(ui: ReturnType<typeof render>, needle: string) {
  await press(ui, 'g', 'g');
  for (let i = 0; i < 80 && !selected(ui).includes(needle); i++) await press(ui, 'j');
  if (!selected(ui).includes(needle)) throw new Error(`找不到 ${needle}\n${ui.lastFrame()}`);
}

describe('A-P1 分組', () => {
  it('列出 CAP 個，最後一列是另外 N 個與合計', async () => {
    const ui = setup();
    await tick();
    await goto(ui, 'Google Chrome');
    await press(ui, 'l');
    const ls = lines(ui);
    const helpers = ls.filter((l) => /^\s+Google Chrome Helper/.test(l));
    expect(helpers.length).toBe(CAP - 1); // 主程式＋CAP−1 個 helper
    const more = ls.find((l) => l.includes('… 另外'))!;
    expect(more).toMatch(/… 另外 6 個\s+600 MB\s/);
    expect(more).toMatch(/\d+%/);
    // 緊接在列出的行程後面
    const lastHelper = ls.lastIndexOf(helpers.at(-1)!);
    expect(ls.indexOf(more)).toBe(lastHelper + 1);
  });
});

describe('A-P2 session', () => {
  it('session 展開也有', async () => {
    const ui = setup();
    await tick();
    await goto(ui, 'Claude Code');
    await press(ui, 'l', 'j', 'l');
    expect(lines(ui).find((l) => l.includes('… 另外'))).toMatch(/… 另外 4 個\s+200 MB\s/);
  });
});

describe('A-P3 沒超過就沒有', () => {
  it('Slack 兩個行程，展開沒有那一列', async () => {
    const ui = setup();
    await tick();
    await goto(ui, 'Slack');
    await press(ui, 'l');
    expect(ui.lastFrame()).not.toContain('… 另外');
  });
});

// A-N1（游標跳過這一列）由「另外 N 個」分批展開取代：那一列現在選得到，防誤刪改由 x 在那一列不動作負責（test/v11.test.tsx）。
