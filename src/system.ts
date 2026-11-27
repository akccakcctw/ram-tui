// 所有碰到這台機器的動作都在這裡：量測、結束行程、停 colima、讀對話紀錄。

import { execFile } from 'node:child_process';
import { readdir, readFile, stat } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { config } from './config';
import { buildSnapshot } from './model';
import { parsePsComm, parseSessionMeta } from './parse';
import { lastMessages, readTail, sessionTitle, transcriptPath, type Message } from './transcript';
import type { ClaudeSession, ColimaInfo, Proc, SessionMeta, Snapshot } from './types';

const run = promisify(execFile);

async function sh(cmd: string, args: string[], timeout = 15_000): Promise<string> {
  const { stdout } = await run(cmd, args, { timeout, maxBuffer: 32 * 1024 * 1024 });
  return stdout;
}

async function readSessions(): Promise<SessionMeta[]> {
  const dir = join(homedir(), '.claude', 'sessions');
  let files: string[];
  try {
    files = (await readdir(dir)).filter((f) => f.endsWith('.json'));
  } catch {
    return [];
  }
  const metas = await Promise.all(
    files.map(async (f) => parseSessionMeta(await readFile(join(dir, f), 'utf8').catch(() => ''))),
  );
  return metas.filter((m): m is SessionMeta => m !== undefined);
}

async function readColima(): Promise<ColimaInfo> {
  try {
    const list = await sh('colima', ['list', '-j'], 5_000);
    const running = list.split('\n').some((l) => /"status"\s*:\s*"Running"/.test(l));
    if (!running) return { running: false };
    const names = (await sh('docker', ['ps', '--format', '{{.Names}}'], 5_000)).split('\n');
    const nginx = names.find((n) => config.colimaAccessContainer.test(n));
    if (!nginx) return { running: true };
    const out = await sh('docker', [
      'exec', nginx, 'sh', '-c',
      'stat -c %Y $(ls -t /var/log/nginx/*access*.log 2>/dev/null | head -1)',
    ], 5_000);
    const sec = Number(out.trim());
    return { running: true, nginxContainer: nginx, lastAccessMs: Number.isFinite(sec) && sec > 0 ? sec * 1000 : undefined };
  } catch {
    // 沒裝 colima／docker、VM 正在開關：當作量不到，不判定。
    return { running: false };
  }
}

// 對話紀錄沒變大就不重讀：自動重量每 10 秒一次，十幾個 session 不需要每次都讀。
const titleCache = new Map<string, { size: number; title?: string }>();

async function readTitles(sessions: SessionMeta[]): Promise<Map<string, string>> {
  const titles = new Map<string, string>();
  await Promise.all(
    sessions.map(async (m) => {
      if (!m.sessionId || !m.cwd) return;
      const path = transcriptPath(homedir(), m.cwd, m.sessionId);
      const size = await stat(path).then((s) => s.size).catch(() => undefined);
      if (size === undefined) return;
      let entry = titleCache.get(path);
      if (!entry || entry.size !== size) {
        const tail = await readTail(path, config.titleTailBytes);
        entry = { size, title: tail ? sessionTitle(tail) : undefined };
        titleCache.set(path, entry);
      }
      if (entry.title) titles.set(m.sessionId, entry.title);
    }),
  );
  return titles;
}

export async function collect(): Promise<Snapshot> {
  const [top, psComm, psArgs, swap, sessions, colima, launchctl] = await Promise.all([
    sh('top', ['-l', '1', '-o', 'mem', '-n', '2000', '-stats', 'pid,mem,command']),
    sh('ps', ['-axww', '-o', 'pid=,ppid=,uid=,etime=,tty=,comm=']),
    sh('ps', ['-axww', '-o', 'pid=,args=']),
    sh('sysctl', ['vm.swapusage']).catch(() => ''),
    readSessions(),
    readColima(),
    sh('launchctl', ['list'], 5_000).catch(() => ''),
  ]);
  const titles = await readTitles(sessions);
  return buildSnapshot(
    { top, psComm, psArgs, swap, sessions, colima, launchctl, titles, now: Date.now(), uid: process.getuid?.() ?? -1 },
    config,
  );
}

/**
 * 只送 SIGTERM。送之前重新問一次 ps：從量測到按下 y 之間，pid 可能已經被別的行程重用，
 * 執行檔對不上的一律不送。回傳沒送出去的 pid 與原因。
 */
export async function terminate(targets: Proc[], waitMs = 3000): Promise<{ pid: number; error: string }[]> {
  const failed: { pid: number; error: string }[] = [];
  if (!targets.length) return failed;
  const now = new Map(
    // 其中任何一個 pid 已經不在，ps 就回非零，但其餘的照樣印在 stdout。
    parsePsComm(await sh('ps', ['-ww', '-o', 'pid=,ppid=,uid=,etime=,tty=,comm=', '-p', targets.map((t) => t.pid).join(',')])
      .catch((e: { stdout?: string }) => e.stdout ?? ''))
      .map((r) => [r.pid, r]),
  );
  for (const t of targets) {
    const cur = now.get(t.pid);
    if (!cur) continue; // 已經結束了
    if (cur.comm !== t.comm || cur.uid !== t.uid) {
      failed.push({ pid: t.pid, error: 'pid 已被別的行程使用，沒送' });
      continue;
    }
    try {
      process.kill(t.pid, 'SIGTERM');
    } catch (e) {
      const code = (e as NodeJS.ErrnoException).code;
      if (code !== 'ESRCH') failed.push({ pid: t.pid, error: code ?? String(e) });
    }
  }
  // 等送到的行程真的退出再回去，接著的刷新才不會量到還在收尾的舊行程。最多等 waitMs。
  const sent = targets.filter((t) => now.has(t.pid) && !failed.some((f) => f.pid === t.pid)).map((t) => t.pid);
  await waitExit(sent, waitMs);
  return failed;
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return (e as NodeJS.ErrnoException).code === 'EPERM';
  }
}

async function waitExit(pids: number[], waitMs: number): Promise<void> {
  const until = Date.now() + waitMs;
  while (pids.some(alive) && Date.now() < until) await new Promise((r) => setTimeout(r, 100));
}

export async function colimaStop(): Promise<string> {
  const { stdout, stderr } = await run('colima', ['stop'], { timeout: 180_000 });
  return (stdout + stderr).trim().split('\n').pop() ?? '';
}

export async function readTranscript(session: ClaudeSession): Promise<Message[] | string> {
  const { sessionId, cwd } = session.meta ?? {};
  if (!sessionId || !cwd) return '找不到這個 session 的 session 檔，不知道對話紀錄在哪';
  const path = transcriptPath(homedir(), cwd, sessionId);
  const text = await readTail(path);
  if (text === undefined) return `找不到對話紀錄：${path}`;
  const messages = lastMessages(text, config.transcriptMessages);
  return messages.length ? messages : `對話紀錄裡沒有文字訊息：${path}`;
}
