export interface Proc {
  pid: number;
  ppid: number;
  uid: number;
  etimeSec: number;
  /** ps 的 tty；背景行程是 ?? */
  tty: string;
  /** 執行檔完整路徑 */
  comm: string;
  /** 完整命令列，拿不到時是空字串 */
  args: string;
  /** footprint，MB（含壓縮與 swap） */
  mem: number;
}

/** ~/.claude/sessions/{pid}.json 裡用得到的欄位 */
export interface SessionMeta {
  pid: number;
  sessionId?: string;
  cwd?: string;
  status?: string;
  updatedAt?: number;
  name?: string;
}

export interface ClaudeSession {
  rootPid: number;
  pids: number[];
  mem: number;
  tty: string;
  background: boolean;
  etimeSec: number;
  meta?: SessionMeta;
  /** idle／busy／waiting…，讀不到是「未知」 */
  status: string;
  cwd: string;
  /** 對話紀錄裡最新的 ai-title，或最後一則使用者的話；拿不到是 undefined */
  title?: string;
}

export interface Group {
  name: string;
  mem: number;
  pids: number[];
  /** 依用量由大到小 */
  procs: Proc[];
  sessions?: ClaudeSession[];
}

export interface Reclaimable {
  id: string;
  kind: 'idle-session' | 'orphan' | 'colima' | 'whisper';
  title: string;
  reason: string;
  mem: number;
  pids: number[];
  action: 'kill' | 'colima-stop';
  /** 只提醒，不判定可釋放（例如 whisper-server：工具不知道你有沒有在開會） */
  advisory?: boolean;
  /** idle-session 帶著它，s 可以看對話 */
  session?: ClaudeSession;
}

export interface ColimaInfo {
  running: boolean;
  /** 最新的 nginx access log 修改時間（ms）；量不到是 undefined */
  lastAccessMs?: number;
  nginxContainer?: string;
}

export interface Snapshot {
  at: number;
  procs: Map<number, Proc>;
  children: Map<number, number[]>;
  groups: Group[];
  /** 全部行程 footprint 加總，MB */
  total: number;
  physMem?: string;
  swap?: string;
  reclaimable: Reclaimable[];
  colima: ColimaInfo;
}
