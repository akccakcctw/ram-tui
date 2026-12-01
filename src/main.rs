use std::io::Write;
use std::process::ExitCode;

use ram_tui::agent::run_agent;
use ram_tui::config::Config;
use std::sync::Arc;

use ram_tui::system::{LocalSystem, System};

/// 寫到 stdout／stderr。讀的那端提早關掉（接到 head 之類）就安靜結束，不印錯誤，結束碼照原本的 code。
fn emit(mut w: impl Write, s: &str, code: i32) {
    if let Err(e) = w.write_all(s.as_bytes()).and_then(|_| w.flush())
        && e.kind() == std::io::ErrorKind::BrokenPipe
    {
        std::process::exit(code);
    }
}

fn main() -> ExitCode {
    let config = match Config::load() {
        Ok(c) => c,
        Err(e) => {
            emit(std::io::stderr(), &format!("ram-tui: {e}\n"), 2);
            return ExitCode::from(2);
        }
    };
    let argv: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let sys = LocalSystem::new(config.clone());

    if argv.is_empty() {
        let sys: Arc<dyn System> = Arc::new(sys);
        if let Err(e) = ram_tui::ui::run(config, sys) {
            emit(std::io::stderr(), &format!("ram-tui: {e}\n"), 1);
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    // 帶參數：不開畫面，給 agent／腳本用。
    let out = run_agent(&argv, &sys, &config);
    emit(std::io::stdout(), &out.stdout, out.code);
    emit(std::io::stderr(), &out.stderr, out.code);
    ExitCode::from(out.code as u8)
}
