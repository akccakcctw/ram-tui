// 打包成單一 dist/ram-tui.js：只要 node 就能跑，不需要 node_modules。Homebrew formula 裝的就是這個檔。
import { build } from 'esbuild';

await build({
  entryPoints: ['src/cli.tsx'],
  bundle: true,
  platform: 'node',
  format: 'esm',
  target: 'node22',
  jsx: 'automatic',
  outfile: 'dist/ram-tui.js',
  // DEV 寫死成 false：使用者環境剛好有 DEV=true 時，ink 不會去找不存在的 package.json 而印警告
  define: { 'process.env.NODE_ENV': '"production"', 'process.env.DEV': '"false"' },
  banner: {
    // 打包進來的 CommonJS 相依（React）要用 require
    js: "#!/usr/bin/env node\nimport { createRequire as __createRequire } from 'node:module';\nconst require = __createRequire(import.meta.url);",
  },
  plugins: [{
    // ink 只在 DEV=true 時才用 React DevTools；不打包它，換成什麼都不做的空殼
    name: 'stub-devtools',
    setup(b) {
      b.onResolve({ filter: /^react-devtools-core$/ }, () => ({ path: 'react-devtools-core', namespace: 'stub' }));
      b.onLoad({ filter: /.*/, namespace: 'stub' }, () => ({ contents: 'export default { initialize() {}, connectToDevTools() {} };', loader: 'js' }));
    },
  }],
  logLevel: 'warning',
});
