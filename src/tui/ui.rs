use crate::tui::app::{App, CanvasViewport, InputMode, Screen};
use crate::tui::explorer::density::DensityGrid;
use crate::tui::explorer::minimap::Minimap;
use crate::tui::explorer::stats::WorkingSetStats;
use crate::tui::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Circle, Line as CanvasLine, Points, Rectangle};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Sparkline, Wrap};

const TITLE_BAR_HEIGHT: u16 = 3;
const STATUS_BAR_HEIGHT: u16 = 2;
const LEFT_PANEL_WIDTH: u16 = 30;
const INPUT_BAR_HEIGHT: u16 = 3;
const LABEL_LIMIT: usize = 24;
const DENSITY_THRESHOLD: usize = 600;
const DENSITY_LEVELS: usize = 8;
/// Max non-selected ("web") edges rasterized per frame, to bound Canvas cost in
/// dense graphs. Edges incident to the selected node are always drawn on top.
const EDGE_DRAW_CAP: usize = 5000;

pub fn render(frame: &mut Frame, app: &App) {
    let theme = Theme::of(app.theme);
    match app.screen {
        Screen::Queries => render_queries(frame, app),
        Screen::Explorer => render_explorer(frame, app, &theme),
    }
    if app.show_stats && app.screen == Screen::Explorer {
        render_stats_overlay(frame, &app.explorer, &theme);
    }
    if app.show_help {
        render_help_overlay(frame, app, &theme);
    }
    if let Some(data) = &app.inspector {
        render_inspector_overlay(frame, data, app.count_mode, app.explorer.palette(), &theme);
    }
}

/// Centered overlay with whole-working-set stats: relation mix (horizontal
/// bars), degree distribution (sparkline), and headline counts.
fn render_stats_overlay(
    frame: &mut Frame,
    explorer: &crate::tui::explorer::Explorer,
    theme: &Theme,
) {
    const REL_ROWS: usize = 6;
    const NAME_W: usize = 16;

    let stats = WorkingSetStats::compute(&explorer.ws, |id| explorer.is_super(id));

    let width = 46u16.min(frame.area().width.saturating_sub(2));
    let rel_rows = stats.relations.len().clamp(1, REL_ROWS) as u16;
    // relations + "degree spread" label + sparkline + footer.
    let inner_h = rel_rows + 3;
    let height = (inner_h + 2).min(frame.area().height.saturating_sub(2));
    let area = centered_rect(width, height, frame.area());

    frame.render_widget(Clear, area);
    let block = Block::bordered()
        .title(" Working set ")
        .border_type(theme.border_type)
        .border_style(Style::new().fg(theme.border))
        .title_style(
            Style::new()
                .fg(theme.title)
                .add_modifier(theme.title_modifier),
        )
        .style(panel_style(theme));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if stats.node_count == 0 && stats.super_count == 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "  (no nodes loaded)",
                Style::new().fg(theme.dim),
            )),
            inner,
        );
        return;
    }

    let [rel_area, deg_label_area, spark_area, foot_area] = Layout::vertical([
        Constraint::Length(rel_rows),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(inner);

    // Relation mix as manual horizontal bars (full control over labels + color).
    let max_count = stats.relations.first().map(|(_, c)| *c).unwrap_or(1).max(1);
    let bar_span = (rel_area.width as usize).saturating_sub(NAME_W + 7).max(1) as u64;
    let rel_lines: Vec<Line> = stats
        .relations
        .iter()
        .take(REL_ROWS)
        .map(|(rel, count)| {
            let name = clip(short_relation(rel), NAME_W);
            let filled = ((*count * bar_span) / max_count) as usize;
            let bar = "█".repeat(filled.max(usize::from(*count > 0)));
            Line::from(vec![
                Span::styled(format!("{name:<NAME_W$} "), Style::new().fg(theme.text)),
                Span::styled(bar, Style::new().fg(theme.accent)),
                Span::styled(format!(" {count}"), Style::new().fg(theme.dim)),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(rel_lines), rel_area);

    frame.render_widget(
        Paragraph::new(Span::styled("degree spread", Style::new().fg(theme.dim))),
        deg_label_area,
    );
    frame.render_widget(
        Sparkline::default()
            .data(&stats.degree_histogram)
            .style(Style::new().fg(theme.accent)),
        spark_area,
    );

    let mut foot = format!(
        "{} nodes · {} hubs · {} leaves · {} edges",
        stats.node_count, stats.hub_count, stats.leaf_count, stats.edge_count
    );
    if stats.super_count > 0 {
        foot.push_str(&format!("\n{} super-nodes", stats.super_count));
    }
    frame.render_widget(
        Paragraph::new(foot)
            .style(Style::new().fg(theme.text))
            .wrap(Wrap { trim: true }),
        foot_area,
    );
}

/// Centered, bordered overlay showing the selected node's identity, degree, and
/// per-relation breakdown. The `●` glyphs reuse the edge relation palette so the
/// panel doubles as a per-node legend.
fn render_inspector_overlay(
    frame: &mut Frame,
    data: &crate::tui::inspector::InspectorData,
    mode: crate::tui::inspector::CountMode,
    palette: &crate::tui::explorer::palette::RelationPalette,
    theme: &Theme,
) {
    use crate::tui::inspector::InspectorView;

    // Fixed top rows: id, optional label, degree, blank, section header.
    let mut top: Vec<Line> = Vec::new();
    top.push(kv_line("id", &data.id));
    if data.label != data.id {
        top.push(kv_line("label", &data.label));
    }
    top.push(kv_line("degree", &data.degree_str(mode)));
    top.push(Line::from(""));
    let header = match data.view {
        InspectorView::Relations => {
            let word = match mode {
                crate::tui::inspector::CountMode::Both => "loaded/total",
                crate::tui::inspector::CountMode::Global => "total",
                crate::tui::inspector::CountMode::Local => "local",
            };
            format!("Relations ({word})   [Tab] neighbors")
        }
        InspectorView::Neighbors => {
            format!("Neighbors ({})   [Tab] relations", data.neighbors.len())
        }
    };
    top.push(Line::from(Span::styled(
        header,
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
    )));

    let footer = Line::from(Span::styled(
        match data.view {
            InspectorView::Relations => {
                format!("[m] mode: {}  ·  ↑/↓ scroll  ·  Esc close", mode.label())
            }
            InspectorView::Neighbors => {
                "↑/↓ pick  ·  Enter go  ·  Tab back  ·  Esc close".to_string()
            }
        },
        Style::new().fg(Color::DarkGray),
    ));

    // Size the box: top rows + up to 10 body rows + footer, clamped to frame.
    let body_count = match data.view {
        InspectorView::Relations => data.rows.len(),
        InspectorView::Neighbors => data.neighbors.len(),
    };
    let rows_wanted = body_count.clamp(1, 12);
    let inner_h = top.len() + rows_wanted + 1; // +1 footer
    let height = (inner_h as u16 + 2).min(frame.area().height.saturating_sub(2));
    let width = 52u16.min(frame.area().width.saturating_sub(2));
    let area = centered_rect(width, height, frame.area());

    let avail = (area.height as usize)
        .saturating_sub(2) // borders
        .saturating_sub(top.len())
        .saturating_sub(1); // footer

    let mut lines = top;
    match data.view {
        InspectorView::Relations => render_relation_rows(&mut lines, data, mode, palette, avail),
        InspectorView::Neighbors => render_neighbor_rows(&mut lines, data, palette, theme, avail),
    }
    lines.push(footer);

    let title = format!(" {} ", abbrev_title(&data.label));
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).style(panel_style(theme)).block(
            Block::bordered()
                .title(title)
                .border_type(theme.border_type)
                .border_style(Style::new().fg(theme.border))
                .title_style(
                    Style::new()
                        .fg(theme.title)
                        .add_modifier(theme.title_modifier),
                ),
        ),
        area,
    );
}

/// Append the relation-breakdown rows (with overflow position hint).
fn render_relation_rows(
    lines: &mut Vec<Line>,
    data: &crate::tui::inspector::InspectorData,
    mode: crate::tui::inspector::CountMode,
    palette: &crate::tui::explorer::palette::RelationPalette,
    avail: usize,
) {
    if data.rows.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no relations)",
            Style::new().fg(Color::DarkGray),
        )));
        return;
    }
    let overflow = data.rows.len() > avail;
    let take = if overflow {
        avail.saturating_sub(1).max(1)
    } else {
        avail.max(1)
    };
    let name_w = data
        .rows
        .iter()
        .skip(data.scroll)
        .take(take)
        .map(|r| short_relation(&r.relation).len())
        .max()
        .unwrap_or(8)
        .min(20);
    for row in data.rows.iter().skip(data.scroll).take(take) {
        let name = short_relation(&row.relation);
        lines.push(Line::from(vec![
            Span::styled("● ", Style::new().fg(palette.color(&row.relation))),
            Span::raw(format!("{name:<name_w$}  {}", row.count_str(mode))),
        ]));
    }
    if overflow {
        let shown_end = (data.scroll + take).min(data.rows.len());
        lines.push(Line::from(Span::styled(
            format!("  {}–{} of {}", data.scroll + 1, shown_end, data.rows.len()),
            Style::new().fg(Color::DarkGray),
        )));
    }
}

