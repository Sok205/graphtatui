pub mod app;
pub mod color;
pub mod event;
pub mod explorer;
pub mod inspector;
pub mod search;
pub mod theme;
pub mod ui;

use app::{App, Screen};
use event::handle_events;
use ui::render;

use ratatui::DefaultTerminal;

use crate::config::DatasetConfig;
use crate::db::{GraphRepository, connect_read_optimized};

pub fn run(cfg: &DatasetConfig) -> Result<(), Box<dyn std::error::Error>> {
    let db = connect_read_optimized(&cfg.db_path)?;
    let app = App::new(GraphRepository::new(db), cfg);
    let terminal = ratatui::init(); // installs a restore-on-panic hook (raw mode + alt screen)
    crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
    // ratatui's hook doesn't know about our mouse capture; chain one that disables
    // it first so a panic mid-run never leaves the terminal emitting mouse escapes.
    install_mouse_capture_panic_hook();

    let result = run_inner(terminal, app);

    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
    ratatui::restore();
    result
}

/// Chain the current panic hook so mouse capture is disabled before the
/// terminal is restored and the panic message is printed.
fn install_mouse_capture_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
        previous(info);
    }));
}

fn run_inner(
    mut terminal: DefaultTerminal,
    mut app: App,
) -> Result<(), Box<dyn std::error::Error>> {
    while !app.should_quit {
        let settling = app.screen == Screen::Explorer && app.explorer.is_settling();
        if settling {
            app.explorer.layout_tick();
        }

        // Swap in the fuzzy finder once a background node load completes.
        let async_changed = app.poll_async();

        // Steady ~10fps animation: the focus halo breathes while a node is
        // selected, and a spinner spins while a background load is in flight.
        // The event poll (event.rs) paces this loop to ~100ms when idle here.
        let animating = (app.screen == Screen::Explorer
            && app.explorer.ws.selected().is_some())
            || app.is_loading();
        if animating {
            app.anim_frame = app.anim_frame.wrapping_add(1);
        }

        // Only redraw when something changed or an animation is running.
        if app.needs_redraw || settling || animating || async_changed {
            terminal.draw(|frame| render(frame, &app))?;
            app.needs_redraw = false;
        }

        // Process input events
        let running = handle_events(&mut app);
        if !running {
            app.should_quit = true;
        }
    }

    Ok(())
}
