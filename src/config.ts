// 預設門檻與規則。使用者在 ~/.config/ram-tui/config.json 寫的會疊上來（見 README）。

import { readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

export interface AppRule {
  /** 分組名稱 */
  name: string;
  /** 對 ps 的 comm（完整路徑）比對 */
  match: RegExp;
}

export const defaults = {
  /** 一次要結束的行程超過這個數、或合計超過 bigKillMb，要按大寫 Y 才送 */
  bigKillProcs: 10,
  bigKillMb: 1024,

  /** 每幾秒自動重量一次；0 是關掉 */
  refreshSeconds: 10,

  /** 跟開啟時相比，變化小於這個 MB 數不顯示 */
  deltaMinMb: 50,

  /** 讀 session 標題時只讀對話紀錄最後這麼多 bytes */
  titleTailBytes: 256 * 1024,

  /** Claude session 閒置超過幾天算可釋放 */
  idleSessionDays: 3,

  /** colima 在跑、存取紀錄超過幾小時沒動算可釋放 */
  colimaIdleHours: 6,

  /**
   * 哪個 container 的 /var/log/nginx/*access*.log 代表「colima 有人在用」，比對 docker ps 的名稱。
   * 沒有符合的 container 就不判定 colima。
   */
  colimaAccessContainer: /nginx/,

  /**
   * 上層已不在（ppid = 1）時，哪些行程算孤兒。比對 comm 的完整路徑。
   * pnpm、bun、yarn berry 這類獨立執行檔的包裝行程也算：dev server 常常是 `pnpm exec …` 帶起來的，留下來的是整棵樹。
   * （npm、npx、yarn classic 是 node 腳本，comm 就是 node，上一條已經涵蓋。）
   */
  orphanMatch: [
    /(^|\/)node$/,
    /(^|\/)[Pp]ython[\d.]*$/,
    /(^|\/)(pnpm|npm|npx|yarn|bun|bunx)$/,
    /ms-playwright/,
    /chrome-headless/,
  ] as RegExp[],

  /** 命令列（args）符合這些就不算孤兒：某個 app 自己帶起來、刻意常駐的服務（ppid 也是 1） */
  orphanIgnore: [/\/Applications\/[^/]+\.app\//] as RegExp[],

  /** 孤兒連同子孫小於這個 MB 數就不列（瀏覽器的 crashpad 之類），免得清單被雜訊淹掉 */
  orphanMinMb: 20,

  /**
   * 分組規則，依序比對，先中先贏。
   * Claude Code 不在這裡：它看的是行程樹（自己或上層是 claude），不是名字。
   * 沒有任何規則命中時，用路徑裡的 .app 名稱分組；連 .app 都沒有就歸「其他」。
   */
  appRules: [
    { name: 'Docker VM', match: /Virtualization\.VirtualMachine|(^|\/)limactl$|(^|\/)colima$/ },
    { name: 'whisper-server', match: /(^|\/)whisper-server$/ },
  ] as AppRule[],

  /** 合計小於這個 MB 數的分組併進「其他」，免得清單被幾十個小 app 撐長 */
  minGroupMb: 100,

  /** 展開一般分組時最多列幾個行程 */
  maxProcsPerGroup: 15,

  /** s 顯示最後幾則對話 */
  transcriptMessages: 6,
};

export type Config = typeof defaults;

/** 數字欄位：是否要整數、最小值 */
const NUMBER_RULES = {
  bigKillProcs: { int: true, min: 1 },
  bigKillMb: { int: false, min: 0 },
  refreshSeconds: { int: false, min: 0 },
  deltaMinMb: { int: false, min: 0 },
  titleTailBytes: { int: true, min: 1024 },
  idleSessionDays: { int: false, min: 0 },
  colimaIdleHours: { int: false, min: 0 },
  orphanMinMb: { int: false, min: 0 },
  minGroupMb: { int: false, min: 0 },
  maxProcsPerGroup: { int: true, min: 1 },
  transcriptMessages: { int: true, min: 1 },
} as const;
const NUMBER_KEYS = Object.keys(NUMBER_RULES) as (keyof typeof NUMBER_RULES)[];

/**
 * 把使用者設定疊到 base 上。regex 用字串寫。
 * orphanMatch、orphanIgnore、appRules 是加在預設之後（appRules 加在前面，因為先中先贏），不是取代。
 * 有錯直接丟出，訊息說出是哪個欄位：設定寫錯時默默用預設值，會讓人以為規則有生效。
 */
export function mergeConfig(base: Config, user: unknown): Config {
  if (user === null || typeof user !== 'object' || Array.isArray(user)) throw new Error('設定檔最外層要是物件');
  const u = user as Record<string, unknown>;
  const out: Config = { ...base };
  const known = new Set<string>([...NUMBER_KEYS, 'colimaAccessContainer', 'orphanMatch', 'orphanIgnore', 'appRules']);
  for (const key of Object.keys(u)) if (!known.has(key)) throw new Error(`不認得的欄位 ${key}`);

  for (const key of NUMBER_KEYS) {
    if (!(key in u)) continue;
    const v = u[key];
    const { int, min } = NUMBER_RULES[key];
    if (typeof v !== 'number' || !Number.isFinite(v) || v < min || (int && !Number.isInteger(v))) {
      throw new Error(`${key} 要是 ${min} 以上的${int ? '整數' : '數字'}`);
    }
    // 0 是關掉自動刷新；開著的話至少 1 秒，免得 top 一直跑
    if (key === 'refreshSeconds' && v > 0 && v < 1) throw new Error('refreshSeconds 要是 0（關掉）或 1 以上');
    out[key] = v;
  }
  if ('colimaAccessContainer' in u) out.colimaAccessContainer = toRegExp(u.colimaAccessContainer, 'colimaAccessContainer');
  if ('orphanMatch' in u) out.orphanMatch = [...base.orphanMatch, ...toRegExps(u.orphanMatch, 'orphanMatch')];
  if ('orphanIgnore' in u) out.orphanIgnore = [...base.orphanIgnore, ...toRegExps(u.orphanIgnore, 'orphanIgnore')];
  if ('appRules' in u) {
    if (!Array.isArray(u.appRules)) throw new Error('appRules 要是陣列');
    const rules = u.appRules.map((r, i) => {
      const rule = r as { name?: unknown; match?: unknown };
      if (typeof rule?.name !== 'string' || !rule.name) throw new Error(`appRules[${i}].name 要是字串`);
      return { name: rule.name, match: toRegExp(rule.match, `appRules[${i}].match`) };
    });
    out.appRules = [...rules, ...base.appRules];
  }
  return out;
}

function toRegExp(v: unknown, field: string): RegExp {
  if (typeof v !== 'string') throw new Error(`${field} 要是 regex 字串`);
  try {
    return new RegExp(v);
  } catch {
    throw new Error(`${field} 不是合法的 regex：${v}`);
  }
}

function toRegExps(v: unknown, field: string): RegExp[] {
  if (!Array.isArray(v)) throw new Error(`${field} 要是 regex 字串的陣列`);
  return v.map((s, i) => toRegExp(s, `${field}[${i}]`));
}

/** RAM_TUI_CONFIG 指定的檔，否則 $XDG_CONFIG_HOME/ram-tui/config.json，否則 ~/.config/ram-tui/config.json */
export function configPath(env: NodeJS.ProcessEnv = process.env): string {
  if (env.RAM_TUI_CONFIG) return env.RAM_TUI_CONFIG;
  return join(env.XDG_CONFIG_HOME || join(homedir(), '.config'), 'ram-tui', 'config.json');
}

function load(): Config {
  const path = configPath();
  try {
    return mergeConfig(defaults, JSON.parse(readFileSync(path, 'utf8')));
  } catch (e) {
    // 預設位置沒有設定檔是常態；RAM_TUI_CONFIG 指到不存在的檔、讀不到、格式錯都要講出來
    if ((e as NodeJS.ErrnoException).code === 'ENOENT' && !process.env.RAM_TUI_CONFIG) return defaults;
    process.stderr.write(`ram-tui: ${path}：${(e as Error).message}\n`);
    process.exit(2);
  }
}

export const config: Config = load();