/// Append the selectable neighbour list (windowed around the selection).
fn render_neighbor_rows(
    lines: &mut Vec<Line>,
    data: &crate::tui::inspector::InspectorData,
    palette: &crate::tui::explorer::palette::RelationPalette,
    theme: &Theme,
    avail: usize,
) {
    if data.neighbors.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no connected nodes)",
            Style::new().fg(Color::DarkGray),
        )));
        return;
    }
    let overflow = data.neighbors.len() > avail;
    let rows = if overflow {
        avail.saturating_sub(1).max(1)
    } else {
        avail.max(1)
    };
    let name_w = data
        .neighbors
        .iter()
        .map(|n| abbrev_neighbor(&n.label).len())
        .max()
        .unwrap_or(10)
        .min(24);
    for (n, selected) in data.neighbor_window(rows) {
        let marker = if selected { "▶ " } else { "  " };
        let arrow = if n.outgoing { "→" } else { "←" };
        let dot_style = Style::new().fg(palette.color(&n.relation));
        let label = abbrev_neighbor(&n.label);
        // Not-yet-loaded neighbours are dimmed so you can see what's new.
        let text_style = if selected {
            Style::new().fg(theme.selection_fg).bg(theme.selection_bg)
        } else if n.loaded {
            Style::new().fg(Color::Gray)
        } else {
            Style::new().fg(Color::DarkGray)
        };
        lines.push(Line::from(vec![
            Span::styled(marker, text_style),
            Span::styled("● ", dot_style),
            Span::styled(
                format!("{label:<name_w$} {arrow} {}", short_relation(&n.relation)),
                text_style,
            ),
        ]));
    }
    if overflow {
        lines.push(Line::from(Span::styled(
            format!("  {}/{}", data.nbr_sel + 1, data.neighbors.len()),
            Style::new().fg(Color::DarkGray),
        )));
    }
}

/// Trim a neighbour label so the inspector row stays on one line.
fn abbrev_neighbor(s: &str) -> String {
    const MAX: usize = 24;
    if s.chars().count() > MAX {
        let head: String = s.chars().take(MAX - 1).collect();
        format!("{head}…")
    } else {
        s.to_string()
    }
}

/// A `key   value` line for the inspector header.
fn kv_line(key: &str, value: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{key:<7}"), Style::new().fg(Color::Gray)),
        Span::styled(value.to_string(), Style::new().fg(Color::White)),
    ])
}

/// Trim a node label for the inspector title bar.
fn abbrev_title(s: &str) -> String {
    const MAX: usize = 38;
    if s.chars().count() > MAX {
        let head: String = s.chars().take(MAX - 1).collect();
        format!("{head}…")
    } else {
        s.to_string()
    }
}

