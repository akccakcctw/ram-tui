// 量測中（忙碌時）可以移動。

import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps } from '../src/ui/App';
import { App } from '../src/ui/App';
import type { Snapshot } from '../src/types';
import { CHROME, CLAUDE, meta, ME, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const HELPER = '/Applications/Google Chrome.app/Contents/Frameworks/x/Google Chrome Helper';
const app = (n: number) => `/Applications/App${n}.app/Contents/MacOS/App${n}`;

const snap = (): Snapshot =>
  snapFrom(
    [
      { pid: 10, ppid: 1, comm: CHROME, mem: '3G' },
      ...Array.from({ length: 20 }, (_, i) => ({ pid: 1000 + i, ppid: 10, comm: HELPER, mem: `${100 - i}M` })),
      { pid: 100, ppid: 1, comm: CLAUDE, mem: '2G', tty: 'ttys001' },
      ...Array.from({ length: 12 }, (_, i) => ({ pid: 200 + i, ppid: 1, comm: app(i), mem: `${900 - i * 10}M` })),
    ],
    { sessions: [meta(100)], colima: { running: true } },
  );

/** 回一個之後才放行的 promise */
function gate<T>() {
  let open!: (v: T) => void;
  const p = new Promise<T>((r) => (open = r));
  return { p, open };
}

function setup() {
  const pending = gate<Snapshot>();
  let calls = 0;
  const collect = vi.fn(async () => (calls++ === 0 ? snap() : pending.p));
  const term = gate<{ pid: number; error: string }[]>();
  const colima = gate<string>();
  const transcript = gate<string>();
  const deps = {
    collect,
    terminate: vi.fn(() => term.p),
    colimaStop: vi.fn(() => colima.p),
    readTranscript: vi.fn(() => transcript.p),
    uid: ME,
    selfPid: 9999,
  } as unknown as Deps;
  const ui = render(<App deps={deps} settings={{ ...config, refreshSeconds: 0 }} />);
  Object.defineProperty(ui.stdout, 'rows', { value: 200, configurable: true });
  ui.stdout.emit('resize');
  return { ui, deps, collect, pending, term, colima, transcript };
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
const status = (ui: UI) => lines(ui).at(-2)!;
const DOWN = '\u001B[B';

describe('A-P1 量測中可以移動', () => {
  it('量測中 j/k、方向鍵、G/gg、Ctrl-d/u、PgDn 都會移動', async () => {
    const { ui } = setup();
    await tick();
    await press(ui, 'r');
    expect(status(ui)).toContain('量測中');
    const first = selected(ui);
    await press(ui, 'j');
    const second = selected(ui);
    expect(second).not.toBe(first);
    await press(ui, 'k');
    expect(selected(ui)).toBe(first);
    await press(ui, DOWN);
    expect(selected(ui)).toBe(second);
    await press(ui, 'G');
    expect(selected(ui)).toContain('App11');
    await press(ui, 'g', 'g');
    expect(selected(ui)).toBe(first);
    await press(ui, '\u0004');
    expect(selected(ui)).not.toBe(first);
    await press(ui, '\u0015');
    expect(selected(ui)).toBe(first);
    await press(ui, '\u001B[6~');
    expect(selected(ui)).not.toBe(first);
    expect(status(ui)).toContain('量測中');
  });
});

describe('A-P2 量測中可以展開收合與看說明', () => {
  it('l 展開、「另外 N 個」多列、h 收回、? 開說明', async () => {
    const { ui } = setup();
    await tick();
    await press(ui, 'r', 'l');
    expect(ui.lastFrame()).toContain('… 另外 6 個');
    for (let i = 0; i < 40 && !selected(ui).includes('… 另外'); i++) await press(ui, 'j');
    await press(ui, 'l');
    expect(ui.lastFrame()).not.toContain('… 另外');
    await press(ui, 'g', 'g', 'h');
    expect(ui.lastFrame()).not.toContain('Google Chrome Helper');
    await press(ui, '?');
    expect(ui.lastFrame()).toContain('footprint');
  });
});

describe('A-P3 量測完游標還在', () => {
  it('量測中移到的那一列，量完還選著', async () => {
    const { ui, pending } = setup();
    await tick();
    const first = selected(ui);
    await press(ui, 'r', 'j', 'j', 'j');
    const at = selected(ui);
    expect(at).not.toBe(first);
    pending.open(snap());
    await tick(60);
    expect(status(ui)).not.toContain('量測中');
    expect(selected(ui)).toBe(at);
  });
});

describe('A-P4 其他忙碌提示一樣', () => {
  it('送出 SIGTERM 時可以移動', async () => {
    const { ui } = setup();
    await tick();
    await press(ui, 'G', 'x', 'y');
    expect(status(ui)).toContain('SIGTERM');
    const at = selected(ui);
    await press(ui, 'k');
    expect(selected(ui)).not.toBe(at);
  });

  it('colima stop 時可以移動', async () => {
    const { ui } = setup();
    await tick();
    await press(ui, 'c', 'y');
    expect(status(ui)).toContain('colima stop');
    const at = selected(ui);
    await press(ui, 'j');
    expect(selected(ui)).not.toBe(at);
  });

  it('讀對話紀錄時可以移動', async () => {
    const { ui } = setup();
    await tick();
    for (let i = 0; i < 10 && !selected(ui).includes('Claude Code'); i++) await press(ui, 'j');
    await press(ui, 'l', 'j', 's');
    expect(status(ui)).toContain('讀對話紀錄');
    const at = selected(ui);
    await press(ui, 'j');
    expect(selected(ui)).not.toBe(at);
  });
});

describe('A-N1 忙碌時不動作的鍵', () => {
  it('量測中按 x、s、c、r 都沒有動作', async () => {
    const { ui, deps, collect } = setup();
    await tick();
    for (let i = 0; i < 10 && !selected(ui).includes('Claude Code'); i++) await press(ui, 'j');
    await press(ui, 'l', 'j', 'r');
    const n = collect.mock.calls.length;
    await press(ui, 'x');
    expect(ui.lastFrame()).not.toContain('確定，其他鍵取消');
    await press(ui, 's', 'c', 'y', 'r', 'Y');
    expect(ui.lastFrame()).not.toContain('確定，其他鍵取消');
    expect(deps.readTranscript).not.toHaveBeenCalled();
    expect(deps.colimaStop).not.toHaveBeenCalled();
    expect(deps.terminate).not.toHaveBeenCalled();
    expect(collect.mock.calls.length).toBe(n);
  });
});

describe('A-N2 q 照舊', () => {
  it('量測中按 q 之後畫面不再回應', async () => {
    const { ui } = setup();
    await tick();
    await press(ui, 'r', 'q');
    const frame = ui.lastFrame();
    await press(ui, 'j', 'j');
    expect(ui.lastFrame()).toBe(frame);
  });
});
