// 跑真的執行檔：假的 HOME，PATH 最前面放假的 colima／docker。確認外部指令與奇怪的檔案不會讓它卡住，
// 也不會把沒有根據的時間當成閒置。

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("ram-tui-cli-{}-{name}", std::process::id()));
        for d in ["bin", "home/.claude/sessions", "logs"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let env = Env { dir };
        env.script("colima", "exit 1");
        env.script("docker", "exit 1");
        env
    }

    fn path(&self, p: &str) -> PathBuf {
        self.dir.join(p)
    }

    fn script(&self, name: &str, body: &str) {
        let path = self.path("bin").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// 在 limit 內要跑完 snapshot，不然砍掉並讓測試失敗
    fn snapshot(&self, limit: Duration, vars: &[(&str, &str)]) -> Value {
        let out = self.path("out.json");
        let mut child = Command::new(env!("CARGO_BIN_EXE_ram-tui"))
            .arg("snapshot")
            .env("HOME", self.path("home"))
            .env("PATH", format!("{}:{}", self.path("bin").display(), std::env::var("PATH").unwrap()))
            .env("T", &self.dir)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("RAM_TUI_CONFIG")
            .env_remove("COLIMA_PROFILE")
            .envs(vars.iter().copied())
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&out).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + limit;
        let status = loop {
            if let Some(s) = child.try_wait().unwrap() {
                break s;
            }
            if Instant::now() > until {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("snapshot 超過 {limit:?} 沒結束");
            }
            thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success());
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap()
    }

    /// colima 在跑、有一個 nginx；docker exec 在本機跑同一段 script，紀錄目錄換成 logs。
    /// stat 換成假的（macOS 的 stat 沒有 -c），時間一律是 1000 秒
    fn nginx(&self) {
        self.script("colima", r#"echo '{"name":"default","status":"Running"}'"#);
        self.script("stat", "echo 1000");
        self.script(
            "docker",
            r#"echo "$1 $2 $3" >> "$T/docker.log"
[ "$1" = --context ] && shift 2
case "$1" in
  ps) echo web-nginx-1 ;;
  exec) for last; do :; done; sh -c "$(printf %s "$last" | sed "s#/var/log/nginx#$T/logs#g")" ;;
esac"#,
        );
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn mkfifo(path: &Path) {
    assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
}

const LIMIT: Duration = Duration::from_secs(20);

#[test]
fn grandchild_holding_the_pipe_does_not_hang() {
    let env = Env::new("pipe");
    // 指令自己馬上結束，背景的 sleep 還握著 stdout
    env.script("colima", "sleep 40 &\necho $! > \"$T/pid\"\necho '{\"name\":\"default\",\"status\":\"Running\"}'");
    let started = Instant::now();
    let snap = env.snapshot(LIMIT, &[]);
    let pid = std::fs::read_to_string(env.path("pid")).unwrap();
    let _ = Command::new("kill").arg(pid.trim()).status();
    assert!(started.elapsed() < LIMIT);
    assert_eq!(snap["colima"]["running"], false, "量不到就不判定");
}

#[test]
fn fifo_in_sessions_dir_does_not_hang() {
    let env = Env::new("fifo");
    mkfifo(&env.path("home/.claude/sessions/1.json"));
    env.snapshot(LIMIT, &[]);
}

#[test]
fn colima_uses_its_own_docker_context() {
    let env = Env::new("context");
    env.nginx();
    std::fs::write(env.path("logs/access.log"), "x").unwrap();
    let snap = env.snapshot(LIMIT, &[("DOCKER_HOST", "tcp://elsewhere:2375")]);
    assert_eq!(snap["colima"]["lastAccessMs"], 1_000_000);
    let calls = std::fs::read_to_string(env.path("docker.log")).unwrap();
    assert_eq!(calls.lines().collect::<Vec<_>>(), ["--context colima ps", "--context colima exec"]);
}

#[test]
fn access_log_to_stdout_is_not_judged_idle() {
    let env = Env::new("stdout");
    env.nginx();
    std::os::unix::fs::symlink("/dev/stdout", env.path("logs/access.log")).unwrap();
    // 旁邊有一個很舊的一般檔案也一樣：流量可能都寫到 stdout
    std::fs::write(env.path("logs/old-access.log"), "x").unwrap();
    let snap = env.snapshot(LIMIT, &[]);
    assert_eq!(snap["colima"]["running"], true);
    assert!(snap["colima"].get("lastAccessMs").is_none(), "{}", snap["colima"]);
    assert!(!snap["reclaimable"].as_array().unwrap().iter().any(|r| r["id"] == "colima"));
}
