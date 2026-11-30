// 用 TS 版產生 golden：Rust 版的測試讀這些檔，輸出要逐字相同。
// 跑法（legacy/ 底下）：XDG_CONFIG_HOME=/nonexistent RAM_TUI_CONFIG= npx tsx scripts/golden.ts ../tests/golden

import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { runAgent, snapshotJson } from '../src/agent';
import { config } from '../src/config';
import { fmtAgeShort, fmtMem, shortPath } from '../src/format';
import { buildSnapshot } from '../src/model';
import { barOf, barWidth, pctOf } from '../src/ui/bar';
import { baselineOf, deltaLabel } from '../src/ui/delta';
import { buildRows, describe } from '../src/ui/rows';
import type { Deps } from '../src/ui/App';
import { CHROME, CHROME_HELPER, CLAUDE, DAY, meta, ME, NOW, rawFrom, type P } from '../test/helpers';

const out = process.argv[2];
if (!out) throw new Error('要給輸出目錄');
mkdirSync(out, { recursive: true });
const write = (name: string, v: unknown) => writeFileSync(join(out, name), `${JSON.stringify(v, null, 2)}\n`);
const fixture = (name: string) => readFileSync(new URL(`../test/fixtures/${name}`, import.meta.url), 'utf8');

// 1. 實際擷取的 top／ps
write(
  'fixture-snapshot.json',
  snapshotJson(
    buildSnapshot(
      { top: fixture('top.txt'), psComm: fixture('ps-comm.txt'), psArgs: '', swap: fixture('swap.txt'), sessions: [], colima: { running: false }, now: NOW, uid: 501 },
      config,
    ),
  ),
);

// 2. 情境：輸入（行程清單＋其他）與 snapshotJson
interface Scenario {
  name: string;
  procs: P[];
  extra?: { sessions?: ReturnType<typeof meta>[]; colima?: { running: boolean; lastAccessMs?: number; nginxContainer?: string }; launchctl?: string; top?: string };
}

const VM = '/System/Library/Frameworks/Virtualization.framework/Versions/A/XPCServices/com.apple.Virtualization.VirtualMachine.xpc/Contents/MacOS/com.apple.Virtualization.VirtualMachine';
const scenarios: Scenario[] = [
  {
    name: '分組：Chrome、Docker VM、whisper-server',
    procs: [
      { pid: 10, ppid: 1, comm: CHROME, mem: '500M' },
      { pid: 11, ppid: 10, comm: CHROME_HELPER, mem: '300M' },
      { pid: 20, ppid: 1, comm: VM, mem: '2G' },
      { pid: 21, ppid: 1, comm: '/opt/homebrew/bin/limactl', mem: '50M' },
      { pid: 30, ppid: 11, comm: '/Users/me/.local/bin/whisper-server', mem: '2G' },
    ],
  },
  {
    name: '小分組併進其他',
    procs: [
      { pid: 10, ppid: 1, comm: '/Applications/Tiny.app/Contents/MacOS/Tiny', mem: '30M' },
      { pid: 11, ppid: 1, comm: '/Applications/Big.app/Contents/MacOS/Big', mem: '200M' },
      { pid: 12, ppid: 1, comm: CLAUDE, mem: '20M' },
    ],
  },
  {
    name: 'top 有、ps 沒有',
    procs: [{ pid: 10, ppid: 1, comm: CHROME, mem: '100M' }],
    extra: { top: 'PID MEM COMMAND\n10 100M Google Chrome\n999 1G gone' },
  },
  {
    name: 'Claude session 與背景 session',
    procs: [
      { pid: 100, ppid: 50, comm: CLAUDE, mem: '300M', tty: 'ttys001' },
      { pid: 101, ppid: 100, comm: 'node', mem: '80M' },
      { pid: 102, ppid: 101, comm: CHROME, mem: '200M' },
      { pid: 200, ppid: 1, comm: '/Users/me/.local/share/claude/ClaudeCode.app/Contents/MacOS/claude', mem: '40M' },
      { pid: 201, ppid: 200, comm: CLAUDE, mem: '300M' },
      { pid: 300, ppid: 50, comm: CLAUDE, mem: '1.2G', tty: 'ttys003' },
    ],
    extra: { sessions: [meta(100, { status: 'busy' }), meta(201, { cwd: '/x/bg', updatedAt: NOW - 4 * DAY }), meta(300, { status: 'waiting', updatedAt: NOW - 10 * DAY })] },
  },
  {
    name: '孤兒：node 與 pnpm',
    procs: [
      { pid: 300, ppid: 1, comm: '/Users/me/.local/share/mise/installs/node/24/bin/node', mem: '30M', args: 'node /Users/me/x/bench.cjs run05', etime: '7-00:00:00' },
      { pid: 301, ppid: 300, comm: '/Users/me/Library/Caches/ms-playwright/chromium-1228/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing', mem: '200M' },
      { pid: 600, ppid: 1, comm: 'pnpm', mem: '58M', args: 'pnpm exec nuxt dev --port 3282', etime: '16-00:00:00' },
      { pid: 601, ppid: 600, comm: '/Users/me/Library/pnpm/.tools/@pnpm+macos-arm64/9.15.7/bin/pnpm', mem: '51M' },
      { pid: 602, ppid: 601, comm: 'node', mem: '3G', args: 'node ./node_modules/.bin/../nuxt/bin/nuxt.mjs dev --port 3282' },
      { pid: 700, ppid: 1, comm: 'pnpm', mem: '200M', args: 'pnpm start' },
      { pid: 800, ppid: 1, comm: '/opt/py/Python', mem: '100M', args: '/opt/py/Python /Applications/Some Tool.app/Contents/Resources/run.py --host' },
      { pid: 900, ppid: 1, comm: '/opt/homebrew/bin/python3.12', mem: '120M', args: '/opt/homebrew/bin/python3.12 -m http.server', etime: '05:00:00' },
      { pid: 901, ppid: 1, comm: 'node', mem: '3M' },
      { pid: 902, ppid: 1, comm: 'node', mem: '300M', uid: 0 },
    ],
    extra: { launchctl: 'PID\tStatus\tLabel\n700\t0\tcom.me.my-server\n-\t0\tcom.apple.x\n' },
  },
  {
    name: 'colima 閒置',
    procs: [{ pid: 20, ppid: 1, comm: '/opt/homebrew/bin/limactl', mem: '1G' }],
    extra: { colima: { running: true, lastAccessMs: NOW - 7 * 3600_000, nginxContainer: 'web-nginx-1' } },
  },
  {
    name: 'whisper-server',
    procs: [
      { pid: 500, ppid: 1, comm: '/Users/me/.local/share/mise/installs/node/24/bin/node', mem: '50M', args: 'node /Users/me/transcriber/bridge.mjs chrome-extension://x/' },
      { pid: 501, ppid: 500, comm: '/Users/me/.local/bin/whisper-server', mem: '2.5G', etime: '01:30:00' },
      { pid: 502, ppid: 1, comm: '/opt/homebrew/bin/node', mem: '300M', args: 'node server.js', etime: '3-00:00:00' },
    ],
  },
];

