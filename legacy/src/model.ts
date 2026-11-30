// 把量到的原始資料整理成畫面要的樣子：行程樹、依 app 分組、Claude 依 session 分組。純函式。

import type { Config } from './config';
import { parseLaunchctlList, parsePsArgs, parsePsComm, parseSwap, parseTop } from './parse';
import type { ClaudeSession, ColimaInfo, Group, Proc, SessionMeta, Snapshot } from './types';
import { detectReclaimable } from './detect';
export { descendants } from './tree';

export const CLAUDE_GROUP = 'Claude Code';
export const OTHER_GROUP = '其他';

export interface RawInput {
  top: string;
  psComm: string;
  psArgs: string;
  swap: string;
  sessions: SessionMeta[];
  colima: ColimaInfo;
  now: number;
  /** 目前使用者的 uid，判定孤兒只看自己的行程 */
  uid: number;
  /** sessionId → 標題 */
  titles?: Map<string, string>;
  /** `launchctl list` 的原始輸出；這些 pid 是刻意常駐的服務，不算孤兒 */
  launchctl?: string;
}

/** Claude Code CLI 本體：`claude`、~/.local/share/claude/versions/x、ClaudeCode.app 的 claude */
export function isClaudeCli(comm: string): boolean {
  return /(^|\/)claude$/.test(comm) || comm.includes('/.local/share/claude/');
}

/** 不靠 Claude 規則的分組名稱 */
export function appOf(comm: string, rules: Config['appRules']): string {
  for (const rule of rules) if (rule.match.test(comm)) return rule.name;
  const bundle = /\/([^/]+)\.app\//.exec(comm);
  if (bundle) return bundle[1]!;
  return OTHER_GROUP;
}

/** 回傳最上層的 claude 祖先（session 的根），不在任何 session 底下就是 undefined */
function makeClaudeRootOf(procs: Map<number, Proc>) {
  const cache = new Map<number, number | undefined>();
  return function claudeRootOf(pid: number): number | undefined {
    if (cache.has(pid)) return cache.get(pid);
    let root: number | undefined;
    const seen = new Set<number>();
    let cur = procs.get(pid);
    while (cur && cur.pid > 1 && !seen.has(cur.pid)) {
      seen.add(cur.pid);
      if (isClaudeCli(cur.comm)) root = cur.pid;
      cur = procs.get(cur.ppid);
    }
    cache.set(pid, root);
    return root;
  };
}

export function buildSnapshot(input: RawInput, config: Config): Snapshot {
  const top = parseTop(input.top);
  const args = parsePsArgs(input.psArgs);
  const procs = new Map<number, Proc>();

  for (const row of parsePsComm(input.psComm)) {
    procs.set(row.pid, { ...row, args: args.get(row.pid) ?? '', mem: top.mem.get(row.pid) ?? 0 });
  }
  // top 有、ps 已經消失的行程：用量照算，歸「其他」，不讓畫面出錯。
  for (const [pid, mem] of top.mem) {
    if (!procs.has(pid)) {
      procs.set(pid, { pid, ppid: 0, uid: -1, etimeSec: 0, tty: '??', comm: `(pid ${pid} 已結束)`, args: '', mem });
    }
  }

  const children = new Map<number, number[]>();
  for (const p of procs.values()) {
    if (!procs.has(p.ppid)) continue;
    const list = children.get(p.ppid) ?? [];
    list.push(p.pid);
    children.set(p.ppid, list);
  }

  const claudeRootOf = makeClaudeRootOf(procs);
  const byGroup = new Map<string, Proc[]>();
  const bySession = new Map<number, Proc[]>();
  for (const p of procs.values()) {
    const root = claudeRootOf(p.pid);
    const name = root !== undefined ? CLAUDE_GROUP : appOf(p.comm, config.appRules);
    if (root !== undefined) {
      const list = bySession.get(root) ?? [];
      list.push(p);
      bySession.set(root, list);
    }
    const list = byGroup.get(name) ?? [];
    list.push(p);
    byGroup.set(name, list);
  }

  // 小分組併進「其他」。Claude Code 例外：它是依行程樹判定的，併進去就看不到 session 了。
  for (const [name, list] of [...byGroup]) {
    if (name === OTHER_GROUP || name === CLAUDE_GROUP) continue;
    if (sum(list.map((p) => p.mem)) >= config.minGroupMb) continue;
    byGroup.delete(name);
    byGroup.set(OTHER_GROUP, [...(byGroup.get(OTHER_GROUP) ?? []), ...list]);
  }

  const metaByPid = new Map(input.sessions.map((m) => [m.pid, m]));
  const sessions: ClaudeSession[] = [...bySession].map(([rootPid, list]) => {
    const root = procs.get(rootPid)!;
    // 背景 session 的 json 記的是子行程那個 claude 的 pid，所以整棵樹都找一遍。
    const meta = list.map((p) => metaByPid.get(p.pid)).find((m) => m !== undefined);
    return {
      rootPid,
      pids: list.map((p) => p.pid),
      mem: sum(list.map((p) => p.mem)),
      tty: root.tty,
      background: root.tty === '??',
      etimeSec: root.etimeSec,
      meta,
      status: meta?.status ?? '未知',
      cwd: meta?.cwd ?? '?',
      title: meta?.sessionId ? input.titles?.get(meta.sessionId) : undefined,
    };
  });
  sessions.sort((a, b) => b.mem - a.mem);

  const groups: Group[] = [...byGroup].map(([name, list]) => ({
    name,
    mem: sum(list.map((p) => p.mem)),
    pids: list.map((p) => p.pid),
    procs: [...list].sort((a, b) => b.mem - a.mem),
    sessions: name === CLAUDE_GROUP ? sessions : undefined,
  }));
  groups.sort((a, b) => b.mem - a.mem);

  const snapshot: Snapshot = {
    at: input.now,
    procs,
    children,
    groups,
    total: sum([...procs.values()].map((p) => p.mem)),
    physMem: top.physMem,
    swap: parseSwap(input.swap),
    reclaimable: [],
    colima: input.colima,
  };
  snapshot.reclaimable = detectReclaimable(snapshot, sessions, claudeRootOf, config, input.uid, parseLaunchctlList(input.launchctl ?? ''));
  return snapshot;
}

function sum(values: number[]): number {
  return values.reduce((a, b) => a + b, 0);
}
