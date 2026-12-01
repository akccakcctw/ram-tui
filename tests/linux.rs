// Linux 的 /proc：解析的純函式，和用 tests/fixtures/proc 的假樹組出 snapshot。不限平台，macOS 上也跑。
// 假樹由 pid 組成：1 systemd、2／3 kernel threads、800 systemd --user、850 終端機（service）、
// 900 bash → 901 claude（node）→ 902 MCP、910 bash → 911 codex、950 孤兒 node、951 被 systemd --user 收養的 python、
// 952／953 桌面啟動的 app（app-*.scope／app-*.service，上層也是 systemd --user）、960 service 的 node、970 comm 含括號且 exe 已刪除、980／981 別人的行程（讀不到 exe）、
// 990 comm 被截斷在多位元組字元中間、991 zombie、992 RSS 很小（不讀 smaps_rollup）。

mod common;

use common::*;
use pretty_assertions::assert_eq;
use ram_tui::config::Config;
use ram_tui::model::{RawInput, build_snapshot};
use ram_tui::procfs::*;
use ram_tui::types::{Proc, Snapshot};

const UID: i64 = 1000;

fn fs() -> ProcFs {
    ProcFs::new(root().join("tests/fixtures/proc"))
}

fn procs() -> Vec<Proc> {
    fs().read_all(100.0).procs
}

fn proc_of(pid: i64) -> Proc {
    procs().into_iter().find(|p| p.pid == pid).unwrap_or_else(|| panic!("沒有 {pid}"))
}

fn snap() -> Snapshot {
    let fs = fs();
    let scan = fs.read_all(100.0);
    let (phys_mem, swap) = fs.meminfo();
    let cwds = [(911, fs.cwd(911).unwrap())].into();
    let input = RawInput {
        procs: scan.procs,
        services: scan.services,
        desktop_apps: scan.desktop_apps,
        phys_mem,
        swap,
        cwds,
        now: NOW,
        uid: UID,
        ..Default::default()
    };
    build_snapshot(&input, &Config::default())
}

// ───────────── 純函式 ─────────────

#[test]
fn stat_comm_with_spaces_and_parens() {
    let s = parse_stat("970 (my )tool x) S 900 970 970 34816 -1 4194560 0 0 0 0 0 0 0 0 0 0 0 0 9900000 0 0").unwrap();
    assert_eq!(
        s,
        Stat { pid: 970, comm: "my )tool x".into(), state: 'S', ppid: 900, tty_nr: 34816, flags: 4_194_560, starttime: 9_900_000 }
    );
    assert!(!s.is_kernel_thread());
    assert_eq!(parse_stat("壞掉"), None);
    assert_eq!(parse_stat("5 (x) S 1"), None, "欄位不夠");
}

#[test]
fn kernel_thread_by_flags_not_pid() {
    let kthread = parse_stat("2 (kthreadd) S 0 0 0 0 -1 2129984 0 0 0 0 0 0 0 0 0 0 0 0 100 0 0").unwrap();
    assert!(kthread.is_kernel_thread());
    // container 的 PID namespace 裡，pid 2 和它的子行程是一般行程
    assert!(!parse_stat("2 (sh) S 1 2 2 0 -1 4194560 0 0 0 0 0 0 0 0 0 0 0 0 100 0 0").unwrap().is_kernel_thread());
    assert!(!parse_stat("3 (node) S 2 3 3 0 -1 4194560 0 0 0 0 0 0 0 0 0 0 0 0 100 0 0").unwrap().is_kernel_thread());
}

#[test]
fn status_uid_and_rss_fallback() {
    // Uid: real effective saved fs；用 effective，跟 macOS ps 一樣
    let text = "Name:\tx\nUid:\t1000\t1001\t1000\t1000\nVmRSS:\t   2048 kB\nVmSwap:\t1024 kB\n";
    assert_eq!(parse_status_uid(text), Some(1001));
    assert_eq!(status_mem_mb(text), Some(3.0));
    assert_eq!(status_mem_mb("Name:\tx\n"), None, "kernel thread 沒有 VmRSS");
}