/// Centered, bordered help popup listing keybindings for the active screen.
fn render_help_overlay(frame: &mut Frame, app: &App, theme: &Theme) {
    let common: &[(&str, &str)] = &[
        ("Tab", "switch Queries / Explorer"),
        ("?", "toggle this help"),
        ("q", "quit"),
    ];
    let explorer: &[(&str, &str)] = &[
        ("/", "search for a node to seed"),
        ("e / i / b", "expand out / in / both"),
        ("e / Enter on ▣", "open a collapsed group (super-node)"),
        ("j / k  ↑ / ↓", "select prev / next node"),
        ("Enter", "inspect node (Tab or 1/2: pages)"),
        ("u / Bksp", "go back (focus history)"),
        ("x", "dismiss selected node"),
        ("p", "pin / unpin selected node"),
        ("+ / -  scroll", "zoom (detail tiers: overview→ring)"),
        ("arrows", "pan"),
        ("0 / Esc", "reset view (overview)"),
        ("s", "stats dashboard"),
        ("M", "toggle minimap"),
        ("t", "cycle theme"),
        ("click", "open a node"),
    ];
    let queries: &[(&str, &str)] = &[
        ("j / k  ↑ / ↓", "select query"),
        ("Enter", "run / enter argument"),
        ("Esc", "cancel input"),
    ];

    let section = if app.screen == Screen::Explorer {
        explorer
    } else {
        queries
    };

    let mut lines: Vec<Line> = Vec::new();
    let title = if app.screen == Screen::Explorer {
        "Explorer"
    } else {
        "Queries"
    };
    lines.push(Line::from(Span::styled(
        format!("  {title}  "),
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
    )));
    for (k, d) in section {
        lines.push(key_help_line(k, d));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  General  ",
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
    )));
    for (k, d) in common {
        lines.push(key_help_line(k, d));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  press any key to close ",
        Style::new().fg(Color::DarkGray),
    )));

    let width = 48u16.min(frame.area().width.saturating_sub(2));
    let height = (lines.len() as u16 + 2).min(frame.area().height.saturating_sub(2));
    let area = centered_rect(width, height, frame.area());
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).style(panel_style(theme)).block(
            Block::bordered()
                .title(" Help ")
                .border_type(theme.border_type)
                .border_style(Style::new().fg(theme.border))
                .title_style(
                    Style::new()
                        .fg(theme.title)
                        .add_modifier(theme.title_modifier),
                ),
        ),
        area,
    );
}

/// Floating list of fuzzy-search matches, anchored above the input bar.
fn render_node_search_results(
    frame: &mut Frame,
    finder: &crate::tui::search::NodeFinder,
    main_area: Rect,
    input_area: Rect,
) {
    // Use up to ~half the canvas height for results so long match lists are
    // browsable; visible() windows around the selection so ↑/↓ scroll.
    let max_rows = (main_area.height.saturating_sub(2) / 2).clamp(1, 18) as usize;
    let matches = finder.visible(max_rows);
    let shown = matches.len().max(1); // reserve a line for the "no matches" hint
    let height = (shown as u16 + 2).min(main_area.height.saturating_sub(1));
    let width = main_area.width.saturating_sub(2).min(70);
    let x = main_area.x + 1;
    let y = input_area.y.saturating_sub(height);
    let area = Rect::new(x, y, width, height);

    let items: Vec<ListItem> = if matches.is_empty() {
        vec![ListItem::new(Span::styled(
            "  no matches",
            Style::new().fg(Color::DarkGray),
        ))]
    } else {
        matches
            .into_iter()
            .map(|(label, id, selected)| {
                let marker = if selected { "▶ " } else { "  " };
                let style = if selected {
                    Style::new().fg(Color::Black).bg(Color::Cyan)
                } else {
                    Style::new().fg(Color::Gray)
                };
                let text = if label == id {
                    format!("{marker}{label}")
                } else {
                    format!("{marker}{label}  ({id})")
                };
                ListItem::new(Span::styled(text, style))
            })
            .collect()
    };

    let position = if finder.result_count() == 0 {
        String::from("no")
    } else {
        format!("{}/{}", finder.selected + 1, finder.result_count())
    };
    let title = format!(" {position} matches  ↑/↓ select · Enter open · Esc cancel ");
    frame.render_widget(Clear, area);
    frame.render_widget(
        List::new(items).block(
            Block::bordered()
                .title(title)
                .border_style(Style::new().fg(Color::Yellow)),
        ),
        area,
    );
}

fn key_help_line<'a>(key: &'a str, desc: &'a str) -> Line<'a> {
    Line::from(vec![
        Span::styled(format!("  {key:<14}"), Style::new().fg(Color::Yellow)),
        Span::styled(desc, Style::new().fg(Color::Gray)),
    ])
}

/// Base style for an overlay panel: the theme's optional background fill, so
/// each theme gets its own surface (or stays transparent for `mono`).
fn panel_style(theme: &Theme) -> Style {
    match theme.panel_bg {
        Some(bg) => Style::new().bg(bg),
        None => Style::new(),
    }
}

/// A rect of the given size centered within `area`.
fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width.min(area.width), height.min(area.height))
}

fn render_queries(frame: &mut Frame, app: &App) {
    let area = frame.area();

    let [title_area, main_area, status_area] = Layout::vertical([
        Constraint::Length(TITLE_BAR_HEIGHT),
        Constraint::Min(0),
        Constraint::Length(STATUS_BAR_HEIGHT),
    ])
    .areas(area);

    let [left_area, right_area] =
        Layout::horizontal([Constraint::Length(LEFT_PANEL_WIDTH), Constraint::Min(10)])
            .areas(main_area);

    let [input_area, results_area] =
        Layout::vertical([Constraint::Length(INPUT_BAR_HEIGHT), Constraint::Min(0)])
            .areas(right_area);

    render_title_bar(frame, title_area);
    render_query_list(frame, left_area, app);
    render_input_bar(frame, input_area, app);
    render_results_panel(frame, results_area, app);
    render_status_bar(frame, status_area, app);
}

fn render_title_bar(frame: &mut Frame, area: Rect) {
    let title = Paragraph::new(Line::from(vec![Span::styled(
        " Graph DB Explorer ",
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
    )]))
    .block(Block::bordered().style(Style::new().fg(Color::Cyan)));
    frame.render_widget(title, area);
}

