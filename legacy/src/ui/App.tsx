import { Box, Text, useApp, useInput, useWindowSize } from 'ink';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { config, type Config } from '../config';
import { basename, fmtClock, fmtMem, truncate } from '../format';
import { needsStrongConfirm, planKill, type KillPlan } from '../guard';
import { OTHER_GROUP } from '../model';
import type { Message } from '../transcript';
import type { ClaudeSession, Snapshot } from '../types';
import { BAR_COLOR, PCT_W, barOf, barWidth, pctOf } from './bar';
import { baselineOf, deltaLabel } from './delta';
import { Help } from './Help';
import { buildRows, describe, selectable, type Row } from './rows';

/** App 碰到機器的地方全部從外面傳進來，測試換成假的。 */
export interface Deps {
  collect: () => Promise<Snapshot>;
  terminate: (targets: KillPlan['targets']) => Promise<{ pid: number; error: string }[]>;
  colimaStop: () => Promise<string>;
  readTranscript: (session: ClaudeSession) => Promise<Message[] | string>;
  uid: number;
  selfPid: number;
}

type Mode =
  | { kind: 'list' }
  | { kind: 'confirm-kill'; title: string; plan: KillPlan; strong: boolean; hint?: string }
  | { kind: 'confirm-colima' }
  | { kind: 'transcript'; title: string; content: Message[] | string }
  | { kind: 'help' };

const NAME_W = 44;
const MEM_W = 10;
const DELTA_W = 12;

export type Settings = Pick<Config, 'refreshSeconds' | 'deltaMinMb' | 'bigKillProcs' | 'bigKillMb'>;

