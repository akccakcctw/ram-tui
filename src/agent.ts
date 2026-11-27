// 給 AI agent 或腳本用的非互動介面：量測、結束、看對話都印 JSON 到 stdout，不開畫面。
// 跟 TUI 走同一套 collect／planKill／terminate，保護規則一樣（不碰別人的行程、自己與上層）。

import { config } from './config';
import { needsStrongConfirm, planKill } from './guard';
import type { ClaudeSession, Snapshot } from './types';
import type { Deps } from './ui/App';

export const HELP = `ram-tui — 依 app 分組看 RAM 用量、標出可釋放的行程（macOS）

用法
  ram-tui                          開互動畫面（按 ? 看按鍵）
  ram-tui snapshot                 量一次，印 JSON：總量、可釋放清單、各分組與 Claude session
  ram-tui kill <目標>...           印出會結束哪些行程（JSON），不送訊號
  ram-tui kill <目標>... --yes     真的送 SIGTERM（整棵行程樹）
  ram-tui transcript <pid>         Claude session 最後幾則對話（JSON）；pid 是 session 裡任一行程
  ram-tui colima-stop --yes        colima stop
  ram-tui --help                   這個說明

給 AI agent
  除了不帶參數的互動畫面，其他指令都不開畫面，結果以 JSON 印到 stdout，錯誤印到 stderr。
  建議流程：snapshot → 挑 reclaimable 裡的 id 或 pid → kill（先不加 --yes 看計畫）→ kill --yes。
  advisory: true 的項目只是提醒，不代表能關，先問使用者。

  <目標> 可以是 pid，或 snapshot 裡 reclaimable[].id（例如 orphan:123、idle-session:456）。
  pid 0、1 不接受（結束碼 2）。結束一個目標會連它的子孫一起結束。下列行程一律跳過，列在 skipped：
  別的使用者的、ram-tui 自己與它的上層（呼叫它的 shell、agent 所在的 Claude session）。
  一次超過 ${config.bigKillProcs} 個行程或 ${config.bigKillMb} MB 時，--yes 之外還要加 --force。

  名稱以 Mb 結尾的欄位單位是 MB（top 的 footprint，含壓縮與 swap）；physMem、swap 是 top／sysctl 的原始字串。
  只認得上面列出的參數，其他的（包括拼錯的）一律回結束碼 2。

結束碼
  0  成功（kill 不加 --yes 時只印計畫，也是 0）
  1  執行失敗（量測失敗、有行程沒送出去…）
  2  參數錯誤、找不到目標
  3  需要確認：kill／colima-stop 少了 --yes 或 --force
`;

type Out = { stdout: (s: string) => void; stderr: (s: string) => void };

const mb = (n: number) => Math.round(n);

function sessionJson(s: ClaudeSession) {
  return {
    rootPid: s.rootPid,
    pids: s.pids,
    memMb: mb(s.mem),
    status: s.status,
    cwd: s.cwd,
    title: s.title ?? null,
    sessionId: s.meta?.sessionId ?? null,
    background: s.background,
    tty: s.tty,
    etimeSec: s.etimeSec,
  };
}

export function snapshotJson(snap: Snapshot) {
  return {
    at: new Date(snap.at).toISOString(),
    totalMb: mb(snap.total),
    physMem: snap.physMem ?? null,
    swap: snap.swap ?? null,
    reclaimable: snap.reclaimable.map((r) => ({
      id: r.id,
      kind: r.kind,
      title: r.title,
      reason: r.reason,
      memMb: mb(r.mem),
      pids: r.pids,
      action: r.action,
      advisory: r.advisory ?? false,
    })),
    groups: snap.groups.map((g) => ({
      name: g.name,
      memMb: mb(g.mem),
      ...(g.sessions ? { sessions: g.sessions.map(sessionJson) } : {}),
      procs: g.procs.map((p) => ({ pid: p.pid, ppid: p.ppid, comm: p.comm, memMb: mb(p.mem), etimeSec: p.etimeSec })),
    })),
    colima: snap.colima,
  };
}

const json = (v: unknown) => `${JSON.stringify(v, null, 2)}\n`;

