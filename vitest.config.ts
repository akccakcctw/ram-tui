import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    // 測試只看預設值，不讀這台機器上的 ~/.config/ram-tui/config.json
    env: { XDG_CONFIG_HOME: '/nonexistent/ram-tui-test-config', RAM_TUI_CONFIG: '' },
  },
});
