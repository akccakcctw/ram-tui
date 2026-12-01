// 對真的行程送訊號：自己起一個 sleep，確認 SIGTERM 真的送到、pid 對不上時不送。

use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ram_tui::system::{Failed, identify, terminate};
use ram_tui::types::Proc;

fn uid() -> i64 {
    i64::from(unsafe { libc::getuid() })
}

/// comm 跟 terminate 重新確認時用同一個來源（macOS 是 ps，Linux 是 /proc 的 exe：/bin/sleep 可能是 /usr/bin/sleep）
fn proc_of(child: &Child) -> Proc {
    let pid = i64::from(child.id());
    let (comm, _, start) = identify(&[pid]).unwrap().remove(&pid).expect("剛起的行程");
    Proc { pid, ppid: i64::from(std::process::id()), uid: uid(), etime_sec: 0, tty: "??".into(), comm, args: String::new(), mem: 1.0, start }
}

/// 起一個行程，輸出不接到測試的 stdout（不然留下的孫行程會讓 `cargo test | …` 等到它結束）；另一條 thread 等它結束（收屍），不然結束後會一直是 zombie，看起來還活著
fn start(cmd: &str, args: &[&str]) -> (Proc, mpsc::Receiver<ExitStatus>, i64) {
    let mut child = Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let proc_ = proc_of(&child);
    let pid = proc_.pid;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait().unwrap());
    });
    (proc_, rx, pid)
}

fn kill9(pid: i64) {
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
}

#[test]
fn sends_sigterm_and_waits_for_exit() {
    let (p, exited, _) = start("/bin/sleep", &["300"]);
    assert_eq!(terminate(&[p], Duration::from_secs(3)), vec![]);
    // terminate 回來時行程已經結束
    let status = exited.recv_timeout(Duration::from_millis(200)).expect("terminate 回來時應該已經結束");
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}

#[test]
fn gives_up_after_wait() {
    let (p, _exited, pid) = start("/bin/sh", &["-c", "trap '' TERM; while :; do sleep 1; done"]);
    thread::sleep(Duration::from_millis(200));
    let t0 = Instant::now();
    assert_eq!(terminate(&[p], Duration::from_millis(500)), vec![]);
    assert!(t0.elapsed() < Duration::from_secs(2));
    kill9(pid);
}

#[test]
fn pid_reused_by_other_program_is_not_signalled() {
    let (mut p, exited, pid) = start("/bin/sleep", &["300"]);
    p.comm = "/usr/bin/something-else".into();
    assert_eq!(terminate(&[p], Duration::from_secs(3)), vec![Failed { pid, error: "pid 已被別的行程使用，沒送".into() }]);
    assert!(exited.recv_timeout(Duration::from_millis(200)).is_err(), "不該被結束");
    kill9(pid);
}

#[test]
fn gone_pid_does_not_block_others() {
    let (p, exited, _) = start("/bin/sleep", &["300"]);
    // 已經結束、收過屍的 pid（不寫死數字：那個 pid 可能剛好有別的行程）
    let mut done = Command::new("/bin/sh").args(["-c", "exit 0"]).spawn().unwrap();
    done.wait().unwrap();
    let gone = Proc { pid: i64::from(done.id()), ..p.clone() };
    assert_eq!(terminate(&[gone, p], Duration::from_secs(3)), vec![]);
    assert_eq!(exited.recv_timeout(Duration::from_secs(1)).unwrap().signal(), Some(libc::SIGTERM));
}

#[cfg(target_os = "linux")]
#[test]
fn same_program_restarted_on_same_pid_is_not_signalled() {
    let (mut p, exited, pid) = start("/bin/sleep", &["300"]);
    // 量測時記下的啟動時間跟現在的不同：同一個執行檔、同一個 pid，但已經是另一個行程
    p.start = p.start.map(|s| s + 1);
    assert_eq!(terminate(&[p], Duration::from_secs(3)), vec![Failed { pid, error: "pid 已被別的行程使用，沒送".into() }]);
    assert!(exited.recv_timeout(Duration::from_millis(200)).is_err(), "不該被結束");
    kill9(pid);
}
