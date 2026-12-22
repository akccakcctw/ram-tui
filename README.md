# ram-tui

在終端機看 RAM 被誰吃掉、哪些可以放掉，並當場處理。支援 macOS 與 Linux。

```
ram-tui
```

## 安裝

macOS：

```
brew install akccakcctw/tap/ram-tui
```

單一執行檔（arm64 與 x86_64），不需要其他相依。

Linux（x86_64、aarch64）：目前只能從原始碼裝（見下）。讀 Codex／agy 的對話資料要有 `sqlite3`，沒有就不顯示它們的標題、不判定閒置。

從原始碼裝：`cargo install --path .`。

## 畫面

- **可以釋放的**（最上面）：閒置超過 3 天的 agent session（Claude Code、Codex、Antigravity）、上層已經不在的孤兒行程（Linux 上被自己的 `systemd --user` 收養的也算，但 systemd 的 service 與桌面啟動的 app（cgroup 是 `app-*`、`snap.*.scope`）不算）、沒人存取的 colima。黃色 `?` 的只是提醒（例如 whisper-server：工具不知道你有沒有在開會）。
- **變化量**：每一列旁邊標出跟基準相比長了（紅 ↑）或少了（綠 ↓）多少，基準之後才出現的標「新」。基準是打開時那一次，按 `r` 換成當下；標頭的 `11:15 → 11:20:19` 就是「基準 → 這次量測」。畫面每 10 秒自動刷新，確認框、對話或說明畫面開著時暫停。
- **依 app 分組**：用量在 macOS 是 top 的 footprint（含壓縮與 swap），在 Linux 是 `/proc/<pid>/smaps_rollup` 的 PSS＋SwapPss（共享的頁依共用的行程數分攤），都不是 RSS。Claude Code、Codex、Antigravity（agy）各自一個分組，依 session 分列，每個 session 顯示它的對話標題，子行程（MCP、背景 session、MCP 開的瀏覽器）算在 session 身上。小於 100 MB 的分組併進「其他」。
- **Codex 與 agy**：它們不記哪個行程在用哪個對話，所以用行程的工作目錄對應（Codex 讀 `~/.codex/state_*.sqlite`，agy 讀 `~/.gemini/antigravity-cli/conversation_summaries.db`）。同一個目錄開了好幾個、或剛開還沒對話時對不到：標題用目錄名稱，不判定閒置。Codex app-server（VS Code 擴充與 codex app 共用的常駐行程）列在 Codex 分組裡，但不列進可以釋放的。agy 的 `s` 只看得到你說過的話（它的回覆存成 protobuf，不解析）。

| 鍵 | 動作 |
|---|---|
| j k / ↓ ↑ | 上下移動 |
| l h | 展開／收合；在子列上按 h 回到上層並收合 |
| gg / G | 跳到第一列／最後一列 |
| Ctrl-d / Ctrl-u | 往下／往上半頁 |
| PgUp PgDn | 一次移動 10 列 |
| enter | 展開／收合分組或 session |
| l／enter、h（在「… 另外 N 個」上） | 行程超過 15 個時沒列出的收成這一列；l／enter 多列一批（由大到小），h 收回 |
| / | 搜尋：comm、命令列、session 標題與 cwd，不分大小寫，邊打邊篩。分組與 session 的用量改成只算命中的行程，最底下那行是命中幾個、合計多少。enter 結束輸入、保留篩選 |
| n N | 跳到下一個／上一個命中的行程 |
| esc | 清除搜尋（輸入中按是取消） |
| x | 結束選中的那一列（整棵行程樹）。先列出會結束哪些，按 `y` 才送 SIGTERM；超過 10 個行程或 1 GB 要按大寫 `Y` |
| s | 看 agent session 最後幾則對話，判斷能不能關 |
| c | `colima stop`（同樣要按 `y`） |
| r | 刷新：重新量一次，並把變化量的基準換成這一次 |
| ? | 說明：每個鍵與畫面各部分的意思，任意鍵返回 |
| q | 離開 |

