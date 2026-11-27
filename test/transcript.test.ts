import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { lastMessages, readTail, transcriptPath } from '../src/transcript';

const line = (o: unknown) => JSON.stringify(o);

describe('transcriptPath', () => {
  it('cwd 的 / 與 . 換成 -', () => {
    expect(transcriptPath('/Users/me', '/Users/jane.doe/code/my-app', 'abc')).toBe(
      '/Users/me/.claude/projects/-Users-jane-doe-code-my-app/abc.jsonl',
    );
  });
});

describe('lastMessages', () => {
  const jsonl = [
    line({ type: 'user', timestamp: '2026-11-02T06:11:00Z', message: { content: '你怎麼判斷的？' } }),
    line({ type: 'assistant', timestamp: '2026-11-02T06:12:00Z', message: { content: [{ type: 'text', text: '依據是 GSC' }, { type: 'tool_use', input: {} }] } }),
    line({ type: 'user', message: { content: [{ type: 'tool_result', content: 'x' }] } }),
    line({ type: 'user', message: { content: '<system-reminder>注入</system-reminder>' } }),
    line({ type: 'user', isMeta: true, message: { content: [{ type: 'text', text: 'Base directory for this skill: /x' }] } }),
    '{壞掉的一行',
    line({ type: 'summary', summary: '不是對話' }),
    line({ type: 'user', timestamp: '2026-11-02T06:15:00Z', message: { content: [{ type: 'text', text: '拿掉 10/24' }] } }),
  ].join('\n');

  it('只留人寫的與 Claude 回的文字，略過工具結果、系統注入、isMeta、讀不懂的行', () => {
    expect(lastMessages(jsonl, 10)).toEqual([
      { role: '你', at: '2026-11-02 06:11', text: '你怎麼判斷的？' },
      { role: 'Claude', at: '2026-11-02 06:12', text: '依據是 GSC' },
      { role: '你', at: '2026-11-02 06:15', text: '拿掉 10/24' },
    ]);
  });

  it('只取最後 n 則', () => {
    expect(lastMessages(jsonl, 1).map((m) => m.text)).toEqual(['拿掉 10/24']);
  });
});

describe('readTail', () => {
  it('找不到檔案回 undefined', async () => {
    expect(await readTail('/nonexistent/x.jsonl')).toBeUndefined();
  });

  it('只讀尾巴時丟掉被切開的第一行', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'ram-tui-'));
    const path = join(dir, 't.jsonl');
    writeFileSync(path, 'aaaaaaaaaa\nbbb\nccc\n');
    expect(await readTail(path, 9)).toBe('bbb\nccc\n');
    expect(await readTail(path)).toBe('aaaaaaaaaa\nbbb\nccc\n');
  });
});