const snapOf = (s: Scenario) => buildSnapshot(rawFrom(s.procs, s.extra ?? {}), config);
write(
  'scenarios.json',
  scenarios.map((s) => ({ ...s, expected: snapshotJson(snapOf(s)) })),
);

// 3. 畫面的列：全部展開、某個分組多列一批
const many: Scenario = {
  name: '畫面的列',
  procs: [
    { pid: 10, ppid: 1, comm: CHROME, mem: '3G' },
    ...Array.from({ length: 20 }, (_, i) => ({ pid: 1000 + i, ppid: 10, comm: CHROME_HELPER, mem: `${100 - i}M`, etime: `${i}-01:00:00` })),
    { pid: 100, ppid: 1, comm: CLAUDE, mem: '2G', tty: 'ttys001', etime: '02:00:00' },
    { pid: 101, ppid: 100, comm: 'node', mem: '500M', args: '/Users/me/.local/bin/node /Users/me/mcp/server.js' },
    { pid: 200, ppid: 1, comm: CLAUDE, mem: '700M', etime: '3-00:00:00' },
    { pid: 300, ppid: 1, comm: 'node', mem: '400M', args: 'node /Users/me/x/bench.cjs', etime: '5-00:00:00' },
  ],
  extra: { sessions: [meta(100, { status: 'busy' }), meta(200, { status: 'waiting', updatedAt: NOW - 9 * DAY })] },
};
const manySnap = snapOf(many);
const allOpen = new Set(['group:Google Chrome', 'group:Claude Code', 'session:100', 'session:200', 'group:其他']);
const rowsOf = (expanded: Set<string>, pages: Map<string, number>) =>
  buildRows(manySnap, expanded, pages).map((r) => (r.kind === 'spacer' ? { id: r.id, kind: r.kind } : { id: r.id, kind: r.kind, ...describe(r) }));
write('rows.json', {
  scenario: many,
  cases: [
    { expanded: [], pages: {}, rows: rowsOf(new Set(), new Map()) },
    { expanded: [...allOpen], pages: {}, rows: rowsOf(allOpen, new Map()) },
    { expanded: [...allOpen], pages: { 'group:Google Chrome': 1 }, rows: rowsOf(allOpen, new Map([['group:Google Chrome', 1]])) },
  ],
  baseline: Object.fromEntries(baselineOf(manySnap)),
});

