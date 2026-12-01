// macOS：top、ps、sysctl、launchctl 的文字輸出，工作目錄用 proc_pidinfo。

use std::thread;

use super::{Identities, run, secs, sh};
use crate::model::RawInput;
use crate::parse::{MacText, parse_ps_comm};
use crate::types::Pid;

/// macOS 內建的 sqlite3
pub(super) const SQLITE3: &str = "/usr/bin/sqlite3";

/// 行程、記憶體、常駐服務（LaunchAgent）
pub(super) fn measure() -> Result<RawInput, String> {
    let (top, ps_comm, ps_args, swap, launchctl) = thread::scope(|s| {
        let top = s.spawn(|| sh("top", &["-l", "1", "-o", "mem", "-n", "2000", "-stats", "pid,mem,command"], secs(15)));
        let ps_comm = s.spawn(|| sh("ps", &["-axww", "-o", "pid=,ppid=,uid=,etime=,tty=,comm="], secs(15)));
        let ps_args = s.spawn(|| sh("ps", &["-axww", "-o", "pid=,args="], secs(15)));
        let swap = s.spawn(|| sh("sysctl", &["vm.swapusage"], secs(15)).unwrap_or_default());
        let launchctl = s.spawn(|| sh("launchctl", &["list"], secs(5)).unwrap_or_default());
        fn j<T>(h: thread::ScopedJoinHandle<'_, T>) -> T {
            h.join().expect("量測的 thread 不會 panic")
        }
        (j(top), j(ps_comm), j(ps_args), j(swap), j(launchctl))
    });
    let text = MacText { top: top?, ps_comm: ps_comm?, ps_args: ps_args?, swap, launchctl };
    let mut input = RawInput::default();
    text.apply(&mut input);
    Ok(input)
}

/// 行程的工作目錄（proc_pidinfo 的 PROC_PIDVNODEPATHINFO，不另外跑 lsof）。別人的行程、已經結束：None
pub(super) fn proc_cwd(pid: Pid) -> Option<String> {
    let pid = libc::c_int::try_from(pid).ok()?;
    // SAFETY: proc_vnodepathinfo 是純資料的 C struct，全零是合法的值
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: 給的 buffer 就是 size 那麼大，proc_pidinfo 不會寫超過
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast(), size) };
    if n != size {
        return None;
    }
    let bytes: Vec<u8> = info.pvi_cdir.vip_path.as_flattened().iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8(bytes).ok().filter(|p| !p.is_empty())
}

/// 送訊號前重新確認：pid → (執行檔路徑, uid, 啟動時間)，跟量測時一樣問 ps。已經結束的不在結果裡；
/// macOS 沒有量啟動時間，是 None
pub fn identify(pids: &[Pid]) -> Result<Identities, String> {
    let list = pids.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",");
    // 其中任何一個 pid 已經不在，ps 就回非零，但其餘的照樣印在 stdout。
    let out = run("ps", &["-ww", "-o", "pid=,ppid=,uid=,etime=,tty=,comm=", "-p", &list], secs(15))?;
    Ok(parse_ps_comm(&out.stdout).into_iter().map(|r| (r.pid, (r.comm, r.uid, None))).collect())
}
