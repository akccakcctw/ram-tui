import { describe, expect, it } from 'vitest';
import { configPath, defaults, mergeConfig } from '../src/config';

describe('使用者設定檔', () => {
  it('數字覆蓋預設，沒寫的留預設', () => {
    const c = mergeConfig(defaults, { idleSessionDays: 1, refreshSeconds: 0 });
    expect(c.idleSessionDays).toBe(1);
    expect(c.refreshSeconds).toBe(0);
    expect(c.colimaIdleHours).toBe(defaults.colimaIdleHours);
  });

  it('孤兒規則加在預設之後，appRules 加在前面', () => {
    const c = mergeConfig(defaults, {
      orphanMatch: ['(^|/)deno$'],
      orphanIgnore: ['--keep-alive'],
      appRules: [{ name: 'Postgres', match: '(^|/)postgres$' }],
    });
    expect(c.orphanMatch.length).toBe(defaults.orphanMatch.length + 1);
    expect(c.orphanMatch.at(-1)!.test('/opt/homebrew/bin/deno')).toBe(true);
    expect(c.orphanIgnore.at(-1)!.test('node server.js --keep-alive')).toBe(true);
    expect(c.appRules[0]).toMatchObject({ name: 'Postgres' });
    expect(c.appRules.length).toBe(defaults.appRules.length + 1);
  });

  it('colima 的存取紀錄 container 可換', () => {
    const c = mergeConfig(defaults, { colimaAccessContainer: '^web-caddy' });
    expect(c.colimaAccessContainer.test('web-caddy-1')).toBe(true);
    expect(c.colimaAccessContainer.test('web-nginx-1')).toBe(false);
  });

  it.each([
    ['不是物件', [], '最外層要是物件'],
    ['拼錯欄位', { idleSessionDay: 1 }, '不認得的欄位 idleSessionDay'],
    ['數字給成字串', { idleSessionDays: '1' }, 'idleSessionDays 要是 0 以上的數字'],
    ['負數', { bigKillMb: -1 }, 'bigKillMb 要是 0 以上的數字'],
    ['regex 寫錯', { orphanMatch: ['('] }, 'orphanMatch[0] 不是合法的 regex'],
    ['appRules 少了 name', { appRules: [{ match: 'x' }] }, 'appRules[0].name 要是字串'],
    ['列數 0 會展不開', { maxProcsPerGroup: 0 }, 'maxProcsPerGroup 要是 1 以上的整數'],
    ['個數給小數', { bigKillProcs: 2.5 }, 'bigKillProcs 要是 1 以上的整數'],
    ['刷新太頻繁', { refreshSeconds: 0.01 }, 'refreshSeconds 要是 0（關掉）或 1 以上'],
  ])('%s：說出是哪個欄位', (_label, user, message) => {
    expect(() => mergeConfig(defaults, user)).toThrow(message);
  });

  it('路徑：RAM_TUI_CONFIG > XDG_CONFIG_HOME > ~/.config', () => {
    expect(configPath({ RAM_TUI_CONFIG: '/a/b.json', XDG_CONFIG_HOME: '/x' })).toBe('/a/b.json');
    expect(configPath({ XDG_CONFIG_HOME: '/x' })).toBe('/x/ram-tui/config.json');
    expect(configPath({})).toMatch(/\/\.config\/ram-tui\/config\.json$/);
  });
});
