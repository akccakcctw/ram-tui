// 畫面照 AGENTS.md 的 UI 規格收斂——拿掉說明句、單位詞、區段標題，判斷要用的資訊不少。

import { render } from 'ink-testing-library';
import { describe, expect, it, vi } from 'vitest';
import { config } from '../src/config';
import type { Deps, Settings } from '../src/ui/App';
import { App } from '../src/ui/App';
import { buildRows, describe as describeRow } from '../src/ui/rows';
import { CHROME, CLAUDE, DAY, meta, ME, NOW, snapFrom } from './helpers';

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const DOWN = '\u001B[B';
const ENTER = '\r';

const withReclaim = () =>
  snapFrom(
    [
      { pid: 100, ppid: 1, comm: CLAUDE, mem: '1.5G', tty: 'ttys001' },
      { pid: 101, ppid: 100, comm: 'node', mem: '600M' },
      { pid: 300, ppid: 1, comm: 'node', mem: '200M', args: 'node /x/bench.cjs run05', etime: '7-00:00:00' },
      { pid: 10, ppid: 1, comm: CHROME, mem: '500M' },
      { pid: 50, ppid: 1, comm: '/bin/zsh', mem: '5M' },
    ],
    { sessions: [meta(100, { updatedAt: NOW - 5 * DAY })], titles: new Map([['s-100', '新增語系經驗圖表']]) },
  );

const quiet = () => snapFrom([{ pid: 10, ppid: 1, comm: CHROME, mem: '500M' }]);

