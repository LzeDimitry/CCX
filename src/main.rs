use anyhow::{Result, ensure};
use ccx::{app::App, catalog, delivery, mobile};
use crossterm::{
    cursor::Show,
    event::{
        self, DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
        Event, KeyEventKind,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io::{self, IsTerminal},
    time::Duration,
};

struct Guard;
fn restore() {
    let _ = terminal::disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        DisableFocusChange,
        DisableBracketedPaste,
        Show,
        LeaveAlternateScreen
    );
}
impl Drop for Guard {
    fn drop(&mut self) {
        restore()
    }
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args()
        .skip(1)
        .filter(|s| s != "--inline")
        .collect();
    let mode = args.first().map_or("", String::as_str);
    ensure!(args.len() <= 1, "Run ccx --help");
    match mode {
        "mobile" => {
            return tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(mobile::serve());
        }
        "agents" => return delivery::start(),
        "--version" => {
            println!("ccx {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "--check" => {
            let chats = catalog::load();
            for source in ["codex", "opencode"] {
                let rows: Vec<_> = chats.iter().filter(|c| c.kind == source).collect();
                let active = rows.iter().filter(|c| c.busy).count();
                println!("{source}  {} chats  {active} active", rows.len());
            }
            return Ok(());
        }
        "" | "--settings" | "settings" | "--scenes" | "--no-splash"
            if io::stdout().is_terminal() && io::stdin().is_terminal() => {}
        _ => {
            println!(
                "ccx [--no-splash | --settings | --scenes | --check | agents | mobile]\n72 × 14+    S анімації    ? довідка    Q вихід"
            );
            return Ok(());
        }
    }
    let mut app = App::new(mode);
    let old = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        old(info)
    }));
    terminal::enable_raw_mode()?;
    let _guard = Guard;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableFocusChange
    )?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
    terminal.clear()?;
    let mut focus = true;
    let mut power_check = std::time::Instant::now();
    let mut battery = false;
    let mut input = std::time::Instant::now();
    loop {
        app.tick();
        terminal.draw(|f| app.draw(f))?;
        if std::time::Instant::now() >= power_check {
            battery = std::fs::read_to_string("/sys/class/power_supply/ADP0/online")
                .is_ok_and(|s| s.trim() == "0");
            power_check = std::time::Instant::now() + Duration::from_secs(4);
        }
        let min_ms = match (focus, battery, input.elapsed().as_secs()) {
            (false, true, _) => 4000,
            (false, false, _) => 1000,
            (true, true, 30..) => 500,
            (true, true, 3..) => 125,
            _ => 0,
        };
        let delay = app.delay().max(Duration::from_millis(min_ms));
        if !event::poll(delay)? {
            continue;
        }
        loop {
            input = std::time::Instant::now();
            match event::read()? {
                Event::FocusGained => {
                    if !focus {
                        app.focus_gained();
                    }
                    focus = true;
                    terminal.clear()?
                }
                Event::FocusLost => focus = false,
                Event::Key(k) if k.kind != KeyEventKind::Release => {
                    if app.key(k) {
                        return Ok(());
                    }
                }
                Event::Paste(text) => app.paste(&text),
                _ => {}
            }
            if !event::poll(Duration::ZERO)? {
                break;
            }
        }
    }
}