#[test]
fn smaps_rollup_pss_plus_swap_pss() {
    let text = "00400000-7fff0000 ---p 00000000 00:00 0 [rollup]\nRss:  8192 kB\nPss:  4096 kB\nPss_Anon: 1000 kB\nSwapPss:  1024 kB\n";
    assert_eq!(smaps_mem_mb(text), Some(5.0));
    assert_eq!(smaps_mem_mb("Rss: 1 kB\n"), None);
}

#[test]
fn meminfo_header_strings() {
    let text = "MemTotal: 16384000 kB\nMemAvailable: 6144000 kB\nSwapTotal: 4194304 kB\nSwapFree: 3145728 kB\n";
    assert_eq!(parse_meminfo(text), (Some("10G used, 6G available.".into()), Some("1.0 / 4.0 GB".into())));
    assert_eq!(parse_meminfo(""), (None, None));
}

#[test]
fn cgroup_service_or_scope() {
    assert!(is_systemd_service("0::/user.slice/user-1000.slice/user@1000.service/app.slice/my-api.service\n"));
    assert!(is_systemd_service("0::/system.slice/postgresql.service\n"));
    assert!(!is_systemd_service("0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-terminal-1.scope\n"));
    assert!(!is_systemd_service("0::/init.scope\n"));
    assert!(is_desktop_app("0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.kde.konsole-1234.scope\n"));
    assert!(is_desktop_app("0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-editor@abc.service\n"));
    assert!(!is_desktop_app("0::/user.slice/user-1000.slice/user@1000.service/app.slice/run-u42.scope\n"));
    assert!(!is_desktop_app("0::/user.slice/user-1000.slice/session-2.scope\n"));
    assert!(is_desktop_app("0::/user.slice/user-1000.slice/user@1000.service/app.slice/snap.firefox.firefox-1234.scope\n"));
    assert!(!is_desktop_app("0::/system.slice/snap.lxd.daemon.service\n"));
}

#[test]
fn cgroup_v1_and_hybrid() {
    // v1：只看 name=systemd 那行，其他 controller 的階層不看
    let v1 = "12:memory:/user.slice/app-noise.scope\n3:cpu,cpuacct:/my-api.service\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/app.slice/run-u7.scope\n";
    assert!(!is_systemd_service(v1) && !is_desktop_app(v1));
    let v1_service = "4:pids:/x\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/app.slice/my-api.service\n";
    assert!(is_systemd_service(v1_service));
    // hybrid：有 0:: 那行就用它
    let hybrid = "1:name=systemd:/user.slice/user-1000.slice/session-2.scope\n0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-editor-1.scope\n";
    assert!(is_desktop_app(hybrid) && !is_systemd_service(hybrid));
    assert!(!is_systemd_service("5:memory:/system.slice/postgresql.service\n"), "沒有 systemd 那行：不判定");
}

#[test]
fn tty_numbers() {
    assert_eq!(tty_name(0), "??");
    assert_eq!(tty_name((136 << 8) | 3), "pts/3");
    // minor 大於 255：高位元在 20–31
    assert_eq!(tty_name((136 << 8) | (1 << 20) | 4), "pts/260");
    assert_eq!(tty_name((137 << 8) | 2), "pts/258");
    assert_eq!(tty_name((4 << 8) | 1), "tty1");
    assert_eq!(tty_name((4 << 8) | 64), "ttyS0");
    assert_eq!(tty_name((4 << 8) | 65), "ttyS1");
    assert_eq!(tty_name(5 << 8), "??");
}

