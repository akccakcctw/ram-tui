import { Box, Text } from 'ink';
import type { ReactNode } from 'react';
import { config } from '../config';
import type { Settings } from './App';

const KEY_W = 15;

const keys: [string, string][] = [
  ['k j  ↑ ↓', '上下移動（hjkl 同 vim）'],
  ['l  h', '展開／收合；在子列上按 h 回到上層並收合'],
  ['gg  G', '跳到第一列／最後一列'],
  ['Ctrl-d Ctrl-u', '往下／往上半頁'],
  ['PgUp PgDn', '一次移動 10 列'],
  ['enter', '展開／收合分組或 session'],
  ['… 另外 N 個', '那一列按 l／enter 多列一批，h 收回'],
  ['x', '結束選中那一列（整棵行程樹），先列出會結束哪些，按 y 才送 SIGTERM'],
  ['s', '看 Claude session 最後幾則對話，判斷能不能關'],
  ['c', 'colima stop（同樣要按 y）'],
  ['r', '刷新：重新量一次，並把變化量的基準換成這一次'],
  ['?', '這個說明'],
  ['q', '離開'],
];

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <Box flexDirection="column" marginTop={1}>
      <Text bold>{title}</Text>
      {children}
    </Box>
  );
}

export function Help({ settings }: { settings: Settings }) {
  return (
    <Box flexDirection="column">
      <Text>
        <Text bold>說明</Text>
        <Text dimColor>　任意鍵返回</Text>
      </Text>

      <Section title="按鍵">
        {keys.map(([k, what]) => (
          <Box key={k}>
            <Box width={KEY_W} flexShrink={0}>
              <Text color="cyan">{k}</Text>
            </Box>
            <Text>{what}</Text>
          </Box>
        ))}
        <Text dimColor>
          一次結束超過 {settings.bigKillProcs} 個行程或 {settings.bigKillMb / 1024} GB 時要按大寫 Y。不會碰別的使用者的行程、ram-tui 自己和它的上層。
        </Text>
      </Section>

      <Section title="可以釋放的（最上面）">
        <Text>
          <Text color="red">紅色</Text>：閒置超過 {config.idleSessionDays} 天的 Claude session、上層已經不在的孤兒行程、超過{' '}
          {config.colimaIdleHours} 小時沒人存取的 colima。
        </Text>
        <Text>
          <Text color="yellow">黃色</Text>：只是提醒，工具判斷不了能不能關（例如 whisper-server）。
        </Text>
      </Section>

      <Section title="變化量與基準">
        <Text>
          每一列旁邊是跟基準相比的變化：<Text color="red">↑</Text> 長了、<Text color="green">↓</Text> 少了、
          <Text color="red">新</Text> 是基準之後才出現的。小於 {settings.deltaMinMb} MB 不顯示。
        </Text>
        <Text>標頭的「11:15 → 11:20:19」是「基準 → 這次量測」。基準是打開時那一次，按 r 換成當下。</Text>
        <Text>
          {settings.refreshSeconds ? `每 ${settings.refreshSeconds} 秒自動刷新` : '自動刷新已關閉'}，確認框、對話或這個說明開著時暫停。
        </Text>
      </Section>

      <Section title="分組與用量">
        <Text>用量是 top 的 footprint（含壓縮與 swap），不是 RSS。長條全畫面共用一個比例尺，最大的分組佔滿。</Text>
        <Text>Claude Code 依 session 分組並顯示對話標題，MCP、背景 session、MCP 開的瀏覽器算在 session 身上。</Text>
        <Text>小於 {config.minGroupMb} MB 的分組併進「其他」，要展開後才能選單一行程結束。</Text>
      </Section>
    </Box>
  );
}