fn render_query_list(frame: &mut Frame, area: Rect, app: &App) {
    let border_style = if app.input_mode == InputMode::Navigating {
        Style::new().fg(Color::Yellow)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    let block = Block::bordered()
        .title(" Queries ")
        .border_style(border_style);

    let items: Vec<ListItem> = app
        .query_items
        .iter()
        .map(|q| ListItem::new(Span::raw(q.label.clone())))
        .collect();

    let list = List::new(items)
        .block(block)
        .highlight_style(
            Style::new()
                .bg(Color::Blue)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▐ ");

    frame.render_stateful_widget(list, area, &mut app.query_list_state.clone());
}

fn render_input_bar(frame: &mut Frame, area: Rect, app: &App) {
    let editing = app.input_mode == InputMode::Editing;
    let border_style = if editing {
        Style::new().fg(Color::Yellow)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    let label = match app.selected_query() {
        Some(q) => format!(" Input — {} ", q.label),
        None => " Input ".to_string(),
    };

    let block = Block::bordered().title(label).border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let content = if editing {
        format!("> {}", app.input_buffer)
    } else if app.input_buffer.is_empty() {
        match app.selected_query() {
            Some(q) => format!("Enter to type — expects {}", query_arg_hint(&q.query)),
            None => "Press Enter to enter input mode".to_string(),
        }
    } else {
        format!("  {}", app.input_buffer)
    };

    let style = if editing {
        Style::new().fg(Color::Yellow)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    let para = Paragraph::new(Span::styled(content, style));
    frame.render_widget(para, inner);

    if editing {
        let visual_width: u16 = app
            .input_buffer
            .chars()
            .take(app.cursor_pos)
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum();
        let x = inner.x + 2 + visual_width;
        let y = inner.y;
        if x < inner.x + inner.width {
            frame.set_cursor_position((x, y));
        }
    }
}

fn render_results_panel(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::bordered().title(" Results ");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let Some(result) = &app.result else {
        let hint = Paragraph::new(vec![
            Line::from("Select a query and press Enter."),
            Line::from(""),
            Line::from(Span::styled(
                "Workflow:",
                Style::new().add_modifier(Modifier::BOLD),
            )),
            Line::from("  1. Use ↑/↓ (or j/k) to select a query"),
            Line::from("  2. Press Enter to type a node ID"),
            Line::from("  3. Press Enter again to execute"),
            Line::from("  4. Press Esc to go back to the menu"),
            Line::from("  5. Press q to quit"),
        ])
        .style(Style::new().fg(Color::Gray))
        .wrap(Wrap { trim: false });
        frame.render_widget(hint, inner);
        return;
    };

    let [title_area, body_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(inner);

    let title = Paragraph::new(Line::from(Span::styled(
        result.title.as_str(),
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
    )))
    .wrap(Wrap { trim: true });
    frame.render_widget(title, title_area);

    if let Some(err) = &result.error {
        let err_para = Paragraph::new(Line::from(Span::styled(
            err.as_str(),
            Style::new().fg(Color::Red),
        )))
        .wrap(Wrap { trim: true });
        frame.render_widget(err_para, body_area);
    } else if result.rows.is_empty() {
        let empty = Paragraph::new(Span::styled(
            "(no results)",
            Style::new().fg(Color::DarkGray),
        ));
        frame.render_widget(empty, body_area);
    } else {
        let max_rows = body_area.height as usize;
        let max_len = result.rows.iter().map(|r| r.label.len()).max().unwrap_or(0);
        let items: Vec<ListItem> = result
            .rows
            .iter()
            .take(max_rows)
            .map(|r| {
                let line = format!("{:<width$}  {}", r.label, r.id, width = max_len);
                ListItem::new(Span::raw(line))
            })
            .collect();
        let list = List::new(items);
        frame.render_widget(list, body_area);
    }

    let footer = format!("{} row(s) · {:.2} ms", result.rows.len(), result.elapsed_ms);
    let footer_para = Paragraph::new(Span::styled(footer, Style::new().fg(Color::Gray)));
    frame.render_widget(footer_para, footer_area);
}

fn render_status_bar(frame: &mut Frame, area: Rect, app: &App) {
    let mode_indicator = match app.input_mode {
        InputMode::Navigating => "NAV",
        InputMode::Editing => "INPUT",
    };

    let hints: Vec<Span> = match app.input_mode {
        InputMode::Navigating => vec![
            Span::styled("q: quit", Style::new().fg(Color::Gray)),
            Span::raw("  "),
            Span::styled("↑↓/jk: navigate", Style::new().fg(Color::Gray)),
            Span::raw("  "),
            Span::styled("Enter: select", Style::new().fg(Color::Gray)),
            Span::raw("  "),
            Span::styled("?: help", Style::new().fg(Color::Gray)),
        ],
        InputMode::Editing => vec![
            Span::styled("Enter: run", Style::new().fg(Color::Gray)),
            Span::raw("  "),
            Span::styled("Esc: cancel", Style::new().fg(Color::Gray)),
            Span::raw("  "),
            Span::styled("←/→: move cursor", Style::new().fg(Color::Gray)),
        ],
    };

    let mut status_text: Vec<Span> = vec![
        Span::styled(format!(" Mode: {} ", mode_indicator), Style::new().bold()),
        Span::raw(" | "),
        Span::raw(app.status_msg.as_str()),
        Span::raw("  |  "),
    ];
    status_text.extend(hints);

    let status =
        Paragraph::new(Line::from(status_text)).block(Block::default().borders(Borders::TOP));
    frame.render_widget(status, area);
}

fn render_explorer(frame: &mut Frame, app: &App, theme: &Theme) {
    let area = frame.area();
    let [title_area, main_area, input_area, status_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(3),
        Constraint::Length(2),
    ])
    .areas(area);

    let title = Paragraph::new(Line::from(Span::styled(
        format!(
            " Graph Explorer  —  Tab: Queries · t: {} theme ",
            app.theme.label()
        ),
        Style::new()
            .fg(theme.title)
            .add_modifier(theme.title_modifier),
    )))
    .block(
        Block::bordered()
            .border_type(theme.border_type)
            .style(Style::new().fg(theme.border)),
    );
    frame.render_widget(title, title_area);

    let ws = &app.explorer.ws;
    let selected = ws.selected();

    // Semantic level-of-detail: which hop-tier is shown, and the hidden-neighbour
    // badge counts for boundary nodes.
    let radius = app.explorer.effective_radius();
    let tier = crate::tui::explorer::lod::tier_label(radius);
    let badges = app.explorer.lod_badges();
    let elsewhere = app.explorer.unreachable_count();
    let elsewhere_note = if radius.is_some() && elsewhere > 0 {
        format!(" · +{elsewhere} elsewhere")
    } else {
        String::new()
    };

    // Force-directed canvas (full width)
    let positions = app.explorer.positions();
    let canvas_block = Block::bordered()
        .border_type(theme.border_type)
        .border_style(Style::new().fg(theme.border))
        .title(format!(
            " Graph  ({} nodes / {} edges)  ·  zoom {:.1}x · detail: {}{}  —  scroll to zoom ",
            ws.node_count(),
            ws.edge_count(),
            app.explorer.zoom(),
            tier,
            elsewhere_note,
        ));
    let canvas_inner = canvas_block.inner(main_area);
    if ws.node_count() == 0 {
        app.last_canvas_viewport.set(None);
        let hint = Paragraph::new(vec![
            Line::from("Working set is empty."),
            Line::from(""),
            Line::from("/   search a node id (e.g. /c/en/dog) to seed"),
            Line::from("e   expand outgoing    i  incoming    b  both"),
            Line::from("j/k select    x dismiss    p pin"),
        ])
        .style(Style::new().fg(Color::Gray))
        .block(canvas_block);
        frame.render_widget(hint, main_area);
    } else {
        let pt = |id: &crate::models::NodeId| positions.get(id).map(|p| (p.x as f64, p.y as f64));
        let xs: Vec<f64> = ws
            .nodes()
            .iter()
            .filter_map(|n| pt(&n.id))
            .map(|(x, _)| x)
            .collect();
        let ys: Vec<f64> = ws
            .nodes()
            .iter()
            .filter_map(|n| pt(&n.id))
            .map(|(_, y)| y)
            .collect();
        let [cmin_x, cmax_x] = padded_bounds(&xs);
        let [cmin_y, cmax_y] = padded_bounds(&ys);
        // Anchor the zoom on the focus (radial centre) so the concentric rings
        // stay centred as you zoom; fall back to the cursor when unfocused.
        let anchor = app
            .explorer
            .focus()
            .and_then(pt)
            .or_else(|| selected.and_then(pt));
        let ([min_x, max_x], [min_y, max_y]) = app
            .explorer
            .view_bounds_anchored([cmin_x, cmax_x, cmin_y, cmax_y], anchor);
        // Node radius scales with the graph's own size (so nodes stay a sensible
        // on-screen size at any node count) and grows/shrinks with zoom. Capped
        // so it never fills the view; below ~0.7x zoom it collapses to dots.
        let view_span = (max_x - min_x).max(max_y - min_y);
        let content_span = (cmax_x - cmin_x).max(cmax_y - cmin_y);
        let node_r = (content_span * 0.012).min(view_span * 0.07);
        let halo_r = (node_r * 1.8).max(view_span * 0.03);
        let draw_node_circles = node_r >= view_span * 0.008;
        app.last_canvas_viewport.set(Some(CanvasViewport {
            area: canvas_inner,
            x_bounds: [min_x, max_x],
            y_bounds: [min_y, max_y],
        }));

        let in_view = |(x, y): (f64, f64)| x >= min_x && x <= max_x && y >= min_y && y <= max_y;
        let visible_count = ws
            .nodes()
            .iter()
            .filter(|n| pt(&n.id).is_some_and(in_view))
            .count();

        // Density heatmap only applies in the overview tier; focused tiers show
        // few enough nodes to draw individually.
        let density_mode = radius.is_none() && visible_count > DENSITY_THRESHOLD;

        // Show the (dimmed) edge web whenever the graph isn't a dense hairball, or
        // the user has zoomed in to inspect — that's exactly when they want to see
        // connections. Edges touching the selected node are always drawn, bright.
        let zoomed_in = app.explorer.zoom() > 1.0;
        let show_web = !density_mode || zoomed_in;
        let palette = app.explorer.palette();

        let mut web_segs: Vec<(f64, f64, f64, f64, Color)> = Vec::new();
        let mut hot_segs: Vec<(f64, f64, f64, f64, Color)> = Vec::new();
        for e in ws.edges() {
            // Hide edges touching a node folded away by the detail radius.
            use crate::tui::explorer::lod::NodeLod;
            if matches!(app.explorer.lod_for(&e.source), NodeLod::Hidden)
                || matches!(app.explorer.lod_for(&e.target), NodeLod::Hidden)
            {
                continue;
            }
            let incident = selected == Some(&e.source) || selected == Some(&e.target);
            if !incident && (!show_web || web_segs.len() >= EDGE_DRAW_CAP) {
                continue;
            }
            let (Some(a), Some(b)) = (pt(&e.source), pt(&e.target)) else {
                continue;
            };
            if !in_view(a) && !in_view(b) {
                continue; // both endpoints off-screen
            }
            if incident {
                hot_segs.push((a.0, a.1, b.0, b.1, palette.color(&e.relation)));
            } else {
                // Dim the web in dense views so it reads as structure, not noise;
                // keep full relation colors when the graph is sparse enough.
                let color = if density_mode {
                    Color::DarkGray
                } else {
                    palette.color(&e.relation)
                };
                web_segs.push((a.0, a.1, b.0, b.1, color));
            }
        }
        // Draw the web first, then the selected node's edges on top (last write
        // wins per Braille cell), so focus stays visible over the web.
        web_segs.extend(hot_segs);
        let edge_segs = web_segs;

        // Detail mode draws individual node points colored by degree (hubs stand
        // out); density mode bins them into a heatmap drawn as batched layers.
        let node_pts: Vec<(f64, f64, Color)> = if density_mode {
            Vec::new()
        } else {
            use crate::tui::explorer::lod::NodeLod;
            ws.nodes()
                .iter()
                .filter_map(|n| {
                    // Super-nodes are drawn as boxes in their own layer.
                    if app.explorer.is_super(&n.id) {
                        return None;
                    }
                    let lod = app.explorer.lod_for(&n.id);
                    if matches!(lod, NodeLod::Hidden) {
                        return None;
                    }
                    let (x, y) = pt(&n.id)?;
                    // Boundary nodes read as faint dots; inner nodes keep their
                    // degree color.
                    let color = if matches!(lod, NodeLod::Boundary) {
                        Color::DarkGray
                    } else {
                        app.explorer.node_color(&app.repo, &n.id)
                    };
                    Some((x, y, color))
                })
                .collect()
        };
        let density_buckets: Vec<Vec<(f64, f64)>> = if density_mode {
            let gw = (canvas_inner.width as usize).saturating_mul(2).max(1);
            let gh = (canvas_inner.height as usize).saturating_mul(4).max(1);
            let mut grid = DensityGrid::new(gw, gh, [min_x, max_x], [min_y, max_y]);
            for n in ws.nodes() {
                if let Some((x, y)) = pt(&n.id) {
                    grid.splat(x, y);
                }
            }
            grid.buckets(DENSITY_LEVELS)
        } else {
            Vec::new()
        };

        // Labels: density mode shows only the selected node; detail mode labels
        // all visible nodes when few are in view, else selection + neighbours.
        let label_pts: Vec<(f64, f64, String)> = if density_mode {
            selected
                .and_then(|sel| {
                    pt(sel).map(|(x, y)| (x, y, abbrev(ws.label(sel).unwrap_or(sel.0.as_str()))))
                })
                .into_iter()
                .collect()
        } else if radius.is_some() {
            // Focused tier: label only the focus and full-detail inner nodes
            // (boundary dots stay unlabeled, carrying just their +N badge).
            use crate::tui::explorer::lod::NodeLod;
            ws.nodes()
                .iter()
                .filter_map(|n| {
                    if app.explorer.is_super(&n.id)
                        || !matches!(app.explorer.lod_for(&n.id), NodeLod::Full | NodeLod::Focus)
                    {
                        return None;
                    }
                    let (x, y) = pt(&n.id)?;
                    in_view((x, y))
                        .then(|| (x, y, abbrev(ws.label(&n.id).unwrap_or(n.id.0.as_str()))))
                })
                .collect()
        } else if visible_count <= LABEL_LIMIT {
            ws.nodes()
                .iter()
                .filter_map(|n| {
                    if app.explorer.is_super(&n.id) {
                        return None;
                    }
                    let (x, y) = pt(&n.id)?;
                    in_view((x, y))
                        .then(|| (x, y, abbrev(ws.label(&n.id).unwrap_or(n.id.0.as_str()))))
                })
                .collect()
        } else if let Some(sel) = selected {
            let mut v = Vec::new();
            if let Some((x, y)) = pt(sel) {
                v.push((x, y, abbrev(ws.label(sel).unwrap_or(sel.0.as_str()))));
            }
            for e in ws.edges() {
                let other = if &e.source == sel {
                    Some(&e.target)
                } else if &e.target == sel {
                    Some(&e.source)
                } else {
                    None
                };
                let Some(id) = other else { continue };
                let Some((x, y)) = pt(id) else { continue };
                v.push((x, y, abbrev(ws.label(id).unwrap_or(id.0.as_str()))));
            }
            v
        } else {
            Vec::new()
        };

        let sel_pt = selected.and_then(pt);

        // "+N" badges on boundary nodes that hide further neighbours.
        let badge_pts: Vec<(f64, f64, String)> = badges
            .iter()
            .filter_map(|(id, n)| {
                let (x, y) = pt(id)?;
                in_view((x, y)).then(|| (x, y, format!("+{n}")))
            })
            .collect();

        // Super-nodes (collapsed relation groups): drawn as boxes with an
        // always-on "▣ rel ×N" label, regardless of the label budget.
        let super_pts: Vec<(f64, f64, String)> = {
            use crate::tui::explorer::lod::NodeLod;
            ws.nodes()
                .iter()
                .filter_map(|n| {
                    if !app.explorer.is_super(&n.id)
                        || matches!(app.explorer.lod_for(&n.id), NodeLod::Hidden)
                    {
                        return None;
                    }
                    let (x, y) = pt(&n.id)?;
                    in_view((x, y))
                        .then(|| (x, y, ws.label(&n.id).unwrap_or(n.id.0.as_str()).to_string()))
                })
                .collect()
        };
        let super_r = (node_r * 1.3).max(view_span * 0.02);

        // Themed colors + animation frame, copied into the move closure.
        let super_col = theme.super_node;
        let badge_col = theme.badge;
        let label_col = theme.text;
        let label_mod = theme.label_modifier;
        let pulse_col = theme.pulse;
        let accent_col = theme.accent;
        let anim_frame = app.anim_frame;

        // The focus (radial centre) gets a static accent ring; the cursor
        // (selection) gets the breathing halo. They coincide right after an
        // expand/seed, and diverge once you move the cursor with j/k — the ring
        // shows where the layout is still anchored.
        let focus_pt = app.explorer.focus().and_then(pt);
        let show_focus_ring = focus_pt.is_some() && app.explorer.focus() != selected;

        let canvas = Canvas::default()
            .block(canvas_block)
            .marker(theme.marker)
            .x_bounds([min_x, max_x])
            .y_bounds([min_y, max_y])
            .paint(move |ctx| {
                for &(x1, y1, x2, y2, color) in &edge_segs {
                    ctx.draw(&CanvasLine::new(x1, y1, x2, y2, color));
                }
                ctx.layer();
                if density_mode {
                    for (level, coords) in density_buckets.iter().enumerate() {
                        if !coords.is_empty() {
                            ctx.draw(&Points {
                                coords: coords.as_slice(),
                                color: density_color(level, DENSITY_LEVELS),
                            });
                        }
                    }
                } else {
                    for &(x, y, color) in &node_pts {
                        ctx.draw(&Points {
                            coords: &[(x, y)],
                            color,
                        });
                    }
                    // Zoom-scaled node circles, culled to the visible window.
                    if draw_node_circles {
                        for &(x, y, color) in &node_pts {
                            if x >= min_x - node_r
                                && x <= max_x + node_r
                                && y >= min_y - node_r
                                && y <= max_y + node_r
                            {
                                ctx.draw(&Circle {
                                    x,
                                    y,
                                    radius: node_r,
                                    color,
                                });
                            }
                        }
                    }
                }
                // Super-nodes: a distinct box so they don't read as a real node.
                for (x, y, _) in &super_pts {
                    ctx.draw(&Rectangle {
                        x: x - super_r,
                        y: y - super_r,
                        width: super_r * 2.0,
                        height: super_r * 2.0,
                        color: super_col,
                    });
                }
                // Static ring at the layout's anchor (focus), when it differs
                // from the cursor.
                if let Some((fx, fy)) = focus_pt
                    && show_focus_ring
                {
                    ctx.draw(&Circle {
                        x: fx,
                        y: fy,
                        radius: halo_r * 0.8,
                        color: accent_col,
                    });
                }
                if let Some((sx, sy)) = sel_pt {
                    // Breathing halo so the eye locks onto the cursor.
                    let pr = crate::tui::theme::pulse_radius(halo_r, anim_frame);
                    ctx.draw(&Circle {
                        x: sx,
                        y: sy,
                        radius: pr,
                        color: pulse_col,
                    });
                    ctx.draw(&Points {
                        coords: &[(sx, sy)],
                        color: pulse_col,
                    });
                }
                ctx.layer();
                for (x, y, label) in &label_pts {
                    ctx.print(
                        *x,
                        *y,
                        Span::styled(
                            label.clone(),
                            Style::new().fg(label_col).add_modifier(label_mod),
                        ),
                    );
                }
                // Always label super-nodes (▣ rel ×N), regardless of label budget.
                for (x, y, label) in &super_pts {
                    ctx.print(
                        *x,
                        *y,
                        Span::styled(
                            label.clone(),
                            Style::new().fg(super_col).add_modifier(Modifier::BOLD),
                        ),
                    );
                }
                for (x, y, badge) in &badge_pts {
                    ctx.print(
                        *x,
                        *y,
                        Span::styled(
                            badge.clone(),
                            Style::new().fg(badge_col).add_modifier(Modifier::BOLD),
                        ),
                    );
                }
            });
        frame.render_widget(canvas, main_area);

        // Minimap: a downsampled overview with the current view rectangle. Auto
        // for big / zoomed graphs; `M` overrides.
        if app.minimap_visible() {
            let all_coords: Vec<(f64, f64)> = ws.nodes().iter().filter_map(|n| pt(&n.id)).collect();
            if all_coords.len() > 1 {
                let mm = Minimap::build(
                    &all_coords,
                    [cmin_x, cmax_x, cmin_y, cmax_y],
                    [min_x, max_x, min_y, max_y],
                    400,
                );
                render_minimap(frame, &mm, main_area, theme);
            }
        }

        // Relation colour legend (top-right overlay).
        let mut rels: Vec<&str> = ws.edges().iter().map(|e| e.relation.as_str()).collect();
        rels.sort_unstable();
        rels.dedup();
        if !rels.is_empty() {
            let shown = rels.len().min(7);
            let name_w = rels
                .iter()
                .take(shown)
                .map(|r| short_relation(r).len())
                .max()
                .unwrap_or(8);
            let legend_lines: Vec<Line> = rels
                .iter()
                .take(shown)
                .map(|r| {
                    Line::from(vec![
                        Span::styled("██ ", Style::new().fg(app.explorer.palette().color(r))),
                        Span::raw(short_relation(r).to_string()),
                    ])
                })
                .collect();
            let w = (name_w as u16 + 5).min(main_area.width);
            let h = (shown as u16 + 2).min(main_area.height);
            if w > 4 && h > 2 {
                let lx = main_area.x + main_area.width.saturating_sub(w + 1);
                let ly = main_area.y + 1;
                let legend_area = Rect::new(lx, ly, w, h);
                frame.render_widget(Clear, legend_area);
                frame.render_widget(
                    Paragraph::new(legend_lines).block(
                        Block::bordered()
                            .border_type(theme.border_type)
                            .border_style(Style::new().fg(theme.border))
                            .title(" relations "),
                    ),
                    legend_area,
                );
            }
        }
    }

    // Search input bar (driven by the fuzzy finder while it is open, or a
    // spinner while the node list loads in the background).
    let searching = app.node_search.is_some();
    let input_style = if searching || app.is_loading() {
        Style::new().fg(theme.accent)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    let input_text = if app.is_loading() {
        format!(
            "{} Loading nodes…  (Esc to cancel)",
            spinner_frame(app.anim_frame)
        )
    } else {
        match &app.node_search {
            Some(finder) => format!("> {}", finder.query),
            None => "Press / to search".to_string(),
        }
    };
    let input = Paragraph::new(Span::styled(input_text, input_style)).block(
        Block::bordered()
            .title(" Search ")
            .border_style(input_style),
    );
    frame.render_widget(input, input_area);

    // Fuzzy results overlay, floating just above the input bar.
    if let Some(finder) = &app.node_search {
        render_node_search_results(frame, finder, main_area, input_area);
    }

    // Status bar
    let focus_note = app
        .explorer
        .focus()
        .map(|f| {
            format!(
                "  |  focus: {}",
                abbrev(ws.label(f).unwrap_or(f.0.as_str()))
            )
        })
        .unwrap_or_default();
    let back_hint = if app.explorer.can_go_back() {
        " · u back"
    } else {
        ""
    };
    let status_line = Line::from(vec![
        Span::styled(
            format!(" {}", app.explorer.status),
            Style::new()
                .fg(toast_color(&app.explorer.status, theme))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "{focus_note}  |  {} nodes / {} edges  |  e/i/b expand · scroll/±/0 zoom · Esc overview{back_hint} · ? help · q quit",
                ws.node_count(),
                ws.edge_count(),
            ),
            Style::new().fg(theme.dim),
        ),
    ]);
    let status_bar = Paragraph::new(status_line).block(Block::default().borders(Borders::TOP));
    frame.render_widget(status_bar, status_area);
}

/// Trim a relation id like `/r/RelatedTo` down to its short form `RelatedTo`.
fn short_relation(relation: &str) -> &str {
    relation.rsplit('/').next().unwrap_or(relation)
}

/// One frame of a braille spinner, cycled by the animation counter.
fn spinner_frame(frame: u64) -> char {
    const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    FRAMES[(frame as usize) % FRAMES.len()]
}

/// Tint a status message by sentiment: red for failures, accent for completed
/// actions, plain text otherwise — so the status line reads as a toast.
fn toast_color(msg: &str, theme: &Theme) -> Color {
    let m = msg.to_ascii_lowercase();
    if m.contains("fail") || m.contains("error") || m.contains("not found") || m.contains("full") {
        Color::Red
    } else if m.starts_with("expanded")
        || m.starts_with("seeded")
        || m.starts_with("jumped")
        || m.starts_with("back")
        || m.starts_with("reset")
        || m.starts_with("materialised")
        || m.starts_with("pinned")
        || m.starts_with("dismissed")
        || m.starts_with("theme")
    {
        theme.accent
    } else {
        theme.text
    }
}

/// What argument a query expects, shown as a hint in the input bar.
fn query_arg_hint(q: &crate::queries::Query) -> &'static str {
    use crate::queries::Query::*;
    match q {
        Successors | CountSuccessors | Predecessors | CountPredecessors | Neighbors
        | CountNeighbors | Grandchildren | Grandparents | FindSimilar => "a node id",
        Related => "two node ids (node1 node2)",
        DebugNodes | DebugKeys => "a row limit (number)",
        Rename => "old-id new-id new-label",
        CountNodes | CountNoSuccessors | CountNoPredecessors | MostNeighbors
        | CountSingleNeighbor => "no argument — just Enter",
    }
}

/// Truncate a string to `max` chars with an ellipsis.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let head: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    } else {
        s.to_string()
    }
}

/// Draw the minimap as a small bordered Canvas docked at the bottom-right of
/// `host`: every (downsampled) node as a dim dot, the current view as an accent
/// rectangle.
fn render_minimap(frame: &mut Frame, mm: &Minimap, host: Rect, theme: &Theme) {
    let w = 26u16.min(host.width.saturating_sub(2));
    let h = 10u16.min(host.height.saturating_sub(2));
    if w < 6 || h < 4 {
        return; // too small to be useful
    }
    let x = host.x + host.width.saturating_sub(w + 1);
    let y = host.y + host.height.saturating_sub(h + 1);
    let area = Rect::new(x, y, w, h);

    let [bx0, bx1, by0, by1] = mm.bounds;
    let [vx0, vx1, vy0, vy1] = mm.viewport;
    let nodes = mm.nodes.clone();
    let dim = theme.dim;
    let accent = theme.accent;

    let canvas = Canvas::default()
        .block(
            Block::bordered()
                .title(" map ")
                .border_type(theme.border_type)
                .border_style(Style::new().fg(theme.border)),
        )
        .marker(theme.marker)
        .x_bounds([bx0, bx1])
        .y_bounds([by0, by1])
        .paint(move |ctx| {
            ctx.draw(&Points {
                coords: nodes.as_slice(),
                color: dim,
            });
            ctx.layer();
            ctx.draw(&Rectangle {
                x: vx0,
                y: vy0,
                width: (vx1 - vx0).max(0.0),
                height: (vy1 - vy0).max(0.0),
                color: accent,
            });
        });
    frame.render_widget(Clear, area);
    frame.render_widget(canvas, area);
}

/// Bounds covering `vals` with 10% padding; never degenerate.
fn padded_bounds(vals: &[f64]) -> [f64; 2] {
    if vals.is_empty() {
        return [-20.0, 20.0];
    }
    let mut lo = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let mut hi = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if hi - lo < 1.0 {
        lo -= 10.0;
        hi += 10.0;
    }
    let pad = (hi - lo) * 0.1;
    [lo - pad, hi + pad]
}

/// Truncate a label so canvas text stays readable.
fn abbrev(s: &str) -> String {
    const MAX: usize = 16;
    if s.chars().count() > MAX {
        let head: String = s.chars().take(MAX - 1).collect();
        format!("{head}…")
    } else {
        s.to_string()
    }
}

/// Cold→hot colour for a density-heatmap level (0 = sparsest).
fn density_color(level: usize, levels: usize) -> Color {
    let ramp = [
        Color::Blue,
        Color::Cyan,
        Color::Green,
        Color::Yellow,
        Color::LightYellow,
        Color::LightRed,
        Color::Red,
        Color::White,
    ];
    let idx = if levels <= 1 {
        ramp.len() - 1
    } else {
        level * (ramp.len() - 1) / (levels - 1)
    };
    ramp[idx.min(ramp.len() - 1)]
}

#[cfg(test)]
mod repro {
    use super::*;
    use crate::config::DatasetConfig;
    use crate::db::{ROCKS_DB_PATH, connect_read_optimized, connect_to_db};
    use crate::models::{NodeId, TripleId};
    use crate::tui::app::{App, Screen};
    use crate::tui::explorer::{Dir, EdgeView};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn test_cfg() -> DatasetConfig {
        toml::from_str(
            "name='x'\ndb_path='d'\n[input]\npath='p'\n[columns]\nsource=0\nrelation=1\ntarget=2\n",
        )
        .unwrap()
    }

    /// Render the explorer with the stats dashboard, minimap, and focus pulse all
    /// active over a synthetic working set — guards the new overlays against
    /// runtime panics without needing the real store. All three themes are drawn.
    #[test]
    fn renders_overlays_without_panicking() {
        use crate::tui::theme::ThemeKind;

        let path = std::env::temp_dir().join(format!("gt-ui-smoke-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let db = connect_to_db(path.to_str().unwrap()).unwrap();
        let cfg = test_cfg();
        let mut app = App::new(crate::db::GraphRepository::new(db), &cfg);
        app.screen = Screen::Explorer;

        // A small star graph plus a super-node so every code path has data.
        app.explorer.ws.add_node(NodeId("hub".into()), "Hub");
        for i in 0..5 {
            let t = format!("t{i}");
            app.explorer.ws.add_node(NodeId(t.clone()), t.clone());
            app.explorer.ws.add_edge(EdgeView {
                triple_id: TripleId(i as u64 + 1),
                source: NodeId("hub".into()),
                target: NodeId(t),
                relation: "/r/knows".into(),
            });
        }
        app.explorer.ws.select(NodeId("hub".into()));
        app.explorer.set_focus(NodeId("hub".into()));
        for _ in 0..10 {
            app.explorer.layout_tick();
        }
        app.show_stats = true;
        app.minimap_override = Some(true);

        let mut terminal = Terminal::new(TestBackend::new(180, 50)).unwrap();
        for (frame, kind) in [ThemeKind::Synthwave, ThemeKind::Matrix, ThemeKind::Mono]
            .into_iter()
            .enumerate()
        {
            app.theme = kind;
            app.anim_frame = frame as u64 * 4; // exercise different pulse phases
            terminal.draw(|f| render(f, &app)).unwrap();
        }
    }

    #[test]
    #[ignore = "real DB repro"]
    fn repro_first_click() {
        let db = connect_read_optimized(ROCKS_DB_PATH).unwrap();
        let cfg: DatasetConfig = toml::from_str(
            "name='x'\ndb_path='d'\n[input]\npath='p'\n[columns]\nsource=0\nrelation=1\ntarget=2\n",
        )
        .unwrap();
        let mut app = App::new(crate::db::GraphRepository::new(db), &cfg);
        app.screen = Screen::Explorer;
        app.explorer.seed(&app.repo, "/c/en/dog");
        eprintln!("seeded: {} nodes", app.explorer.ws.node_count());
        app.explorer.expand_selected(&app.repo, Dir::Both);
        let mut guard = 0;
        while app.explorer.ws.node_count() <= 700 && guard < 60 {
            app.explorer.ws.select_next();
            app.explorer.expand_selected(&app.repo, Dir::Both);
            guard += 1;
            eprintln!("expand {guard}: {} nodes", app.explorer.ws.node_count());
        }
        eprintln!(
            "grown: {} nodes, {} edges",
            app.explorer.ws.node_count(),
            app.explorer.ws.edge_count()
        );
        let mut terminal = Terminal::new(TestBackend::new(180, 50)).unwrap();
        for i in 0..20 {
            app.explorer.layout_tick();
            terminal.draw(|f| render(f, &app)).unwrap();
            eprintln!("frame {i} ok");
        }
        eprintln!("done");
    }
}