export function App({ deps, settings = config }: { deps: Deps; settings?: Settings }) {
  const { exit } = useApp();
  const { rows: termRows, columns: termCols } = useWindowSize();
  const [snap, setSnap] = useState<Snapshot>();
  const [busy, setBusy] = useState<string | undefined>('量測中…');
  const [notice, setNotice] = useState<string>();
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  // 「… 另外 N 個」多列出了幾批，以分組或 session 的 id 為鍵。刷新不清掉，收合才清。
  const [pages, setPages] = useState<Map<string, number>>(new Map());
  const setPage = (owner: string, n: number) =>
    setPages((prev) => {
      const next = new Map(prev);
      if (n > 0) next.set(owner, n);
      else next.delete(owner);
      return next;
    });
  const [cursorId, setCursorId] = useState<string>();
  const [mode, setMode] = useState<Mode>({ kind: 'list' });
  // 變化量的基準：開啟後第一次量到的值；按 r 時換成那一次。自動重量不動它。
  const [baseline, setBaseline] = useState<{ at: number; mem: Map<string, number> }>();
  // vim 的 gg：記住上一個鍵是不是 g。
  const pendingG = useRef(false);

  const refresh = useCallback(async (resetBaseline = false) => {
    setBusy('量測中…');
    try {
      const next = await deps.collect();
      setSnap(next);
      setBaseline((b) => (b && !resetBaseline ? b : { at: next.at, mem: baselineOf(next) }));
    } catch (e) {
      setNotice(`量測失敗：${(e as Error).message}`);
    } finally {
      setBusy(undefined);
    }
  }, [deps]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // 自動重量：上一次量完、而且畫面停在清單上才排下一次。確認框或對話畫面開著時不排，
  // 所以框裡那一批要結束的行程不會被換掉，也不會有兩次量測疊在一起。
  const refreshMs = settings.refreshSeconds * 1000;
  useEffect(() => {
    if (!refreshMs || busy || mode.kind !== 'list') return;
    const timer = setTimeout(() => void refresh(), refreshMs);
    return () => clearTimeout(timer);
  }, [refreshMs, busy, mode.kind, snap, refresh]);

  const rows = useMemo(() => (snap ? buildRows(snap, expanded, pages) : []), [snap, expanded, pages]);
  const choices = rows.filter(selectable);
  const cursor = Math.max(0, choices.findIndex((r) => r.id === cursorId));
  const current = choices[cursor];
  // 標頭 3 行、底部 3 行，其餘給清單；Ctrl-d／Ctrl-u 移動它的一半。
  const height = Math.max(5, termRows - 7);

  const startKill = (row: Row) => {
    if (!snap) return;
    let pids: number[];
    let title: string;
    switch (row.kind) {
      case 'group':
        if (row.group.name === OTHER_GROUP) {
          setNotice('「其他」要展開後選單一行程');
          return;
        }
        pids = row.group.pids;
        title = `整個 ${row.group.name}`;
        break;
      case 'session':
        pids = row.session.pids;
        title = `${row.session.background ? '背景' : row.session.tty} ${row.session.title ?? basename(row.session.cwd)}`;
        break;
      case 'proc':
        pids = [row.proc.pid];
        title = `${basename(row.proc.comm)} ${row.proc.pid}`;
        break;
      case 'reclaim':
        if (row.item.action === 'colima-stop') {
          setMode({ kind: 'confirm-colima' });
          return;
        }
        pids = row.item.pids;
        title = row.item.title;
        break;
      default:
        return;
    }
    const plan = planKill(pids, snap.procs, snap.children, { uid: deps.uid, selfPid: deps.selfPid });
    if (!plan.targets.length) {
      setNotice(`不能結束：${[...new Set(plan.skipped.map((s) => s.reason))].join('、') || '都已經不在'}`);
      return;
    }
    setMode({ kind: 'confirm-kill', title, plan, strong: needsStrongConfirm(plan, settings) });
  };

  const sessionOf = (row: Row): ClaudeSession | undefined =>
    row.kind === 'session' ? row.session : row.kind === 'reclaim' ? row.item.session : undefined;

  useInput((input, key) => {
    // 忙碌時（量測中、送 SIGTERM、colima stop、讀對話紀錄）照樣可以移動、展開、看說明；
    // 作用在清單上的動作不收：清單即將被換掉，r 也會讓兩次量測疊在一起。
    if (busy) {
      if (input === 'q' || (key.ctrl && input === 'c')) return exit();
      if (!key.ctrl && ['x', 's', 'c', 'r'].includes(input)) return;
    }
    if (mode.kind === 'confirm-kill') {
      if (mode.strong && input === 'y') {
        setMode({ ...mode, hint: '要按大寫 Y' });
        return;
      }
      setMode({ kind: 'list' });
      const confirmed = mode.strong ? input === 'Y' : input === 'y' || input === 'Y';
      if (!confirmed) {
        setNotice('已取消');
        return;
      }
      setBusy('送出 SIGTERM…');
      void deps.terminate(mode.plan.targets).then(async (failed) => {
        setNotice(
          `已結束 ${mode.plan.targets.length - failed.length} 個行程` +
            (failed.length ? `；${failed.length} 個沒送出：${failed.map((f) => `${f.pid} ${f.error}`).join('、')}` : ''),
        );
        await refresh();
      });
      return;
    }
    if (mode.kind === 'confirm-colima') {
      setMode({ kind: 'list' });
      if (input !== 'y') {
        setNotice('已取消');
        return;
      }
      setBusy('colima stop…（大約 10 秒）');
      void deps
        .colimaStop()
        .then(() => setNotice('colima 已停'))
        .catch((e: Error) => setNotice(`colima stop 失敗：${e.message}`))
        .then(() => refresh());
      return;
    }
    if (mode.kind === 'transcript' || mode.kind === 'help') {
      setMode({ kind: 'list' });
      return;
    }

    if (input === 'q' || (key.ctrl && input === 'c')) return exit();
    setNotice(undefined);
    const afterG = pendingG.current;
    pendingG.current = false;
    const move = (delta: number) => {
      const next = choices[Math.min(choices.length - 1, Math.max(0, cursor + delta))];
      if (next) setCursorId(next.id);
    };
    const half = Math.max(1, Math.floor(height / 2));
    if (key.ctrl && input === 'd') return move(half);
    if (key.ctrl && input === 'u') return move(-half);
    if (key.upArrow || input === 'k') return move(-1);
    if (key.downArrow || input === 'j') return move(1);
    if (key.pageUp) return move(-10);
    if (key.pageDown) return move(10);
    if (input === 'G') return move(choices.length);
    if (input === 'g') {
      if (afterG) return move(-choices.length);
      pendingG.current = true;
      return;
    }
    if (input === 'r') return void refresh(true);
    if (input === '?') return setMode({ kind: 'help' });
    if (!current) return;
    const expandable = current.kind === 'group' || current.kind === 'session';
    const setOpen = (id: string, open: boolean) => {
      if (expanded.has(id) === open) return;
      const next = new Set(expanded);
      if (open) next.add(id);
      else {
        next.delete(id);
        setPage(id, 0);
      }
      setExpanded(next);
    };
    if (current.kind === 'more') {
      if (key.return || input === 'l') {
        setPage(current.owner, (pages.get(current.owner) ?? 0) + 1);
        // 這一批就是最後一批：那一列會消失，游標移到最後一個列出的行程
        if (current.count <= config.maxProcsPerGroup) setCursorId(`proc:${current.lastPid}`);
        return;
      }
      if (input === 'h') return setPage(current.owner, 0);
      if (input === 'x') return setNotice('要先按 l 列出來，再選單一行程');
    }
    if (key.return && expandable) return setOpen(current.id, !expanded.has(current.id));
    if (input === 'l') return expandable ? setOpen(current.id, true) : undefined;
    if (input === 'h') {
      if (expandable && expanded.has(current.id)) return setOpen(current.id, false);
      // 子列：回到上層（前面最近一個比它淺的列）並收合。
      const depth = 'depth' in current ? current.depth : 0;
      if (!depth) return;
      const parent = rows.slice(0, rows.indexOf(current)).reverse().find((r) => 'depth' in r && r.depth < depth);
      if (!parent) return;
      setCursorId(parent.id);
      return setOpen(parent.id, false);
    }
    if (input === 'x') return startKill(current);
    if (input === 'c') {
      if (!snap?.colima.running) return setNotice('colima 沒有在跑');
      return setMode({ kind: 'confirm-colima' });
    }
    if (input === 's') {
      const session = sessionOf(current);
      if (!session) return setNotice('s 只用於 session');
      setBusy('讀對話紀錄…');
      void deps.readTranscript(session).then((content) => {
        setMode({ kind: 'transcript', title: `${session.background ? '背景' : session.tty} ${session.title ?? basename(session.cwd)}`, content });
        setBusy(undefined);
      });
    }
  });

  if (!snap) return <Text>{busy ?? notice}</Text>;

  if (mode.kind === 'help') return <Help settings={settings} />;

  if (mode.kind === 'transcript') {
    return (
      <Box flexDirection="column">
        <Text>
          <Text bold>{mode.title}</Text>
          <Text dimColor>　任意鍵返回</Text>
        </Text>
        {typeof mode.content === 'string' ? (
          <Text color="yellow">{mode.content}</Text>
        ) : (
          mode.content.map((m, i) => (
            <Box key={i} flexDirection="column" marginTop={1}>
              <Text color={m.role === '你' ? 'cyan' : 'green'}>
                {m.role}　{m.at}
              </Text>
              <Text>{truncate(m.text, 600)}</Text>
            </Box>
          ))
        )}
      </Box>
    );
  }

  // 游標保持在可視範圍內。
  const cursorRow = current ? rows.indexOf(current) : 0;
  const start = Math.min(Math.max(0, cursorRow - Math.floor(height / 2)), Math.max(0, rows.length - height));
  const visible = rows.slice(start, start + height);
  const barW = barWidth(termCols);
  const scaleMax = snap.groups[0]?.mem ?? 0;

  return (
    <Box flexDirection="column">
      <Text>
        <Text bold>{fmtMem(snap.total)}</Text>
        {snap.swap ? `   swap ${snap.swap}` : ''}
        {'   '}
        {baseline && <Text dimColor>{fmtClock(baseline.at).slice(0, 5)} → </Text>}
        <Text dimColor>{fmtClock(snap.at)}</Text>
      </Text>
      {visible.map((row) => {
        // 全畫面共用一個比例尺：最大的分組佔滿長條欄。
        if (row.kind === 'spacer') return <Text key={row.id}> </Text>;
        const d = describe(row);
        const selected = row.id === current?.id;
        const color = row.kind === 'reclaim' ? (row.item.advisory ? 'yellow' : 'red') : d.tone === 'warn' ? 'yellow' : undefined;
        const delta = row.kind === 'proc' || row.kind === 'more' || !baseline ? '' : deltaLabel(row.id, d.mem, baseline.mem, settings.deltaMinMb);
        return (
          <Box key={row.id}>
            <Box width={1} flexShrink={0}>
              <Text inverse={selected}>{selected ? '›' : ' '}</Text>
            </Box>
            <Box width={NAME_W} flexShrink={0}>
              <Text wrap="truncate" color={color} dimColor={d.tone === 'dim'} inverse={selected}>
                {d.name}
              </Text>
            </Box>
            <Box width={MEM_W} flexShrink={0} justifyContent="flex-end" marginRight={1}>
              <Text>{fmtMem(d.mem)}</Text>
            </Box>
            <Box width={DELTA_W} flexShrink={0}>
              <Text color={delta.startsWith('↑') || delta === '新' ? 'red' : 'green'}>{delta}</Text>
            </Box>
            {barW > 0 && (
              <Box width={barW} flexShrink={0}>
                <Text color={BAR_COLOR}>{barOf(d.mem, scaleMax, barW)}</Text>
              </Box>
            )}
            <Box width={PCT_W} flexShrink={0} justifyContent="flex-end" marginRight={2}>
              <Text>{pctOf(d.mem, snap.total)}</Text>
            </Box>
            <Text wrap="truncate" dimColor>
              {d.extra}
            </Text>
          </Box>
        );
      })}
      {mode.kind === 'confirm-kill' && <ConfirmKill title={mode.title} plan={mode.plan} strong={mode.strong} hint={mode.hint} />}
      {mode.kind === 'confirm-colima' && (
        <Box borderStyle="round" borderColor="red" paddingX={1}>
          <Text>
            colima stop？<Text bold>y</Text> 確定，其他鍵取消
          </Text>
        </Box>
      )}
      <Text color="yellow">{busy ?? notice ?? ' '}</Text>
      <Text dimColor>hjkl 移動／展開  x 結束  s 對話  c 停 colima  r 刷新  ? 說明  q 離開</Text>
    </Box>
  );
}

function ConfirmKill({ title, plan, strong, hint }: { title: string; plan: KillPlan; strong: boolean; hint?: string }) {
  const shown = plan.targets.slice(0, 8);
  return (
    <Box flexDirection="column" borderStyle="round" borderColor="red" paddingX={1}>
      <Text>
        結束 <Text bold>{title}</Text>　{plan.targets.length} 個行程 · {fmtMem(plan.mem)}
      </Text>
      {shown.map((p) => (
        <Text key={p.pid} dimColor wrap="truncate">
          {'  '}{p.pid}　{fmtMem(p.mem)}　{p.comm}
        </Text>
      ))}
      {plan.targets.length > shown.length && <Text dimColor>  … +{plan.targets.length - shown.length}</Text>}
      {plan.skipped.length > 0 && <Text dimColor>略過 {plan.skipped.length} 個：{[...new Set(plan.skipped.map((s) => s.reason))].join('、')}</Text>}
      {strong ? (
        <Text color="red">
          大範圍：<Text bold>Y</Text> 確定，其他鍵取消
        </Text>
      ) : (
        <Text>
          <Text bold>y</Text> 確定，其他鍵取消
        </Text>
      )}
      {hint && <Text color="yellow">{hint}</Text>}
    </Box>
  );
}