// 4. 格式化與長條
const mems = [0, 0.4, 1, 99.5, 512, 1023.4, 1024, 1536, 10240.7];
const ages = [0, 59, 60, 3599, 3600, 86399, 86400, 7 * 86400 + 5];
write('format.json', {
  fmtMem: mems.map((m) => [m, fmtMem(m)]),
  fmtAgeShort: ages.map((s) => [s, fmtAgeShort(s)]),
  shortPath: [
    ['/Users/me/x', '/Users/me', shortPath('/Users/me/x', '/Users/me')],
    ['/tmp/x', '/Users/me', shortPath('/tmp/x', '/Users/me')],
    ['/Users/me/x', '', shortPath('/Users/me/x', '')],
  ],
  barOf: [[0, 100, 10], [1, 100, 10], [50, 100, 10], [100, 100, 10], [33, 100, 7], [200, 100, 10], [5, 0, 10], [5, 10, 0]].map(([m, max, w]) => [m, max, w, barOf(m!, max!, w!)]),
  pctOf: [[0, 100], [0.2, 100], [1, 100], [33.4, 100], [50, 0]].map(([m, t]) => [m, t, pctOf(m!, t!)]),
  barWidth: [60, 79, 80, 100, 120, 140, 200].map((c) => [c, barWidth(c)]),
  deltaLabel: [
    ['a', 100, { a: 100 }, 50],
    ['a', 200, { a: 100 }, 50],
    ['a', 120, { a: 100 }, 50],
    ['a', 0, { a: 2000 }, 50],
    ['b', 10, { a: 100 }, 50],
  ].map(([id, mem, base, min]) => [id, mem, base, min, deltaLabel(id as string, mem as number, new Map(Object.entries(base as object)), min as number)]),
});

// 5. agent 介面：stdout、stderr、結束碼
const agentSnap: Scenario = {
  name: 'agent',
  procs: [
    { pid: 100, ppid: 1, comm: CLAUDE, mem: '1.5G', tty: 'ttys001' },
    { pid: 101, ppid: 100, comm: 'node', mem: '600M' },
    { pid: 10, ppid: 1, comm: CHROME, mem: '500M' },
    { pid: 11, ppid: 10, comm: CHROME, mem: '100M' },
    { pid: 30, ppid: 1, comm: '/opt/homebrew/bin/node', mem: '200M' },
    { pid: 40, ppid: 1, comm: '/bin/zsh', mem: '5M', uid: 0 },
  ],
  extra: { sessions: [meta(100, { updatedAt: NOW - 5 * DAY })], colima: { running: true, lastAccessMs: NOW - 3600_000, nginxContainer: 'web-nginx-1' } },
};
interface AgentCase {
  argv: string[];
  selfPid?: number;
  terminate?: { pid: number; error: string }[];
  transcript?: string;
}
const cases: AgentCase[] = [
  { argv: ['--help'] },
  { argv: ['-h'] },
  { argv: ['help'] },
  { argv: ['snapshot'] },
  { argv: ['kill', '10'] },
  { argv: ['kill', 'orphan:30', '--yes'] },
  { argv: ['kill', '100', '--yes'] },
  { argv: ['kill', '100', '--yes', '--force'] },
  { argv: ['kill', '100', '--force'] },
  { argv: ['kill', '40', '--yes'] },
  { argv: ['kill', '30', '--yes'], selfPid: 30 },
  { argv: ['kill', '30', '--yes'], terminate: [{ pid: 30, error: 'EPERM' }] },
  { argv: ['kill', '12345'] },
  { argv: ['kill', 'idle-session:100', '10'] },
  { argv: ['kill'] },
  { argv: ['kill', '0', '--yes', '--force'] },
  { argv: ['kill', '1', '0'] },
  { argv: ['kill', '30', '--yse'] },
  { argv: ['kill', '30', '-y'] },
  { argv: ['kill', '--yes=1', '30'] },
  { argv: ['kill', 'orphan:999'] },
  { argv: ['snapshot', '--bogus'] },
  { argv: ['snapshot', 'extra'] },
  { argv: ['transcript', '101'] },
  { argv: ['transcript', '101'], transcript: '找不到對話紀錄：/x.jsonl' },
  { argv: ['transcript', '10'] },
  { argv: ['transcript', '1e2'] },
  { argv: ['transcript', '0x64'] },
  { argv: ['transcript'] },
  { argv: ['transcript', '101', '102'] },
  { argv: ['colima-stop'] },
  { argv: ['colima-stop', '--yes'] },
  { argv: ['colima-stop', '--yes', '--force'] },
  { argv: ['nope'] },
  { argv: ['--yes'] },
];
const results = [];
for (const c of cases) {
  const deps: Deps = {
    collect: async () => snapOf(agentSnap),
    terminate: async () => c.terminate ?? [],
    colimaStop: async () => 'done',
    readTranscript: async () => c.transcript ?? [{ role: '你' as const, at: '2026-11-02 06:15', text: 'hi' }],
    uid: ME,
    selfPid: c.selfPid ?? 9999,
  };
  let stdout = '';
  let stderr = '';
  const code = await runAgent(c.argv, deps, { stdout: (s) => (stdout += s), stderr: (s) => (stderr += s) });
  results.push({ ...c, code, stdout, stderr });
}
write('agent.json', { scenario: agentSnap, cases: results });
