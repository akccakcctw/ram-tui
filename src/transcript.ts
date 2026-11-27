// 讀 Claude session 的對話紀錄，取最後幾則使用者與 Claude 的文字。

import { open, stat } from 'node:fs/promises';
import { join } from 'node:path';

export interface Message {
  role: '你' | 'Claude';
  at: string;
  text: string;
}

/** ~/.claude/projects/{cwd 的 / 與 . 換成 -}/{sessionId}.jsonl */
export function transcriptPath(home: string, cwd: string, sessionId: string): string {
  return join(home, '.claude', 'projects', cwd.replace(/[/.]/g, '-'), `${sessionId}.jsonl`);
}

/** jsonl 文字 → 最後 n 則訊息。讀不懂的行略過。 */
export function lastMessages(jsonl: string, n: number): Message[] {
  const out: Message[] = [];
  for (const line of jsonl.split('\n')) {
    let o: { type?: string; timestamp?: string; isMeta?: boolean; message?: { content?: unknown } };
    try {
      o = JSON.parse(line);
    } catch {
      continue;
    }
    if (o.type !== 'user' && o.type !== 'assistant') continue;
    // isMeta 是工具注入的（skill 內文、fork 通知…），type 是 user 但不是人打的字。
    if (o.isMeta) continue;
    const text = textOf(o.message?.content).trim();
    // 工具結果、系統注入（<system-reminder> 之類）不是人寫的話。
    if (!text || text.startsWith('<')) continue;
    out.push({ role: o.type === 'user' ? '你' : 'Claude', at: (o.timestamp ?? '').slice(0, 16).replace('T', ' '), text });
  }
  return out.slice(-n);
}

/**
 * session 在做什麼：最新的 ai-title；沒有就用最後一則使用者寫的話（截短）；都沒有回 undefined。
 * jsonl 通常是 readTail 讀回來的尾巴。
 */
export function sessionTitle(jsonl: string, maxLen = 40): string | undefined {
  let title: string | undefined;
  for (const line of jsonl.split('\n')) {
    if (!line.includes('"ai-title"')) continue;
    try {
      const o = JSON.parse(line) as { type?: string; aiTitle?: unknown };
      if (o.type === 'ai-title' && typeof o.aiTitle === 'string' && o.aiTitle.trim()) title = o.aiTitle.trim();
    } catch {
      // 讀不懂的行略過
    }
  }
  if (title) return title;
  const lastUser = lastMessages(jsonl, Number.MAX_SAFE_INTEGER).filter((m) => m.role === '你').at(-1);
  if (!lastUser) return undefined;
  const oneLine = lastUser.text.replace(/\s+/g, ' ');
  return oneLine.length > maxLen ? `${oneLine.slice(0, maxLen - 1)}…` : oneLine;
}

function textOf(content: unknown): string {
  if (typeof content === 'string') return content;
  if (!Array.isArray(content)) return '';
  return content
    .filter((c): c is { type: string; text: string } => c?.type === 'text' && typeof c.text === 'string')
    .map((c) => c.text)
    .join('\n');
}

/** 紀錄可能有幾十 MB，只讀尾巴。找不到檔案回 undefined。 */
export async function readTail(path: string, bytes = 4 * 1024 * 1024): Promise<string | undefined> {
  try {
    const { size } = await stat(path);
    const fh = await open(path, 'r');
    try {
      const start = Math.max(0, size - bytes);
      const buf = Buffer.alloc(size - start);
      await fh.read(buf, 0, buf.length, start);
      const text = buf.toString('utf8');
      // 從中間切開的第一行不完整，丟掉。
      return start > 0 ? text.slice(text.indexOf('\n') + 1) : text;
    } finally {
      await fh.close();
    }
  } catch {
    return undefined;
  }
}