#[test]
fn comm_from_exe_argv0_or_short_name() {
    assert_eq!(resolve_comm(Some("/opt/tool/bin/tool (deleted)"), Some("tool"), "tool"), "/opt/tool/bin/tool");
    assert_eq!(resolve_comm(None, Some("/usr/lib/postgresql/16/bin/postgres"), "postgres"), "/usr/lib/postgresql/16/bin/postgres");
    assert_eq!(resolve_comm(None, None, "kworker"), "kworker");
    // npm 裝的 claude／codex：exe 是 node 或 bun，短名才認得出來
    assert_eq!(resolve_comm(Some("/usr/bin/node"), Some("claude"), "claude"), "claude");
    assert_eq!(resolve_comm(Some("/home/me/.bun/bin/bun"), Some("codex"), "codex"), "codex");
    assert_eq!(resolve_comm(Some("/usr/bin/node"), Some("node"), "node"), "/usr/bin/node");
}

#[test]
fn cmdline_nul_to_space() {
    assert_eq!(cmdline_args(b"node\0/tmp/a b.js\0"), "node /tmp/a b.js");
    assert_eq!(cmdline_args(b""), "");
}

// ───────────── 假的 /proc 樹 ─────────────

#[test]
fn reads_every_process_except_kernel_threads() {
    let pids: Vec<i64> = procs().iter().map(|p| p.pid).collect();
    assert_eq!(pids, vec![1, 800, 850, 900, 901, 902, 910, 911, 950, 951, 952, 953, 960, 970, 980, 981, 990, 991, 992]);
}

#[test]
fn truncated_multibyte_comm_does_not_drop_the_process() {
    let p = proc_of(990);
    assert_eq!((p.ppid, p.comm.as_str()), (900, "/opt/jp/bin/tool"));
    // 短名本身被截斷的部分換成 U+FFFD
    let stat = std::fs::read(root().join("tests/fixtures/proc/990/stat")).unwrap();
    assert!(std::str::from_utf8(&stat).is_err(), "fixture 要真的是壞掉的 UTF-8");
    assert!(parse_stat(&String::from_utf8_lossy(&stat)).unwrap().comm.starts_with("a日本語テ"));
}

#[test]
fn small_rss_skips_smaps_rollup() {
    // VmRSS 2 MB＋VmSwap 1 MB；smaps_rollup 寫的 50 MB 不會被讀
    assert_eq!(proc_of(992).mem, 3.0);
}

#[test]
fn proc_fields() {
    let claude = proc_of(901);
    // uptime 100000 秒、啟動於第 90000 秒；Pss 400 MB + SwapPss 100 MB
    assert_eq!((claude.ppid, claude.uid, claude.etime_sec, claude.tty.as_str()), (900, 1000, 10000, "pts/0"));
    assert_eq!((claude.comm.as_str(), claude.args.as_str(), claude.mem), ("claude", "claude", 500.0));
    let tool = proc_of(970);
    assert_eq!((tool.comm.as_str(), tool.args.as_str()), ("/opt/tool/bin/tool", "/opt/tool/bin/tool --serve"));
    // 別人的行程：沒有 exe 連結與 smaps_rollup，退回 argv[0] 與 VmRSS + VmSwap
    let pg = proc_of(980);
    assert_eq!((pg.comm.as_str(), pg.uid, pg.mem), ("/usr/lib/postgresql/16/bin/postgres", 999, 65.0));
    assert_eq!(proc_of(981).comm, "zombie-ish");
    assert_eq!(proc_of(950).tty, "??");
}

#[test]
fn services_and_meminfo() {
    let scan = fs().read_all(100.0);
    let sorted = |set: std::collections::HashSet<i64>| {
        let mut v: Vec<i64> = set.into_iter().collect();
        v.sort();
        v
    };
    assert_eq!(sorted(scan.services), vec![850, 953, 960, 980, 981]);
    // 850（app-terminal-server.service）、900／901（app-terminal-1.scope）、952、953 是桌面環境啟動的
    assert_eq!(sorted(scan.desktop_apps), vec![850, 900, 901, 952, 953]);
    assert_eq!(fs().meminfo(), (Some("10G used, 6G available.".into()), Some("1.0 / 4.0 GB".into())));
    assert_eq!(fs().cwd(911).as_deref(), Some("/home/me/work/api"));
    assert_eq!(fs().cwd(901), None);
    assert_eq!(fs().identity(901), Some(("claude".into(), 1000, 9_000_000)));
    assert_eq!(fs().identity(2), None, "kernel thread");
    assert_eq!(fs().identity(12345), None, "已經結束");
    assert_eq!(fs().identity(991), None, "zombie 當作已經結束");
    assert_eq!(proc_of(901).start, Some(9_000_000));
}

