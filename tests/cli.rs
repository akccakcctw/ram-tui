// 跑真的執行檔：假的 HOME，PATH 最前面放假的 colima／docker。確認外部指令與奇怪的檔案不會讓它卡住，
// 也不會把沒有根據的時間當成閒置。

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

/// 一次只跑一個 snapshot：一起跑時互搶 CPU，假指令可能超過程式自己的 5 秒期限
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("ram-tui-cli-{}-{name}", std::process::id()));
        for d in ["bin", "home/.claude/sessions"] {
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
        // 由子行程寫：自己開檔來寫，別條 thread 剛好 fork 的話，Linux 執行它會失敗（ETXTBSY）
        let ok = Command::new("sh")
            .args(["-c", r#"printf '#!/bin/sh\n%s\n' "$2" > "$1" && chmod 755 "$1""#, "sh"])
            .arg(self.path("bin").join(name))
            .arg(body)
            .status()
            .unwrap();
        assert!(ok.success());
    }

    /// 在 limit 內要跑完 snapshot，不然砍掉並讓測試失敗
    fn snapshot(&self, limit: Duration, vars: &[(&str, &str)]) -> Value {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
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

    /// 一個 container 的存取紀錄；open 是 nginx 有沒有開著它
    fn log(&self, container: &str, file: &str, open: bool) -> PathBuf {
        let path = self.path(container).join("logs").join(file);
        let fds = self.path(container).join("proc/1/fd");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&fds).unwrap();
        if open {
            symlink(&path, fds.join(file)).unwrap();
        }
        path
    }

    /// colima 的 default 在跑；docker exec 在本機跑同一段 script，紀錄目錄與 /proc 換成那個 container 的。
    /// stat 換成假的（macOS 的 stat 沒有 -c）：檔案內容就是它的時間，沒有 -L 就是 symlink 自己的時間 1
    fn nginx(&self, containers: &str) {
        self.script("colima", r#"echo '{"name":"default","status":"Running"}'"#);
        self.script("stat", r#"for f; do :; done
if [ -L "$f" ] && [ "$1" != -L ]; then echo 1; else cat "$f"; fi"#);
        std::fs::write(self.path("containers"), containers).unwrap();
        self.script(
            "docker",
            r#"echo "$1 $2 $3" >> "$T/docker.log"
[ "$1" = --context ] && shift 2
case "$1" in
  ps) cat "$T/containers" ;;
  exec) for last; do :; done; sh -c "$(printf %s "$last" | sed "s#/var/log/nginx#$T/$2/logs#g; s#/proc/#$T/$2/proc/#g")" ;;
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
    env.script("docker", "exit 0");
    // 指令自己馬上結束，背景的 sleep 還握著 stdout
    env.script("colima", "sleep 40 &\necho $! > \"$T/pid\"\necho '{\"name\":\"default\",\"status\":\"Running\"}'");
    let snap = env.snapshot(LIMIT, &[]);
    let pid = std::fs::read_to_string(env.path("pid")).unwrap();
    let _ = Command::new("kill").arg(pid.trim()).status();
    assert_eq!(snap["colima"]["running"], true, "指令自己寫的輸出照樣要讀到");
}

#[test]
fn fifo_in_sessions_dir_does_not_hang() {
    let env = Env::new("fifo");
    mkfifo(&env.path("home/.claude/sessions/1.json"));
    env.snapshot(LIMIT, &[]);
}

#[test]
fn hanging_command_is_killed_and_large_output_is_kept() {
    let env = Env::new("hang");
    env.script("colima", "exec sleep 40");
    assert_eq!(env.snapshot(LIMIT, &[])["colima"]["running"], false, "量不到就不判定");
    env.script("docker", "exit 0");
    // 比 pipe 的緩衝大：兩條都要邊跑邊讀，不然指令會卡在寫
    env.script(
        "colima",
        r#"head -c 300000 /dev/zero | tr '\0' x >&2
head -c 300000 /dev/zero | tr '\0' '\n'
echo '{"name":"default","status":"Running"}'"#,
    );
    assert_eq!(env.snapshot(LIMIT, &[])["colima"]["running"], true);
}

#[test]
fn colima_uses_its_own_docker_context() {
    let env = Env::new("context");
    env.nginx("web-nginx-1\n");
    std::fs::write(env.log("web-nginx-1", "access.log", true), "1000").unwrap();
    let run = |vars: &[(&str, &str)]| {
        let _ = std::fs::remove_file(env.path("docker.log"));
        let snap = env.snapshot(LIMIT, vars);
        (snap["colima"].clone(), std::fs::read_to_string(env.path("docker.log")).unwrap_or_default())
    };
    let (colima, calls) = run(&[("DOCKER_HOST", "tcp://elsewhere:2375")]);
    assert_eq!(colima["lastAccessMs"], 1_000_000);
    assert_eq!(calls, "--context colima ps\n--context colima exec\n");
    // 指定的 profile 沒在跑：default 在跑也不算
    let (colima, calls) = run(&[("COLIMA_PROFILE", "work")]);
    assert_eq!((&colima["running"], calls.as_str()), (&Value::Bool(false), ""));
    env.script("colima", r#"echo '{"name":"work","status":"Running"}'"#);
    let (colima, calls) = run(&[("COLIMA_PROFILE", "work")]);
    assert_eq!(colima["lastAccessMs"], 1_000_000);
    assert_eq!(calls, "--context colima-work ps\n--context colima-work exec\n");
}

fn assert_not_judged(env: &Env) {
    let snap = env.snapshot(LIMIT, &[]);
    assert_eq!(snap["colima"]["running"], true);
    assert!(snap["colima"].get("lastAccessMs").is_none(), "{}", snap["colima"]);
    assert!(!snap["reclaimable"].as_array().unwrap().iter().any(|r| r["id"] == "colima"));
}

#[test]
fn access_log_to_stdout_is_not_judged_idle() {
    let env = Env::new("stdout");
    env.nginx("web-nginx-1\n");
    symlink("/dev/stdout", env.log("web-nginx-1", "access.log", false)).unwrap();
    // 旁邊有一個很舊的一般檔案也一樣：流量可能都寫到 stdout
    std::fs::write(env.log("web-nginx-1", "old-access.log", true), "1000").unwrap();
    assert_not_judged(&env);
}

#[test]
fn leftover_access_log_is_not_judged_idle() {
    let env = Env::new("leftover");
    env.nginx("web-nginx-1\n");
    // 設定直接寫 /dev/stdout，目錄裡只剩沒有人開著的舊檔
    std::fs::write(env.log("web-nginx-1", "access.log", false), "1000").unwrap();
    assert_not_judged(&env);
}

#[test]
fn symlinked_access_log_uses_the_target_time() {
    let env = Env::new("symlink");
    env.nginx("web-nginx-1\n");
    std::fs::write(env.path("real"), "2000").unwrap();
    symlink(env.path("real"), env.log("web-nginx-1", "access.log", true)).unwrap();
    assert_eq!(env.snapshot(LIMIT, &[])["colima"]["lastAccessMs"], 2_000_000);
}

#[test]
fn every_nginx_container_counts() {
    let env = Env::new("many");
    env.nginx("a-nginx\ndb\nb-nginx\nc-nginx\n");
    for (name, at) in [("a-nginx", "1000"), ("b-nginx", "3000"), ("c-nginx", "2000")] {
        std::fs::write(env.log(name, "access.log", true), at).unwrap();
    }
    let colima = env.snapshot(LIMIT, &[])["colima"].clone();
    assert_eq!((&colima["lastAccessMs"], &colima["nginxContainer"]), (&Value::from(3_000_000), &Value::from("b-nginx")));
    // 其中一個不知道：整個不判定
    std::fs::remove_file(env.path("c-nginx/proc/1/fd/access.log")).unwrap();
    assert_not_judged(&env);
}
