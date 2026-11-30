// 對真的行程送訊號：自己起一個 sleep，確認 SIGTERM 真的送到、pid 對不上時不送。

use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ram_tui::system::{Failed, terminate};
use ram_tui::types::Proc;

fn uid() -> i64 {
    i64::from(unsafe { libc::getuid() })
}

fn proc_of(child: &Child, comm: &str) -> Proc {
    Proc { pid: i64::from(child.id()), ppid: i64::from(std::process::id()), uid: uid(), etime_sec: 0, tty: "??".into(), comm: comm.into(), args: String::new(), mem: 1.0 }
}

/// 起一個行程，輸出不接到測試的 stdout（不然留下的孫行程會讓 `cargo test | …` 等到它結束）；另一條 thread 等它結束（收屍），不然結束後會一直是 zombie，看起來還活著
fn start(cmd: &str, args: &[&str]) -> (Proc, mpsc::Receiver<ExitStatus>, i64) {
    let mut child = Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let proc_ = proc_of(&child, cmd);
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
    let gone = Proc { pid: 99999, ..p.clone() };
    assert_eq!(terminate(&[gone, p], Duration::from_secs(3)), vec![]);
    assert_eq!(exited.recv_timeout(Duration::from_secs(1)).unwrap().signal(), Some(libc::SIGTERM));
}