`x` 不會碰：別的使用者的行程、系統行程（pid 1 與任何 systemd，包括你自己的 `systemd --user`）、ram-tui 自己和它的上層（例如你在某個 Claude session 裡開它，那個 session 不會被結束）。送之前會再確認一次 pid 還是同一個執行檔。

## 給 AI agent／腳本

帶參數時不開畫面，結果以 JSON 印到 stdout。完整說明見 `ram-tui --help`。

```
ram-tui snapshot                  # 總量、可釋放清單（含 id）、各分組與 agent session
ram-tui snapshot --grep node      # 只留命中的行程，memMb 是命中的合計，另有 match: {query, procs, memMb}
ram-tui kill <pid|id>...          # 只印會結束哪些
ram-tui kill <pid|id>... --yes    # 送 SIGTERM；超過 10 個行程或 1 GB 還要 --force
ram-tui transcript <pid>          # session 最後幾則對話
ram-tui colima-stop --yes
```

保護規則跟 `x` 一樣。結束碼：0 成功、1 執行失敗、2 參數錯誤或找不到目標、3 少了 `--yes`／`--force`。

## 設定

在 `~/.config/ram-tui/config.json` 寫要改的欄位就好，沒寫的用預設值。路徑也可以用 `RAM_TUI_CONFIG` 指定（或跟著 `XDG_CONFIG_HOME`）。

```json
{
  "idleSessionDays": 2,
  "colimaIdleHours": 12,
  "colimaAccessContainer": "nginx",
  "orphanMatch": ["(^|/)deno$"],
  "orphanIgnore": ["my-daemon\\.js"],
  "appRules": [{ "name": "Postgres", "match": "(^|/)postgres$" }]
}
```

- 數字：`idleSessionDays`、`colimaIdleHours`、`bigKillProcs`、`bigKillMb`、`refreshSeconds`、`deltaMinMb`、`orphanMinMb`、`minGroupMb`、`maxProcsPerGroup`、`transcriptMessages`、`titleTailBytes`。
- regex 用字串寫，語法是 Rust 的 [regex](https://docs.rs/regex/latest/regex/#syntax)：不支援 lookaround（`(?=…)`、`(?<!…)`）與 backreference（`\1`）。`orphanMatch`、`orphanIgnore` 加在預設規則之後；`appRules` 加在預設規則之前（先中先贏）。
- `colimaAccessContainer`：哪個 container 的 nginx access log 代表 colima 有人在用；有好幾個符合時取最近的一次存取。沒有符合的 container，或任何一個的紀錄不是 nginx 正在寫的檔案（例如寫到 stdout，官方 nginx image 的預設），就不判定 colima。只看 `COLIMA_PROFILE` 指定的 profile（沒設是 default）。
- 寫錯（拼錯欄位、型別不對、regex 不合法）會說出是哪個欄位並以結束碼 2 離開，不會默默用預設值。

預設值與每個欄位的說明在 `src/config.rs`。

## 改它

- 新的偵測規則：`src/detect.rs` 加一個函式，然後加進 `detect_reclaimable`。
- 畫面：`src/ui/app.rs`（狀態與按鍵）、`src/ui/view.rs`（怎麼畫）、`src/ui/rows.rs`。
- 非互動指令與 `--help`：`src/agent.rs`。
- 碰到機器的地方（top、ps、kill、colima、sqlite3、讀對話紀錄）：`src/system.rs`。

```
cargo run                 # 開互動畫面
cargo run -- snapshot     # 帶參數
cargo test
cargo clippy --all-targets
scripts/release.sh        # 打出 dist/ram-tui-<版本>.tar.gz（universal binary）並印出 sha256，給 Homebrew formula 用
```

`tests/golden/` 原本是舊版（TypeScript）的輸出，測試拿來確認行為沒變；之後刻意改的行為（例如 session 多了 `agent` 欄位）直接改在 golden 上。

Homebrew formula 範本在 `packaging/homebrew/ram-tui.rb`。
