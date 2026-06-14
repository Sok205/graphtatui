pub mod app;
pub mod color;
pub mod event;
pub mod explorer;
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
    let terminal = ratatui::init();
    crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
    let result = run_inner(terminal, app);
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
    ratatui::restore();
    result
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

        // Only redraw when something changed or the layout is animating.
        if app.needs_redraw || settling {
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
