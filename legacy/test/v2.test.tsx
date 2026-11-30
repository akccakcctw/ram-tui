// 大範圍要按大寫 Y、自動重量、變化量、session 標題。

import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import { needsStrongConfirm, type KillPlan } from '../src/guard';
import { readTail, sessionTitle } from '../src/transcript';
import type { Deps, Settings } from '../src/ui/App';
import { App } from '../src/ui/App';
import { baselineOf, deltaLabel } from '../src/ui/delta';
import type { Proc } from '../src/types';
import { CHROME, CLAUDE, DAY, meta, ME, NOW, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const DOWN = '\u001B[B';
const ENTER = '\r';

function planOf(n: number, mbEach: number): KillPlan {
  const targets = Array.from({ length: n }, (_, i) => ({ pid: 1000 + i, mem: mbEach }) as Proc);
  return { targets, skipped: [], mem: n * mbEach };
}

describe('needsStrongConfirm（預設 10 個行程／1024 MB）', () => {
  const limits = { bigKillProcs: 10, bigKillMb: 1024 };
  it.each([
    ['剛好 10 個、剛好 1024 MB', planOf(10, 102.4), false],
    ['11 個、很小', planOf(11, 1), true],
    ['1 個、1025 MB', planOf(1, 1025), true],
    ['兩個都超過', planOf(20, 100), true],
    ['兩個都沒超過', planOf(2, 100), false],
  ])('%s', (_label, plan, strong) => expect(needsStrongConfirm(plan, limits)).toBe(strong));
});

// session 100：2.09 GB、2 個行程 → 超過 1 GB，要按 Y
const bigSnapshot = (sessionMem = '1.5G', extra: { pid: number; ppid: number; comm: string; mem: string }[] = []) =>
  snapFrom(
    [
      { pid: 100, ppid: 1, comm: CLAUDE, mem: sessionMem, tty: 'ttys001' },
      { pid: 101, ppid: 100, comm: 'node', mem: '600M' },
      { pid: 10, ppid: 1, comm: CHROME, mem: '500M' },
      ...extra,
    ],
    {
      sessions: [meta(100, { updatedAt: NOW - 5 * DAY })],
      titles: new Map([['s-100', 'Claude Artifact 最新數據']]),
    },
  );

function setup(settings: Partial<Settings>, collect: Deps['collect'] = vi.fn(async () => bigSnapshot())) {
  const deps: Deps = {
    collect,
    terminate: vi.fn(async () => []),
    colimaStop: vi.fn(async () => ''),
    readTranscript: vi.fn(async () => []),
    uid: ME,
    selfPid: 9999,
  };
  const ui = render(<App deps={deps} settings={{ ...config, refreshSeconds: 0, ...settings }} />);
  return { deps, ui };
}

describe('A-P1 大範圍要按大寫 Y', () => {
  it('小寫 y 不送並說出要按 Y；按 Y 才送', async () => {
    const { ui, deps } = setup({});
    await tick();
    ui.stdin.write('x');
    await tick();
    expect(ui.lastFrame()).toContain('大範圍：Y 確定');
    ui.stdin.write('y');
    await tick();
    expect(deps.terminate).not.toHaveBeenCalled();
    expect(ui.lastFrame()).toContain('要按大寫 Y');
    ui.stdin.write('Y');
    await tick();
    expect(deps.terminate).toHaveBeenCalledTimes(1);
  });

  it('範圍大時按其他鍵取消', async () => {
    const { ui, deps } = setup({});
    await tick();
    ui.stdin.write('x');
    await tick();
    ui.stdin.write('n');
    await tick();
    expect(deps.terminate).not.toHaveBeenCalled();
    expect(ui.lastFrame()).toContain('已取消');
  });

  it('門檻以內小寫 y 照舊能送', async () => {
    const { ui, deps } = setup({ bigKillMb: 99999 });
    await tick();
    ui.stdin.write('x');
    await tick();
    expect(ui.lastFrame()).not.toContain('大範圍');
    ui.stdin.write('y');
    await tick();
    expect(deps.terminate).toHaveBeenCalledTimes(1);
  });
});

describe('A-P2／A-N1／A-N2 自動重量', () => {
  it('每隔固定時間重量，展開狀態與游標保留', async () => {
    const { ui, deps } = setup({ refreshSeconds: 0.05 });
    await tick();
    ui.stdin.write(DOWN);
    await tick();
    ui.stdin.write(ENTER);
    await tick(250);
    expect(vi.mocked(deps.collect).mock.calls.length).toBeGreaterThanOrEqual(3);
    const frame = ui.lastFrame()!;
    expect(frame).toMatch(/ttys001 Claude Artifact 最新數據/);
    expect(frame).toMatch(/›▾ Claude Code/);
  });

  it('設成 0 就不自動重量', async () => {
    const { deps } = setup({ refreshSeconds: 0 });
    await tick(200);
    expect(deps.collect).toHaveBeenCalledTimes(1);
  });

  it('確認框開著時不重量，框裡那一批不會被換掉；關掉之後才繼續', async () => {
    const { ui, deps } = setup({ refreshSeconds: 0.05, bigKillMb: 99999 });
    await tick();
    ui.stdin.write('x');
    await tick();
    const during = vi.mocked(deps.collect).mock.calls.length;
    const box = ui.lastFrame();
    await tick(250);
    expect(vi.mocked(deps.collect).mock.calls.length).toBe(during);
    expect(ui.lastFrame()).toBe(box);
    ui.stdin.write('n');
    await tick(250);
    expect(vi.mocked(deps.collect).mock.calls.length).toBeGreaterThan(during);
  });

  it('上一次還沒量完不開始下一次', async () => {
    let inflight = 0;
    let maxInflight = 0;
    const collect = vi.fn(async () => {
      inflight++;
      maxInflight = Math.max(maxInflight, inflight);
      await tick(120);
      inflight--;
      return bigSnapshot();
    });
    setup({ refreshSeconds: 0.01 }, collect);
    await tick(600);
    expect(collect.mock.calls.length).toBeGreaterThanOrEqual(3);
    expect(maxInflight).toBe(1);
  });
});

describe('A-P3 變化量', () => {
  it('deltaLabel：長了、少了、太小不顯示、新的', () => {
    const base = new Map([['group:A', 1000]]);
    expect(deltaLabel('group:A', 1280, base, 50)).toBe('↑ 280 MB');
    expect(deltaLabel('group:A', 1000 - 1229, base, 50)).toBe('↓ 1.20 GB');
    expect(deltaLabel('group:A', 1049, base, 50)).toBe('');
    expect(deltaLabel('group:A', 951, base, 50)).toBe('');
    expect(deltaLabel('group:B', 10, base, 50)).toBe('新');
  });

  it('基準涵蓋分組、session、可釋放項目', () => {
    const ids = [...baselineOf(bigSnapshot()).keys()];
    expect(ids).toEqual(expect.arrayContaining(['group:Claude Code', 'group:Google Chrome', 'session:100', 'reclaim:idle-session:100']));
  });

  it('畫面上跟開啟時相比：長的標 ↑、新出現的標「新」、不見的不留', async () => {
    const snaps = [
      bigSnapshot('1.5G', [{ pid: 30, ppid: 1, comm: '/Applications/Gone.app/Contents/MacOS/Gone', mem: '300M' }]),
      bigSnapshot('1.8G', [{ pid: 40, ppid: 1, comm: '/Applications/Fresh.app/Contents/MacOS/Fresh', mem: '400M' }]),
    ];
    let i = 0;
    const { ui } = setup({ refreshSeconds: 0.05 }, vi.fn(async () => snaps[Math.min(i++, 1)]!));
    await tick(200);
    const frame = ui.lastFrame()!;
    expect(frame).toMatch(/Claude Code\s+2\.39 GB\s+↑ 307 MB/);
    expect(frame).toMatch(/Fresh\s+400 MB\s+新/);
    expect(frame).not.toContain('Gone');
    expect(frame).toMatch(/Google Chrome\s+500 MB\s+[█▏▎▍▌▋▊▉]/); // 沒變的那一列沒有變化量，直接接長條
  });
});

describe('A-P4 session 標題', () => {
  const line = (o: unknown) => JSON.stringify(o);

  it('取最新的 ai-title', () => {
    const jsonl = [line({ type: 'ai-title', aiTitle: '舊標題' }), line({ type: 'user', message: { content: '嗨' } }), line({ type: 'ai-title', aiTitle: '新標題' })].join('\n');
    expect(sessionTitle(jsonl)).toBe('新標題');
  });

  it('沒有標題時用最後一則使用者的話，截短、壓成一行', () => {
    const jsonl = [
      line({ type: 'user', message: { content: '第一句' } }),
      line({ type: 'user', isMeta: true, message: { content: '注入的' } }),
      line({ type: 'user', message: { content: '幫我看一下\n這一份報告裡面最新的數據跟上週相比有沒有異常，還有那張圖表的趨勢是不是也一樣' } }),
      line({ type: 'assistant', message: { content: [{ type: 'text', text: '好' }] } }),
    ].join('\n');
    const t = sessionTitle(jsonl)!;
    expect(t.startsWith('幫我看一下 這一份報告')).toBe(true);
    expect(t.length).toBe(40);
    expect(t.endsWith('…')).toBe(true);
  });

  it('什麼都沒有回 undefined；壞掉的行不出錯', () => {
    expect(sessionTitle('{壞掉\n' + line({ type: 'ai-title', aiTitle: '   ' }))).toBeUndefined();
  });

  it('session 列與閒置項目都顯示標題；沒有標題照舊顯示目錄名', () => {
    const withTitle = bigSnapshot();
    expect(withTitle.reclaimable[0]!.title).toBe('ttys001 Claude Artifact 最新數據');
    const without = snapFrom([{ pid: 100, ppid: 1, comm: CLAUDE, mem: '1G', tty: 'ttys001' }], {
      sessions: [meta(100, { updatedAt: NOW - 5 * DAY })],
    });
    expect(without.reclaimable[0]!.title).toBe('ttys001 work');
  });

  it('只讀尾巴：標題只在檔頭的大檔讀不到', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'ram-tui-'));
    const path = join(dir, 't.jsonl');
    const filler = line({ type: 'assistant', message: { content: [{ type: 'text', text: 'x'.repeat(1000) }] } });
    writeFileSync(path, [line({ type: 'ai-title', aiTitle: '只在檔頭' }), ...Array(400).fill(filler)].join('\n'));
    expect(sessionTitle((await readTail(path, config.titleTailBytes))!)).toBeUndefined();
    expect(sessionTitle((await readTail(path, 10 * 1024 * 1024))!)).toBe('只在檔頭');
  });
});
