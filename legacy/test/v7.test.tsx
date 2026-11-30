// vim 按鍵。

import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps } from '../src/ui/App';
import { App } from '../src/ui/App';
import type { Snapshot } from '../src/types';
import { CHROME, ME, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const DOWN = '\u001B[B';
const CTRL_D = '\u0004';
const CTRL_U = '\u0015';

const app = (n: number) => `/Applications/App${n}.app/Contents/MacOS/App${n}`;
const snap = (): Snapshot =>
  snapFrom([
    { pid: 10, ppid: 1, comm: CHROME, mem: '3G' },
    { pid: 11, ppid: 10, comm: CHROME, mem: '500M' },
    ...Array.from({ length: 30 }, (_, i) => ({ pid: 100 + i, ppid: 1, comm: app(i), mem: `${2000 - i * 10}M` })),
  ]);

function setup() {
  const deps = { collect: vi.fn(async () => snap()), terminate: vi.fn(async () => []), colimaStop: vi.fn(), readTranscript: vi.fn(), uid: ME, selfPid: 9999 } as unknown as Deps;
  const ui = render(<App deps={deps} settings={{ ...config, refreshSeconds: 0 }} />);
  return { ui, deps };
}

const press = async (ui: ReturnType<typeof render>, ...keys: string[]) => {
  for (const k of keys) {
    ui.stdin.write(k);
    await tick();
  }
};
const selected = (ui: ReturnType<typeof render>) => ui.lastFrame()!.split('\n').find((l) => l.startsWith('›')) ?? '';
const frameLines = (ui: ReturnType<typeof render>) => ui.lastFrame()!.split('\n');

describe('A-P1 j／k 上下', () => {
  it('j 往下、k 往上，跟方向鍵相同；頭尾不動', async () => {
    const { ui } = setup();
    await tick();
    const first = selected(ui);
    await press(ui, 'k');
    expect(selected(ui)).toBe(first);
    await press(ui, 'j');
    const second = selected(ui);
    expect(second).not.toBe(first);
    await press(ui, 'k');
    expect(selected(ui)).toBe(first);
    await press(ui, DOWN);
    expect(selected(ui)).toBe(second);
    await press(ui, 'G', 'j');
    expect(selected(ui)).toContain('App29');
  });
});

describe('A-P2 h／l 收合展開', () => {
  it('l 展開、再按不變；h 收合、再按不變', async () => {
    const { ui } = setup();
    await tick();
    const collapsed = ui.lastFrame();
    await press(ui, 'l');
    const expanded = ui.lastFrame();
    expect(expanded).toContain('11');
    expect(expanded).not.toBe(collapsed);
    await press(ui, 'l');
    expect(ui.lastFrame()).toBe(expanded);
    await press(ui, 'h');
    expect(ui.lastFrame()).toBe(collapsed);
    await press(ui, 'h');
    expect(ui.lastFrame()).toBe(collapsed);
  });

  it('子列上 h：游標回上層並收合；子列上 l 不做事', async () => {
    const { ui } = setup();
    await tick();
    const collapsed = ui.lastFrame();
    const groupLine = selected(ui);
    await press(ui, 'l', 'j');
    const onChild = ui.lastFrame();
    expect(selected(ui)).not.toBe(groupLine);
    await press(ui, 'l');
    expect(ui.lastFrame()).toBe(onChild);
    await press(ui, 'h');
    expect(ui.lastFrame()).toBe(collapsed);
  });
});

describe('A-P3 gg／G', () => {
  it('G 到最後、gg 到第一；單一個 g 不跳', async () => {
    const { ui } = setup();
    await tick();
    const first = selected(ui);
    await press(ui, 'G');
    expect(selected(ui)).toContain('App29');
    await press(ui, 'g', 'k');
    expect(selected(ui)).toContain('App28');
    await press(ui, 'g', 'g');
    expect(selected(ui)).toBe(first);
  });
});

describe('A-P4 Ctrl-d／Ctrl-u', () => {
  it('移動半個可視高度，頭尾停住', async () => {
    const { ui } = setup();
    await tick();
    const first = selected(ui);
    const visible = frameLines(ui).length - 3; // 標頭 1 行、底部 2 行
    const half = Math.floor(visible / 2);
    await press(ui, CTRL_D);
    expect(selected(ui)).toContain(`App${half - 1}`);
    await press(ui, CTRL_U);
    expect(selected(ui)).toBe(first);
    await press(ui, CTRL_U);
    expect(selected(ui)).toBe(first);
    for (let i = 0; i < 10; i++) await press(ui, CTRL_D);
    expect(selected(ui)).toContain('App29');
  });
});

describe('A-P5／A-N1 x 結束、k 不結束', () => {
  it('x 開出結束確認框，大範圍要按 Y 才送出（同原本的 k）', async () => {
    const { ui, deps } = setup();
    await tick();
    await press(ui, 'G', 'x');
    expect(ui.lastFrame()).toMatch(/結束 .*App29/);
    await press(ui, 'Y');
    expect(deps.terminate).toHaveBeenCalledWith([expect.objectContaining({ pid: 129 })]);
  });

  it('k 不開確認框', async () => {
    const { ui } = setup();
    await tick();
    await press(ui, 'G', 'k');
    expect(ui.lastFrame()).not.toContain('確定，其他鍵取消');
  });
});

describe('A-P6 說得出來', () => {
  it('底部按鍵列與說明寫新的鍵', async () => {
    const { ui } = setup();
    await tick();
    const bottom = frameLines(ui).at(-1)!;
    expect(bottom).toContain('x 結束');
    expect(bottom).not.toContain('k 結束');
    await press(ui, '?');
    const help = ui.lastFrame()!;
    for (const k of ['hjkl', 'gg', 'G', 'Ctrl-d', 'Ctrl-u', 'x']) expect(help).toContain(k);
  });
});

describe('A-N2 畫面開著時新鍵不動清單', () => {
  it('確認框開著按 j 是取消，游標不動', async () => {
    const { ui } = setup();
    await tick();
    await press(ui, 'j');
    const at = selected(ui);
    await press(ui, 'x', 'j');
    expect(ui.lastFrame()).toContain('已取消');
    expect(selected(ui)).toBe(at);
  });

  it('說明開著按 G 只回清單，游標不動', async () => {
    const { ui } = setup();
    await tick();
    const first = selected(ui);
    await press(ui, '?', 'G');
    expect(selected(ui)).toBe(first);
  });
});
