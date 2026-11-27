import { describe, expect, it } from 'vitest';
import { CLAUDE, DAY, meta, NOW, snapFrom } from './helpers';

const kinds = (snap: ReturnType<typeof snapFrom>) => snap.reclaimable.map((r) => r.id);

describe('閒置的 Claude session（預設 3 天）', () => {
  const procs = [
    { pid: 100, ppid: 50, comm: CLAUDE, mem: '300M', tty: 'ttys001' },
    { pid: 200, ppid: 50, comm: CLAUDE, mem: '300M', tty: 'ttys002' },
  ];

  it.each([
    ['閒置 3.1 天', { updatedAt: NOW - 3.1 * DAY }, true],
    ['閒置 2.9 天', { updatedAt: NOW - 2.9 * DAY }, false],
    ['閒置很久但正在跑', { updatedAt: NOW - 10 * DAY, status: 'busy' }, false],
    ['閒置很久、在等回覆', { updatedAt: NOW - 10 * DAY, status: 'waiting' }, true],
    ['沒有 updatedAt', { updatedAt: undefined }, false],
  ])('%s', (_label, m, flagged) => {
    const snap = snapFrom(procs, { sessions: [meta(100, m)] });
    expect(kinds(snap).includes('idle-session:100')).toBe(flagged);
    expect(kinds(snap).includes('idle-session:200')).toBe(false);
  });

  it('門檻可調', async () => {
    const { config } = await import('../src/config');
    const snap = snapFrom(procs, { sessions: [meta(100, { updatedAt: NOW - 1.5 * DAY })] }, { ...config, idleSessionDays: 1 });
    expect(kinds(snap)).toContain('idle-session:100');
  });

  it('理由說出閒置多久，帶著 session 讓 s 看得到對話', () => {
    const snap = snapFrom(procs, { sessions: [meta(100, { updatedAt: NOW - 4 * DAY })] });
    const item = snap.reclaimable.find((r) => r.id === 'idle-session:100')!;
    expect(item.reason).toBe('閒置 4 天');
    expect(item.session?.rootPid).toBe(100);
  });
});

describe('孤兒行程', () => {
  it('上層已不在的 node 連同它開的瀏覽器一起列出', () => {
    const snap = snapFrom([
      { pid: 300, ppid: 1, comm: '/Users/me/.local/share/mise/installs/node/24/bin/node', mem: '30M', args: 'node /Users/me/x/bench.cjs run05', etime: '7-00:00:00' },
      { pid: 301, ppid: 300, comm: '/Users/me/Library/Caches/ms-playwright/chromium-1228/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing', mem: '200M' },
    ]);
    const item = snap.reclaimable.find((r) => r.id === 'orphan:300')!;
    expect(item.pids.sort()).toEqual([300, 301]);
    expect(item.mem).toBe(230);
    expect(item.title).toBe('node bench.cjs run05');
    expect(item.reason).toBe('孤兒 7 天');
  });

  it('上層已不在的 pnpm 連同底下的 dev server 一起列出', () => {
    const snap = snapFrom([
      { pid: 600, ppid: 1, comm: 'pnpm', mem: '58M', args: 'pnpm exec nuxt dev --port 3282', etime: '16-00:00:00' },
      { pid: 601, ppid: 600, comm: '/Users/me/Library/pnpm/.tools/@pnpm+macos-arm64/9.15.7/bin/pnpm', mem: '51M' },
      { pid: 602, ppid: 601, comm: 'node', mem: '3G', args: 'node ./node_modules/.bin/../nuxt/bin/nuxt.mjs dev --port 3282' },
    ]);
    const item = snap.reclaimable.find((r) => r.id === 'orphan:600')!;
    expect(item.pids.sort()).toEqual([600, 601, 602]);
    expect(item.title).toBe('pnpm exec nuxt dev --port 3282');
    // 子孫不另外列一項
    expect(kinds(snap).filter((k) => k.startsWith('orphan'))).toEqual(['orphan:600']);
  });

  it.each([
    ['上層還在', { ppid: 77 }],
    ['不是自己的行程', { uid: 0 }],
    ['不是 node／python／瀏覽器', { comm: '/usr/sbin/cfprefsd' }],
    ['某個 app 刻意常駐的服務', { args: '/opt/py/Python /Applications/Some Tool.app/Contents/Resources/mcp-servers/kibana/run.py --host' , comm: '/opt/py/Python' }],
    ['小於 20 MB', { mem: '3M' }],
  ])('%s 不算', (_label, override) => {
    const snap = snapFrom([
      { pid: 77, ppid: 1, comm: '/bin/zsh', mem: '5M' },
      { pid: 300, ppid: 1, comm: 'node', mem: '100M', ...override },
    ]);
    expect(kinds(snap)).not.toContain('orphan:300');
  });

  it('launchd 管的 LaunchAgent（`launchctl list` 裡有 pid）不算', () => {
    const procs = [{ pid: 700, ppid: 1, comm: 'pnpm', mem: '200M', args: 'pnpm start' }];
    expect(kinds(snapFrom(procs))).toContain('orphan:700');
    const snap = snapFrom(procs, { launchctl: 'PID\tStatus\tLabel\n700\t0\tcom.me.my-server\n-\t0\tcom.apple.x\n' });
    expect(kinds(snap)).not.toContain('orphan:700');
  });

  it('Claude 的背景 session（pty host 也是 ppid 1）不算', () => {
    const snap = snapFrom([{ pid: 400, ppid: 1, comm: CLAUDE, mem: '300M' }]);
    expect(kinds(snap).some((k) => k.startsWith('orphan'))).toBe(false);
  });
});

