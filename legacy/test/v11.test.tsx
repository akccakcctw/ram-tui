// 分批展開「另外 N 個」。

import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps } from '../src/ui/App';
import { App } from '../src/ui/App';
import { CHROME, CLAUDE, meta, ME, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const HELPER = '/Applications/Google Chrome.app/Contents/Frameworks/x/Google Chrome Helper';
const CAP = config.maxProcsPerGroup;
const N_HELPERS = 2 * CAP + 10; // 主程式＋40 個 helper：第一批 15、第二批 15、第三批剩 11

// helper 用量各不相同（由大到小 100M、99M…），所以「照用量由大到小」量得出來
const snap = () =>
  snapFrom(
    [
      { pid: 10, ppid: 1, comm: CHROME, mem: '2G' },
      ...Array.from({ length: N_HELPERS }, (_, i) => ({ pid: 1000 + i, ppid: 10, comm: HELPER, mem: `${100 - i}M` })),
      { pid: 100, ppid: 1, comm: CLAUDE, mem: '1G', tty: 'ttys001' },
      ...Array.from({ length: CAP + 5 }, (_, i) => ({ pid: 2000 + i, ppid: 100, comm: 'node', mem: `${60 - i}M` })),
    ],
    { sessions: [meta(100)] },
  );

function setup() {
  const deps = { collect: vi.fn(async () => snap()), terminate: vi.fn(async () => []), colimaStop: vi.fn(), readTranscript: vi.fn(), uid: ME, selfPid: 9999 } as unknown as Deps;
  const ui = render(<App deps={deps} settings={{ ...config, refreshSeconds: 0 }} />);
  Object.defineProperty(ui.stdout, 'rows', { value: 300, configurable: true });
  ui.stdout.emit('resize');
  return { ui, deps };
}
type UI = ReturnType<typeof render>;
const press = async (ui: UI, ...keys: string[]) => {
  for (const k of keys) {
    ui.stdin.write(k);
    await tick();
  }
};
const lines = (ui: UI) => ui.lastFrame()!.split('\n');
const selected = (ui: UI) => lines(ui).find((l) => l.startsWith('›')) ?? '';
const helperMems = (ui: UI) => lines(ui).filter((l) => /^[›\s]+Google Chrome Helper/.test(l)).map((l) => /(\d+) MB/.exec(l)![1]);
const more = (ui: UI) => lines(ui).find((l) => l.includes('… 另外'));
async function goto(ui: UI, needle: string) {
  await press(ui, 'g', 'g');
  for (let i = 0; i < 120 && !selected(ui).includes(needle); i++) await press(ui, 'j');
  if (!selected(ui).includes(needle)) throw new Error(`找不到 ${needle}\n${ui.lastFrame()}`);
}
const openChrome = async (ui: UI) => {
  await goto(ui, 'Google Chrome');
  await press(ui, 'l');
};

describe('A-P1 選得到', () => {
  it('j、G 都能停在那一列', async () => {
    const { ui } = setup();
    await tick();
    await openChrome(ui);
    await goto(ui, '… 另外');
    expect(selected(ui)).toContain('… 另外 26 個');
    await press(ui, 'k', 'j');
    expect(selected(ui)).toContain('… 另外 26 個');
  });
});

describe('A-P2 l／enter 多列一批', () => {
  it('l 多列 15 個、由大到小，數字減少，游標留著；enter 同；最後一批列完那一列消失', async () => {
    const { ui } = setup();
    await tick();
    await openChrome(ui);
    expect(helperMems(ui).length).toBe(CAP - 1);
    await goto(ui, '… 另外');
    await press(ui, 'l');
    const mems = helperMems(ui).map(Number);
    expect(mems.length).toBe(2 * CAP - 1);
    expect(mems).toEqual([...mems].sort((a, b) => b - a));
    expect(selected(ui)).toContain('… 另外 11 個');
    await press(ui, '\r');
    expect(helperMems(ui).length).toBe(N_HELPERS);
    expect(more(ui)).toBeUndefined();
    expect(selected(ui)).toMatch(/Google Chrome Helper\s+61 MB/);
  });
});

describe('A-P3 h 收回', () => {
  it('那一列按 h 回到第一批；收合分組再展開也是第一批', async () => {
    const { ui } = setup();
    await tick();
    await openChrome(ui);
    await goto(ui, '… 另外');
    await press(ui, 'l', 'h');
    expect(helperMems(ui).length).toBe(CAP - 1);
    expect(selected(ui)).toContain('… 另外 26 個');
    await press(ui, 'l');
    await goto(ui, 'Google Chrome');
    await press(ui, 'h', 'l');
    expect(helperMems(ui).length).toBe(CAP - 1);
  });
});

describe('A-P4 session 也一樣', () => {
  it('session 底下的那一列按 l 全部列出', async () => {
    const { ui } = setup();
    await tick();
    await goto(ui, 'Claude Code');
    await press(ui, 'l', 'j', 'l');
    await goto(ui, '… 另外');
    expect(selected(ui)).toContain('… 另外 6 個');
    await press(ui, 'l');
    expect(more(ui)).toBeUndefined();
    expect(lines(ui).filter((l) => /^[›\s]+node\s/.test(l)).length).toBe(CAP + 5);
  });
});

describe('A-P5 刷新不打掉', () => {
  it('按 r 之後多列的那批還在', async () => {
    const { ui } = setup();
    await tick();
    await openChrome(ui);
    await goto(ui, '… 另外');
    await press(ui, 'l', 'r');
    await tick(60);
    expect(helperMems(ui).length).toBe(2 * CAP - 1);
  });
});

describe('A-P6 說得出來', () => {
  it('說明畫面提到另外 N 個的 l／h', async () => {
    const { ui } = setup();
    await tick();
    await press(ui, '?');
    expect(ui.lastFrame()).toMatch(/另外 N 個.*l.*h|另外 N 個[\s\S]{0,80}h 收回/);
  });
});

describe('A-N1 x 不結束', () => {
  it('那一列按 x 沒有確認框也不送訊號', async () => {
    const { ui, deps } = setup();
    await tick();
    await openChrome(ui);
    await goto(ui, '… 另外');
    await press(ui, 'x', 'Y', 'y');
    expect(ui.lastFrame()).not.toContain('確定，其他鍵取消');
    expect(deps.terminate).not.toHaveBeenCalled();
  });
});
