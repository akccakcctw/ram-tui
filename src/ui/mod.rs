//! 互動畫面。App 管狀態與按鍵，view 負責畫，這裡是主迴圈：讀鍵盤、把 Task 丟到背景、收結果。

pub mod app;
pub mod bar;
pub mod help;
pub mod rows;
pub mod view;

use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyEventKind};

use crate::config::Config;
use crate::system::System;
use app::{App, Done, Task, execute};

fn spawn(sys: &Arc<dyn System>, tx: &mpsc::Sender<Done>, task: Task) {
    let sys = Arc::clone(sys);
    let tx = tx.clone();
    thread::spawn(move || {
        let _ = tx.send(execute(sys.as_ref(), task));
    });
}

/// 在備用畫面上畫，離開時終端回到執行前的樣子，跟 vim、htop 一樣。
pub fn run(config: Config, sys: Arc<dyn System>) -> std::io::Result<()> {
    let mut terminal = ratatui::init();
    let (tx, rx) = mpsc::channel();
    let (mut app, first) = App::new(config, sys.uid(), sys.self_pid());
    spawn(&sys, &tx, first);

    let result = (|| -> std::io::Result<()> {
        loop {
            let size = terminal.size()?;
            app.size = (size.width, size.height);
            terminal.draw(|f| view::draw(&app, f))?;

            // 等鍵盤、背景的結果或下一次自動重量，看哪個先到
            let wait = app.until_refresh(Instant::now()).unwrap_or(Duration::from_millis(250)).min(Duration::from_millis(100));
            if event::poll(wait)?
                && let Event::Key(key) = event::read()?
                    && key.kind == KeyEventKind::Press
                        && let Some(task) = app.handle_key(key) {
                            spawn(&sys, &tx, task);
                        }
            while let Ok(done) = rx.try_recv() {
                if let Some(task) = app.apply(done) {
                    spawn(&sys, &tx, task);
                }
            }
            if let Some(task) = app.tick(Instant::now()) {
                spawn(&sys, &tx, task);
            }
            if app.quit {
                return Ok(());
            }
        }
    })();
    ratatui::restore();
    result
}
