// Linux：讀 /proc（解析在 crate::procfs）。不呼叫 ps：它的 comm 只有 15 字元的短名，跟量測時的路徑對不上。

use super::Identities;
use crate::model::RawInput;
use crate::procfs::ProcFs;
use crate::types::Pid;

/// PATH 裡的 sqlite3；沒裝就當沒有資料
pub(super) const SQLITE3: &str = "sqlite3";

fn proc_root() -> ProcFs {
    ProcFs::new("/proc")
}

/// 行程、記憶體、常駐服務（systemd service）
pub(super) fn measure() -> Result<RawInput, String> {
    // SAFETY: sysconf 只讀參數
    let clk_tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    let fs = proc_root();
    let scan = fs.read_all(if clk_tck > 0.0 { clk_tck } else { 100.0 });
    if scan.procs.is_empty() {
        return Err("讀不到 /proc".into());
    }
    let (phys_mem, swap) = fs.meminfo();
    Ok(RawInput { procs: scan.procs, services: scan.services, desktop_apps: scan.desktop_apps, phys_mem, swap, ..Default::default() })
}

pub(super) fn proc_cwd(pid: Pid) -> Option<String> {
    proc_root().cwd(pid)
}

/// 送訊號前重新確認：pid → (執行檔路徑, uid, 啟動時間)，跟量測時同一個來源。已經結束的（含 zombie）不在結果裡
pub fn identify(pids: &[Pid]) -> Result<Identities, String> {
    let fs = proc_root();
    Ok(pids.iter().filter_map(|&pid| fs.identity(pid).map(|(comm, uid, start)| (pid, (comm, uid, Some(start))))).collect())
}