#[test]
fn snapshot_groups_sessions_and_orphans() {
    let s = snap();
    let claude = s.groups.iter().find(|g| g.name == "Claude Code").unwrap();
    let session = &claude.sessions.as_ref().unwrap()[0];
    assert_eq!((session.root_pid, session.tty.as_str(), session.mem), (901, "pts/0", 580.0));
    let mut pids = session.pids.clone();
    pids.sort();
    assert_eq!(pids, vec![901, 902]);
    let codex = s.groups.iter().find(|g| g.name == "Codex").unwrap();
    let cs = &codex.sessions.as_ref().unwrap()[0];
    assert_eq!((cs.root_pid, cs.cwd.as_str(), cs.label().as_str()), (911, "/home/me/work/api", "pts/3 api"));
    // 孤兒：上層是 pid 1 的 node 950、被 systemd --user 收養的 python 951（run-u42.scope）；
    // 同樣被 systemd --user 收養、但在 app-* 的 952／953（桌面 app）、service 的 node 960、別人的行程都不算
    let ids: Vec<&str> = s.reclaimable.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec!["orphan:950", "orphan:951"]);
    assert_eq!(s.swap.as_deref(), Some("1.0 / 4.0 GB"));
    assert!(!s.procs.contains(2) && !s.procs.contains(3));
}

#[test]
fn desktop_apps_are_never_orphans() {
    let node = "/usr/bin/node";
    let ids = |s: &Snapshot| {
        let mut v: Vec<String> = s.reclaimable.iter().map(|r| r.id.clone()).collect();
        v.sort();
        v
    };
    let procs = [p(800, 1, "/usr/lib/systemd/systemd", "5M"), p(951, 800, node, "300M"), p(950, 1, node, "300M")];
    // 沒有 app-* 標記：兩個都是孤兒
    assert_eq!(ids(&snap_with(&procs, |_| {}, &Config::default())), vec!["orphan:950", "orphan:951"]);
    // 都在 app-*：不論上層是 systemd --user 還是 pid 1（啟動器 double-fork 的 GUI app）都不算
    let s = snap_with(&procs, |r| r.desktop_apps = [950, 951].into(), &Config::default());
    assert_eq!(ids(&s), Vec::<String>::new());
}

// ───────────── systemd 不能被結束 ─────────────

#[test]
fn user_systemd_is_a_system_process() {
    use ram_tui::guard::plan_kill;
    // ssh／tmux 底下的 ram-tui：自己的 systemd --user（800）不是它的上層
    let s = snap_with(
        &[
            p(800, 1, "/usr/lib/systemd/systemd", "10M").uid(ME),
            p(801, 800, "/usr/bin/node", "300M").uid(ME),
            p(900, 1, "/usr/sbin/sshd", "5M").uid(0),
            p(901, 900, "/usr/bin/bash", "5M").uid(ME),
        ],
        |_| {},
        &Config::default(),
    );
    let plan = plan_kill(&[800], &s.procs, &s.children, ME, 901);
    assert!(plan.targets.is_empty(), "{plan:?}");
    assert_eq!(plan.skipped.iter().map(|k| (k.pid, k.reason)).collect::<Vec<_>>(), vec![(800, "系統行程")]);
    // 底下的行程單獨選照樣可以
    assert_eq!(plan_kill(&[801], &s.procs, &s.children, ME, 901).targets.len(), 1);
    // 從上層選到整棵樹時，碰到 systemd 停下來，不往下展開
    let tree = plan_kill(&[1], &s.procs, &s.children, ME, 901);
    assert!(tree.targets.is_empty(), "{tree:?}");
}