/** 回傳結束碼。argv 不含 node 與腳本路徑。 */
export async function runAgent(argv: string[], deps: Deps, out: Out): Promise<number> {
  const flags = new Set(argv.filter((a) => a.startsWith('-')));
  const [cmd, ...rest] = argv.filter((a) => !a.startsWith('-'));
  const usage = (msg: string) => {
    out.stderr(`${msg}\n用 ram-tui --help 看用法\n`);
    return 2;
  };

  if (flags.has('--help') || flags.has('-h') || cmd === 'help') {
    out.stdout(HELP);
    return 0;
  }
  // 拼錯的 --yes 不能悄悄變成只印計畫：只看結束碼的 agent 會以為已經送了。
  const allowed = new Set(cmd === 'kill' ? ['--yes', '--force'] : cmd === 'colima-stop' ? ['--yes'] : []);
  const unknown = [...flags].filter((f) => !allowed.has(f));
  if (cmd && unknown.length) return usage(`${cmd} 不認得的參數：${unknown.join(' ')}`);
  const maxArgs: Record<string, number> = { snapshot: 0, transcript: 1, 'colima-stop': 0 };
  if (cmd !== undefined && cmd in maxArgs && rest.length > maxArgs[cmd]!) {
    return usage(`${cmd} 多了參數：${rest.slice(maxArgs[cmd]).join(' ')}`);
  }

  try {
    switch (cmd) {
      case 'snapshot': {
        out.stdout(json(snapshotJson(await deps.collect())));
        return 0;
      }

      case 'kill': {
        if (!rest.length) return usage('kill 要給至少一個 pid 或 reclaimable id');
        // pid 1 是 launchd：它本身會被跳過，但子孫就是你所有的行程。
        const low = rest.filter((t) => /^\d+$/.test(t) && Number(t) <= 1);
        if (low.length) return usage(`不接受 pid ${low.join('、')}：它底下是整台機器的行程`);
        const snap = await deps.collect();
        const pids: number[] = [];
        for (const t of rest) {
          if (/^\d+$/.test(t)) {
            pids.push(Number(t));
            continue;
          }
          const item = snap.reclaimable.find((r) => r.id === t);
          if (!item) return usage(`找不到 ${t}：不是 pid，也不在這次 snapshot 的 reclaimable 裡`);
          if (item.action === 'colima-stop') return usage(`${t} 要用 ram-tui colima-stop --yes`);
          pids.push(...item.pids);
        }
        const plan = planKill(pids, snap.procs, snap.children, { uid: deps.uid, selfPid: deps.selfPid });
        const needsForce = needsStrongConfirm(plan, config);
        const report = {
          targets: plan.targets.map((p) => ({ pid: p.pid, comm: p.comm, memMb: mb(p.mem) })),
          skipped: plan.skipped,
          memMb: mb(plan.mem),
          needsForce,
          sent: false,
          failed: [] as { pid: number; error: string }[],
        };
        if (!plan.targets.length) {
          out.stdout(json(report));
          out.stderr('沒有可以結束的行程（見 skipped）\n');
          return 2;
        }
        if (!flags.has('--yes') || (needsForce && !flags.has('--force'))) {
          out.stdout(json(report));
          if (flags.has('--yes')) {
            out.stderr(`超過 ${config.bigKillProcs} 個行程或 ${config.bigKillMb} MB，要加 --force\n`);
            return 3;
          }
          return 0;
        }
        report.failed = await deps.terminate(plan.targets);
        report.sent = true;
        out.stdout(json(report));
        return report.failed.length ? 1 : 0;
      }

      case 'transcript': {
        const pid = /^\d+$/.test(rest[0] ?? '') ? Number(rest[0]) : NaN;
        if (Number.isNaN(pid)) return usage('transcript 要給 session 裡任一行程的 pid');
        const snap = await deps.collect();
        const sessions = snap.groups.flatMap((g) => g.sessions ?? []);
        const session = sessions.find((s) => s.rootPid === pid || s.pids.includes(pid));
        if (!session) return usage(`pid ${pid} 不在任何 Claude session 裡`);
        const result = await deps.readTranscript(session);
        if (typeof result === 'string') {
          out.stderr(`${result}\n`);
          return 1;
        }
        out.stdout(json({ session: sessionJson(session), messages: result }));
        return 0;
      }

      case 'colima-stop': {
        if (!flags.has('--yes')) {
          out.stderr('colima stop 要加 --yes\n');
          return 3;
        }
        out.stdout(json({ result: await deps.colimaStop() }));
        return 0;
      }

      default:
        return usage(`不認得的指令：${cmd}`);
    }
  } catch (e) {
    out.stderr(`${e instanceof Error ? e.message : String(e)}\n`);
    return 1;
  }
}
