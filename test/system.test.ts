// 對真的行程送訊號：自己起一個 sleep，確認 SIGTERM 真的送到、pid 對不上時不送。

import { spawn } from 'node:child_process';
import { describe, expect, it } from 'vitest';
import { terminate } from '../src/system';
import type { Proc } from '../src/types';

function startSleep() {
  const child = spawn('/bin/sleep', ['300']);
  const exited = new Promise<NodeJS.Signals | null>((resolve) => child.on('exit', (_code, signal) => resolve(signal)));
  const proc: Proc = { pid: child.pid!, ppid: process.pid, uid: process.getuid!(), etimeSec: 0, tty: '??', comm: '/bin/sleep', args: '', mem: 1 };
  return { child, exited, proc };
}

describe('terminate', () => {
  it('送出的是 SIGTERM', async () => {
    const { exited, proc } = startSleep();
    expect(await terminate([proc])).toEqual([]);
    expect(await exited).toBe('SIGTERM');
  });

  it('等行程真的結束才回來，接著的刷新不會量到它', async () => {
    const { child, proc } = startSleep();
    await terminate([proc]);
    expect(child.signalCode).toBe('SIGTERM');
  });

  it('不理 SIGTERM 的行程最多等 waitMs', async () => {
    const child = spawn('/bin/sh', ['-c', 'trap "" TERM; sleep 300']);
    await new Promise((r) => setTimeout(r, 200));
    const proc: Proc = { pid: child.pid!, ppid: process.pid, uid: process.getuid!(), etimeSec: 0, tty: '??', comm: '/bin/sh', args: '', mem: 1 };
    const t0 = Date.now();
    expect(await terminate([proc], 500)).toEqual([]);
    expect(Date.now() - t0).toBeLessThan(2000);
    child.kill('SIGKILL');
  });

  it('pid 已被別的程式使用（執行檔對不上）就不送', async () => {
    const { child, proc } = startSleep();
    const failed = await terminate([{ ...proc, comm: '/usr/bin/something-else' }]);
    expect(failed).toEqual([{ pid: proc.pid, error: 'pid 已被別的行程使用，沒送' }]);
    expect(child.exitCode).toBeNull();
    expect(child.signalCode).toBeNull();
    child.kill('SIGTERM');
  });

  it('其中一個已經不在，其餘照送', async () => {
    const { exited, proc } = startSleep();
    const gone: Proc = { ...proc, pid: 99999 };
    expect(await terminate([gone, proc])).toEqual([]);
    expect(await exited).toBe('SIGTERM');
  });
});
