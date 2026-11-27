import { runAgent } from './agent';
import { collect, colimaStop, readTranscript, terminate } from './system';

const deps = {
  collect,
  terminate,
  colimaStop,
  readTranscript,
  uid: process.getuid?.() ?? -1,
  selfPid: process.pid,
};
const argv = process.argv.slice(2);

// 輸出接到 head 之類提早關掉的管線：讀的那端不要了就安靜結束，不印 EPIPE 的 stack。
process.stdout.on('error', (e: NodeJS.ErrnoException) => {
  if (e.code === 'EPIPE') process.exit(process.exitCode ?? 0);
  throw e;
});

if (argv.length) {
  // 帶參數：不開畫面，給 agent／腳本用。
  process.exitCode = await runAgent(argv, deps, {
    stdout: (s) => process.stdout.write(s),
    stderr: (s) => process.stderr.write(s),
  });
} else {
  const [{ render }, { App }] = await Promise.all([import('ink'), import('./ui/App')]);
  // 在備用畫面上畫，離開時終端回到執行前的樣子，跟 vim、htop 一樣。
  render(<App deps={deps} />, { alternateScreen: true });
}
