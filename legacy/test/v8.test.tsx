// r 叫「刷新」。

import { render } from 'ink-testing-library';
import { readFileSync } from 'node:fs';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps } from '../src/ui/App';
import { App } from '../src/ui/App';
import { CHROME, ME, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));

function setup() {
  const deps = { collect: vi.fn(async () => snapFrom([{ pid: 10, ppid: 1, comm: CHROME, mem: '1G' }])), terminate: vi.fn(), colimaStop: vi.fn(), readTranscript: vi.fn(), uid: ME, selfPid: 9999 } as unknown as Deps;
  return render(<App deps={deps} settings={{ ...config, refreshSeconds: 10 }} />);
}

describe('A-P1 底部提示', () => {
  it('寫 r 刷新', async () => {
    const ui = setup();
    await tick();
    const bottom = ui.lastFrame()!.split('\n').at(-1)!;
    expect(bottom).toContain('r 刷新');
    expect(ui.lastFrame()).not.toContain('重量');
  });
});

describe('A-P2 說明與 README', () => {
  it('說明畫面用刷新', async () => {
    const ui = setup();
    await tick();
    ui.stdin.write('?');
    await tick();
    const help = ui.lastFrame()!;
    expect(help).toMatch(/^r +刷新/m);
    expect(help).toContain('每 10 秒自動刷新');
    expect(help).not.toContain('重量');
  });

  it('README 用刷新', () => {
    const readme = readFileSync(new URL('../../README.md', import.meta.url), 'utf8');
    expect(readme).toMatch(/^\| r \| 刷新/m);
    expect(readme).not.toContain('重量');
  });
});
