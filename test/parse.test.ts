import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { parseEtime, parseLaunchctlList, parseMem, parsePsComm, parseSessionMeta, parseSwap, parseTop } from '../src/parse';

const fixture = (name: string) => readFileSync(new URL(`./fixtures/${name}`, import.meta.url), 'utf8');

describe('parseMem', () => {
  it.each([
    ['645M', 645],
    ['1.5G', 1536],
    ['8754K', 8754 / 1024],
    ['512B', 512 / 1024 / 1024],
    ['2T', 2 * 1024 * 1024],
    ['123M+', 123],
    ['77M-', 77],
    ['4096', 4096 / 1024 / 1024],
  ])('%s', (text, mb) => expect(parseMem(text)).toBeCloseTo(mb, 6));

  it.each(['', 'MEM', 'abc', 'M', '12X'])('認不得的 %j 回 undefined', (text) => {
    expect(parseMem(text)).toBeUndefined();
  });
});

describe('parseTop（實際擷取的輸出）', () => {
  const top = parseTop(fixture('top.txt'));

  it('讀到 PhysMem 那一行', () => {
    expect(top.physMem).toBe('15G used (3200M wired, 6783M compressor), 152M unused.');
  });

  // 這份擷取裡只有 K 與 M 兩種後綴；G、B、T 由上面 parseMem 的案例守。
  it('每一列都讀進來，K 與 M 都換算對', () => {
    expect(top.mem.size).toBe(709);
    expect(top.mem.get(59973)).toBe(838);
    expect([...top.mem.values()].some((v) => v < 1)).toBe(true);
  });
});

describe('parsePsComm（實際擷取的輸出）', () => {
  const rows = parsePsComm(fixture('ps-comm.txt'));

  it('含空白的路徑完整保留', () => {
    expect(rows.length).toBe(717);
    expect(rows.some((r) => r.comm.includes('Google Chrome Helper (Renderer)'))).toBe(true);
  });
});

describe('parseEtime', () => {
  it.each([
    ['05:03', 303],
    ['01:02:03', 3723],
    ['7-01:02:03', 7 * 86400 + 3723],
    ['亂碼', 0],
  ])('%s', (text, sec) => expect(parseEtime(text)).toBe(sec));
});

describe('parseSwap', () => {
  it('換算成 GB', () => {
    expect(parseSwap(fixture('swap.txt'))).toMatch(/^[\d.]+ \/ [\d.]+ GB$/);
  });
  it('讀不懂回 undefined', () => expect(parseSwap('')).toBeUndefined());
});

describe('parseSessionMeta', () => {
  it('讀得懂的', () => {
    expect(parseSessionMeta('{"pid":1,"status":"idle","updatedAt":5,"cwd":"/a"}')).toMatchObject({ pid: 1, status: 'idle', updatedAt: 5, cwd: '/a' });
  });
  it.each(['{壞掉', '', '{"status":"idle"}', '[]'])('讀不懂的 %j 回 undefined', (text) => {
    expect(parseSessionMeta(text)).toBeUndefined();
  });
});

describe('parseLaunchctlList', () => {
  it('只取有在跑的 pid，跳過標頭與 -', () => {
    const pids = parseLaunchctlList('PID\tStatus\tLabel\n-\t0\tcom.apple.a\n812\t0\tcom.me.server\n1\t0\tx\n\n');
    expect([...pids]).toEqual([812]);
  });
});