function setup(collect: Deps['collect'], settings: Partial<Settings> = {}) {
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

describe('A-P1 標頭一行', () => {
  it('合計、swap、時間，沒有說明句', async () => {
    const { ui } = setup(vi.fn(async () => withReclaim()));
    await tick();
    const frame = ui.lastFrame()!;
    expect(frame.split("\n")[0]).toMatch(/^[\d.]+ (GB|MB) {3}swap [\d.]+ \/ [\d.]+ GB {3}\d\d:\d\d → \d\d:\d\d:\d\d$/);
    for (const gone of ['含壓縮', '開啟時相比', '自動重量', 'PhysMem', 'wired', 'compressor', '量測', '實體記憶體']) {
      expect(frame).not.toContain(gone);
    }
  });
});

describe('A-P2 不靠標題分段', () => {
  it('可釋放的在最上面，空一行接分組；沒有區段標題', async () => {
    const { ui } = setup(vi.fn(async () => withReclaim()));
    await tick();
    const lines = ui.lastFrame()!.split('\n');
    expect(lines[1]).toContain('閒置 5 天');
    expect(lines[2]).toContain('孤兒 7 天');
    expect(lines[3]!.trim()).toBe('');
    expect(lines[4]).toContain('Claude Code');
    for (const gone of ['可以釋放的', '依 app 分組', '──']) expect(lines.join('\n')).not.toContain(gone);
  });

  it('沒有可釋放的項目時，那一段與空白都不出現', async () => {
    const { ui } = setup(vi.fn(async () => quiet()));
    await tick();
    const lines = ui.lastFrame()!.split('\n');
    expect(lines[1]).toContain('Google Chrome');
  });
});

describe('A-P3 每一列只留欄位值', () => {
  it('分組、session、可釋放、行程都沒有單位詞與 pid 字樣', async () => {
    const { ui } = setup(vi.fn(async () => withReclaim()));
    await tick();
    for (const k of [DOWN, DOWN, ENTER, DOWN, ENTER]) {
      ui.stdin.write(k);
      await tick();
    }
    const frame = ui.lastFrame()!;
    expect(frame).toMatch(/ttys001 新增語系經驗圖表\s+2\.09 GB/); // session 列
    expect(frame).toMatch(/node\s+600 MB\s+.*\b101\b/); // 行程列帶 pid 數字
    expect(frame).toMatch(/Claude Code\s+2\.09 GB\s+█+\s+\d+%\s*$/m);
    for (const gone of ['個行程', '個 session', 'pid', 'idle', 'Claude session', '上層行程已不在', '已跑']) {
      expect(frame).not.toContain(gone);
    }
  });

  it('session 狀態用顏色：閒置淡色、等回覆黃色、執行中正常色', () => {
    const tone = (status: string) => {
      const snap = snapFrom([{ pid: 100, ppid: 1, comm: CLAUDE, mem: '1G', tty: 'ttys001' }], { sessions: [meta(100, { status })] });
      const row = buildRows(snap, new Set(['group:Claude Code'])).find((r) => r.kind === 'session')!;
      const d = describeRow(row as Exclude<typeof row, { kind: 'spacer' }>);
      expect(d.extra).not.toContain(status);
      return d.tone;
    };
    expect(tone('idle')).toBe('dim');
    expect(tone('waiting')).toBe('warn');
    expect(tone('busy')).toBeUndefined();
  });
});

describe('A-P4／A-N1 操作提示收短，判斷要用的資訊還在', () => {
  it('底部一行按鍵，沒有方向鍵說明', async () => {
    const { ui } = setup(vi.fn(async () => withReclaim()));
    await tick();
    const lines = ui.lastFrame()!.split('\n');
    expect(lines.at(-1)).toBe('hjkl 移動／展開  x 結束  s 對話  c 停 colima  r 刷新  ? 說明  q 離開');
    expect(lines.join('\n')).not.toContain('↑↓');
  });

  it('確認框：要結束什麼、幾個行程與合計、一行按鍵；大範圍寫明要按 Y', async () => {
    const { ui } = setup(vi.fn(async () => withReclaim()));
    await tick();
    ui.stdin.write('x');
    await tick();
    const frame = ui.lastFrame()!;
    expect(frame).toContain('結束 ttys001 新增語系經驗圖表　2 個行程 · 2.09 GB');
    expect(frame).toContain('大範圍：Y 確定，其他鍵取消');
    expect(frame).not.toContain('SIGTERM');
    ui.stdin.write('n');
    await tick();
    expect(ui.lastFrame()!.split('\n').at(-2)).toBe('已取消');
  });

  it('變化量與標題照樣看得到', async () => {
    const snaps = [withReclaim(), snapFrom(
      [
        { pid: 100, ppid: 1, comm: CLAUDE, mem: '1.8G', tty: 'ttys001' },
        { pid: 101, ppid: 100, comm: 'node', mem: '600M' },
        { pid: 10, ppid: 1, comm: CHROME, mem: '500M' },
      ],
      { sessions: [meta(100, { updatedAt: NOW - 5 * DAY })], titles: new Map([['s-100', '新增語系經驗圖表']]) },
    )];
    let i = 0;
    const { ui } = setup(vi.fn(async () => snaps[Math.min(i++, 1)]!), { refreshSeconds: 0.05 });
    await tick(200);
    const frame = ui.lastFrame()!;
    expect(frame).toMatch(/ttys001 新增語系經驗圖表\s+2\.39 GB\s+↑ 307 MB\s+[█▏▎▍▌▋▊▉]+\s+(<1|\d+)%\s+閒置 5 天/);
  });
});

describe('欄位對齊', () => {
  it('命令列很長時，名稱與用量欄不被擠窄', async () => {
    const helper =
      '/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/1/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)';
    const snap = snapFrom([
      { pid: 10, ppid: 1, comm: CHROME, mem: '500M' },
      { pid: 11, ppid: 10, comm: helper, mem: '744M', args: `${helper} --type=renderer ${'--flag '.repeat(40)}` },
    ]);
    const { ui } = setup(vi.fn(async () => snap));
    await tick();
    ui.stdin.write(ENTER);
    await tick();
    const lines = ui.lastFrame()!.split('\n');
    const rows = lines.slice(1); // 第一行是標頭，也印著合計
    const memCol = (needle: string) => {
      const line = rows.find((l) => l.includes(needle))!;
      expect(line).toBeDefined();
      return line.indexOf(needle);
    };
    // 每一列的用量都對齊在同一欄，而且一列就是一行
    expect(memCol('744 MB') + '744 MB'.length).toBe(memCol('500 MB') + '500 MB'.length);
    // 選中的分組列（有 ›▾）跟沒有前置符號的行程列也對齊：游標欄是固定寬度的 Box
    expect(memCol('1.21 GB') + '1.21 GB'.length).toBe(memCol('744 MB') + '744 MB'.length);
    expect(lines.some((l) => l.trim() === 'MB')).toBe(false);
  });
});