describe('colima（預設 6 小時）', () => {
  const vm = [{ pid: 20, ppid: 1, comm: '/opt/homebrew/bin/limactl', mem: '1G' }];

  it.each([
    ['在跑、7 小時沒被存取', { running: true, lastAccessMs: NOW - 7 * 3600_000 }, true],
    ['在跑、5 小時前有存取', { running: true, lastAccessMs: NOW - 5 * 3600_000 }, false],
    ['在跑、量不到存取時間', { running: true }, false],
    ['沒在跑', { running: false, lastAccessMs: NOW - 99 * 3600_000 }, false],
  ])('%s', (_label, colima, flagged) => {
    const snap = snapFrom(vm, { colima });
    expect(kinds(snap).includes('colima')).toBe(flagged);
  });

  it('動作是 colima stop，用量是 Docker VM 那一組', () => {
    const snap = snapFrom(vm, { colima: { running: true, lastAccessMs: NOW - 7 * 3600_000, nginxContainer: 'web-nginx-1' } });
    const item = snap.reclaimable.find((r) => r.id === 'colima')!;
    expect(item).toMatchObject({ action: 'colima-stop', mem: 1024 });
    expect(item.reason).toBe('nginx 7 時未用');
  });
});

describe('whisper-server', () => {
  it('列出用量、誰啟動的，只提醒不判定', () => {
    const snap = snapFrom([
      { pid: 500, ppid: 1, comm: '/Users/me/.local/share/mise/installs/node/24/bin/node', mem: '50M', args: 'node /Users/me/transcriber/bridge.mjs chrome-extension://x/' },
      { pid: 501, ppid: 500, comm: '/Users/me/.local/bin/whisper-server', mem: '2.5G', etime: '01:30:00' },
    ]);
    const item = snap.reclaimable.find((r) => r.kind === 'whisper')!;
    expect(item.advisory).toBe(true);
    expect(item.title).toContain('bridge.mjs');
    expect(item.reason).toBe('開會中？');
    expect(item.mem).toBe(2560);
    // 只提醒的排在可釋放的後面
    expect(snap.reclaimable.at(-1)!.kind).toBe('whisper');
  });
});
