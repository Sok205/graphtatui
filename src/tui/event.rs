use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind,
};
use std::time::Duration;

use crate::db::GraphRepository;
use crate::models::NodeId;
use crate::queries::Query;
use crate::tui::app::{App, CanvasViewport, InputMode, QueryResult, ResultRow, Screen};
use crate::tui::explorer::Dir;

// Poll quickly while the layout animates, at ~10fps while the focus pulse runs,
// slowly when fully idle.
const ANIMATING_POLL: Duration = Duration::from_millis(33);
const PULSE_POLL: Duration = Duration::from_millis(100);
const IDLE_POLL: Duration = Duration::from_millis(250);

pub fn handle_events(app: &mut App) -> bool {
    let timeout = if app.is_loading() {
        PULSE_POLL
    } else if app.screen == Screen::Explorer {
        if app.explorer.is_settling() {
            ANIMATING_POLL
        } else if app.explorer.ws.selected().is_some() {
            PULSE_POLL
        } else {
            IDLE_POLL
        }
    } else {
        IDLE_POLL
    };
    if !event::poll(timeout).unwrap_or(false) {
        return true;
    }

    let evt = match event::read() {
        Ok(e) => e,
        Err(_) => return true,
    };
    match evt {
        Event::Key(key) if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat => {
            app.needs_redraw = true;

            // The help overlay swallows the next keypress (any key dismisses it).
            if app.show_help {
                app.show_help = false;
                return true;
            }

            // The inspector overlay is modal: it captures keys while open so a
            // single Esc closes it (before any global Esc handling).
            if app.inspector.is_some() {
                handle_inspector(app, key);
                return true;
            }
            // '?' opens help from navigation mode.
            if app.input_mode == InputMode::Navigating && key.code == KeyCode::Char('?') {
                app.show_help = true;
                return true;
            }

            if app.input_mode == InputMode::Navigating
                && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q'))
            {
                app.should_quit = true;
                return false;
            }

            if app.input_mode == InputMode::Navigating && key.code == KeyCode::Tab {
                app.toggle_screen();
                return true;
            }

            match app.screen {
                Screen::Queries => match app.input_mode {
                    InputMode::Navigating => handle_navigating(app, key),
                    InputMode::Editing => handle_editing(app, key),
                },
                Screen::Explorer => match app.input_mode {
                    InputMode::Navigating => handle_explorer_navigating(app, key),
                    InputMode::Editing => handle_explorer_editing(app, key),
                },
            }
        }
        Event::Mouse(me) => handle_mouse(app, me),
        Event::Resize(_, _) => app.needs_redraw = true,
        _ => {}
    }

    true
}

fn handle_navigating(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Down | KeyCode::Char('j') => {
            app.select_next();
        }
        KeyCode::Up | KeyCode::Char('k') => {
            app.select_previous();
        }
        KeyCode::Enter => {
            app.input_mode = InputMode::Editing;
            app.clear_input();
            app.status_msg = "Enter node ID (or limit for debug queries)".into();
        }
        _ => {}
    }
}

fn handle_editing(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.input_mode = InputMode::Navigating;
            app.clear_input();
            app.status_msg = "Ready".into();
        }
        KeyCode::Enter => {
            let selected = app.selected_query().map(|q| (q.label.clone(), q.query));
            if let Some((label, query)) = selected {
                let node_id = app.input_buffer.clone();
                if node_id.is_empty() {
                    app.status_msg = "Error: input cannot be empty".into();
                    return;
                }

                match execute_query(&app.repo, &query, &node_id) {
                    Ok(r) => {
                        let elapsed = r.elapsed_ms;
                        app.result = Some(r);
                        app.input_mode = InputMode::Navigating;
                        app.clear_input();
                        app.status_msg = format!("Query executed in {:.1}ms", elapsed);
                    }
                    Err(e) => {
                        app.result = Some(QueryResult {
                            title: format!("Error: {}", label),
                            rows: Vec::new(),
                            error: Some(format!("{}", e)),
                            elapsed_ms: 0.0,
                        });
                        app.input_mode = InputMode::Navigating;
                        app.clear_input();
                        app.status_msg = "Query failed".into();
                    }
                }
            }
        }
        KeyCode::Left => app.cursor_left(),
        KeyCode::Right => app.cursor_right(),
        KeyCode::Home => app.cursor_pos = 0,
        KeyCode::End => {
            let chars: Vec<char> = app.input_buffer.chars().collect();
            app.cursor_pos = chars.len();
        }
        KeyCode::Backspace => app.backspace(),
        KeyCode::Delete => app.delete_char(),
        KeyCode::Char(c) => app.insert_char(c),
        _ => {}
    }
}

fn execute_query(
    repo: &GraphRepository,
    query: &Query,
    raw_input: &str,
) -> Result<QueryResult, Box<dyn std::error::Error>> {
    use crate::db::{CF_NODES, CF_SUCCESSORS};
    use crate::models::KEY_SEPARATOR;
    use crate::queries;

    let start = std::time::Instant::now();

    // Debug queries take an integer limit, not a node id.
    let needs_resolve = !matches!(query, Query::DebugNodes | Query::DebugKeys);
    let resolved = if needs_resolve {
        queries::resolve_node_id(raw_input)
    } else {
        raw_input.to_string()
    };
    let node_id = resolved.as_str();

    let mut rows = Vec::new();
    let title = match query {
        Query::Successors => {
            let successors = queries::find_successors(repo, node_id)?;
            rows = successors
                .iter()
                .map(|e| {
                    let label = queries::get_node_label(repo, &e.target.0)
                        .unwrap_or_else(|| e.target.0.clone());
                    ResultRow {
                        label,
                        id: e.target.0.clone(),
                    }
                })
                .collect();
            format!("Successors of '{}'", node_id)
        }
        Query::CountSuccessors => {
            let count = queries::count_successors(repo, node_id)?;
            rows = vec![ResultRow {
                label: format!("Count: {}", count),
                id: String::new(),
            }];
            format!("Count successors of '{}'", node_id)
        }
        Query::Predecessors => {
            let predecessors = queries::find_predecessors(repo, node_id)?;
            rows = predecessors
                .iter()
                .map(|e| {
                    let label = queries::get_node_label(repo, &e.target.0)
                        .unwrap_or_else(|| e.target.0.clone());
                    ResultRow {
                        label,
                        id: e.target.0.clone(),
                    }
                })
                .collect();
            format!("Predecessors of '{}'", node_id)
        }
        Query::CountPredecessors => {
            let count = queries::count_predecessors(repo, node_id)?;
            rows = vec![ResultRow {
                label: format!("Count: {}", count),
                id: String::new(),
            }];
            format!("Count predecessors of '{}'", node_id)
        }
        Query::Neighbors => {
            let neighbors = queries::find_neighbors(repo, node_id)?;
            rows = neighbors
                .iter()
                .map(|e| {
                    let label = queries::get_node_label(repo, &e.target.0)
                        .unwrap_or_else(|| e.target.0.clone());
                    ResultRow {
                        label,
                        id: e.target.0.clone(),
                    }
                })
                .collect();
            format!("Neighbors of '{}'", node_id)
        }
        Query::CountNeighbors => {
            let count = queries::count_neighbors(repo, node_id)?;
            rows = vec![ResultRow {
                label: format!("Count: {}", count),
                id: String::new(),
            }];
            format!("Count neighbors of '{}'", node_id)
        }
        Query::DebugNodes => {
            let limit: usize = node_id.parse().unwrap_or(10);
            let cf = repo
                .db_handle()
                .cf_handle(CF_NODES)
                .ok_or("nodes column family not found")?;
            let iter = repo
                .db_handle()
                .iterator_cf(cf, rocksdb::IteratorMode::Start);
            for item in iter.take(limit) {
                let (key, value) = item?;
                let nid = String::from_utf8_lossy(&key);
                let raw: String = bincode::deserialize(&value).unwrap_or_default();
                let label = if raw.is_empty() { nid.to_string() } else { raw };
                rows.push(ResultRow {
                    label,
                    id: nid.to_string(),
                });
            }
            format!("First {} nodes", limit)
        }
        Query::DebugKeys => {
            let limit: usize = node_id.parse().unwrap_or(10);
            let cf = repo
                .db_handle()
                .cf_handle(CF_SUCCESSORS)
                .ok_or("successors column family not found")?;
            let iter = repo
                .db_handle()
                .iterator_cf(cf, rocksdb::IteratorMode::Start);
            for item in iter.take(limit) {
                let (key, _) = item?;
                if let Some(sep_pos) = key.iter().position(|&b| b == KEY_SEPARATOR) {
                    let node_part = String::from_utf8_lossy(&key[..sep_pos]);
                    rows.push(ResultRow {
                        label: format!("{:<30} | {:?}", node_part, &key[..sep_pos + 1]),
                        id: String::new(),
                    });
                } else {
                    rows.push(ResultRow {
                        label: format!("(no separator) | {:?}", key),
                        id: String::new(),
                    });
                }
            }
            format!("First {} raw keys in 'successors'", limit)
        }
        Query::Grandchildren => {
            let grandchildren = queries::find_grandchildren(repo, node_id)?;
            rows = grandchildren
                .iter()
                .map(|e| {
                    let label = queries::get_node_label(repo, &e.target.0)
                        .unwrap_or_else(|| e.target.0.clone());
                    ResultRow {
                        label,
                        id: e.target.0.clone(),
                    }
                })
                .collect();
            format!("Grandchildren of '{}'", node_id)
        }
        Query::Grandparents => {
            let grandparents = queries::find_grandparents(repo, node_id)?;
            rows = grandparents
                .iter()
                .map(|e| {
                    let label = queries::get_node_label(repo, &e.target.0)
                        .unwrap_or_else(|| e.target.0.clone());
                    ResultRow {
                        label,
                        id: e.target.0.clone(),
                    }
                })
                .collect();
            format!("Grandparents of '{}'", node_id)
        }
        Query::CountNodes => {
            let count = queries::count_nodes(repo)?;
            rows = vec![ResultRow {
                label: format!("Count: {}", count),
                id: String::new(),
            }];
            format!("All nodes in the database ({})", count)
        }
        Query::CountNoSuccessors => {
            let count = queries::count_no_successors(repo)?;
            rows = vec![ResultRow {
                label: format!("Count: {}", count),
                id: String::new(),
            }];
            format!("All nodes in the database ({})", count)
        }
        Query::CountNoPredecessors => {
            let count = queries::count_no_predecessors(repo)?;
            rows = vec![ResultRow {
                label: format!("Count: {}", count),
                id: String::new(),
            }];
            format!("All nodes in the database ({})", count)
        }
        Query::MostNeighbors => {
            let nodes = queries::most_neighbors(repo)?;
            rows = nodes
                .iter()
                .map(|e| {
                    let label = queries::get_node_label(repo, e).unwrap_or_else(|| e.clone());
                    ResultRow {
                        label,
                        id: e.clone(),
                    }
                })
                .collect();
            "Nodes with most neighbors: ".to_string()
        }
        Query::CountSingleNeighbor => {
            let count = queries::count_single_neighbor(repo)?;
            rows = vec![ResultRow {
                label: format!("Count: {}", count),
                id: String::new(),
            }];
            format!("All nodes in the database ({})", count)
        }
        // Query::Rename => {
        //     //
        // }
        Query::FindSimilar => {
            let nodes = queries::find_similar(repo, node_id)?;
            rows = nodes
                .iter()
                .map(|e| {
                    let label = queries::get_node_label(repo, e).unwrap_or_else(|| e.clone());
                    ResultRow {
                        label,
                        id: e.clone(),
                    }
                })
                .collect();
            format!("Similar nodes to '{}'", node_id)
        }
        Query::Related => {
            let parts: Vec<&str> = raw_input.split_whitespace().collect();
            let node1_id = parts.first().ok_or("no node1_id found")?;
            let node2_id = parts.get(1).ok_or("no node2_id found")?;

            match queries::check_relation(repo, node1_id, node2_id)? {
                Some(path) => {
                    rows = path
                        .iter()
                        .map(|e| {
                            let label =
                                queries::get_node_label(repo, e).unwrap_or_else(|| e.clone());
                            ResultRow {
                                label,
                                id: e.clone(),
                            }
                        })
                        .collect();
                    format!("Path length: '{}'", path.len() - 1)
                }
                None => {
                    format!("No path found between '{}' and '{}'", node1_id, node2_id)
                }
            }
        }
        _ => "".to_string(),
    };

    let elapsed = start.elapsed();

    Ok(QueryResult {
        title,
        rows,
        error: None,
        elapsed_ms: elapsed.as_secs_f64() * 1000.0,
    })
}

fn handle_explorer_navigating(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Char('j') => {
            app.explorer.ws.select_next();
            app.explorer.reset_pan();
        }
        KeyCode::Char('k') => {
            app.explorer.ws.select_prev();
            app.explorer.reset_pan();
        }
        KeyCode::Char('e') => {
            app.explorer.expand_selected(&app.repo, Dir::Out);
        }
        KeyCode::Char('i') => {
            app.explorer.expand_selected(&app.repo, Dir::In);
        }
        KeyCode::Char('b') => {
            app.explorer.expand_selected(&app.repo, Dir::Both);
        }
        KeyCode::Char('+') | KeyCode::Char('=') => app.explorer.zoom_in(),
        KeyCode::Char('-') | KeyCode::Char('_') => app.explorer.zoom_out(),
        KeyCode::Char('0') => app.explorer.reset_view(),
        KeyCode::Char('s') => app.toggle_stats(),
        KeyCode::Char('M') => app.toggle_minimap(),
        KeyCode::Char('t') => app.cycle_theme(),
        // Step back through the focus history.
        KeyCode::Char('u') | KeyCode::Backspace => {
            app.explorer.back();
        }
        // Esc backs out: cancel a pending node load, else close the stats panel,
        // else frame the whole graph again (the reflexive "get me out").
        KeyCode::Esc if app.is_loading() => app.close_node_search(),
        KeyCode::Esc if app.show_stats => app.show_stats = false,
        KeyCode::Esc => {
            app.explorer.reset_view();
            app.explorer.status = "Reset to overview".into();
        }
        KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down => pan_with_key(app, key.code),
        KeyCode::Char('x') => {
            if let Some(sel) = app.explorer.ws.selected().cloned() {
                app.explorer.dismiss(&sel);
            }
        }
        KeyCode::Char('p') => {
            if let Some(sel) = app.explorer.ws.selected().cloned() {
                if app.explorer.ws.is_pinned(&sel) {
                    app.explorer.ws.unpin(&sel);
                    app.explorer.status = format!("Unpinned '{}'", sel.0);
                } else {
                    app.explorer.ws.pin(sel.clone());
                    app.explorer.status = format!("Pinned '{}'", sel.0);
                }
            }
        }
        KeyCode::Char('/') => app.open_node_search(),
        KeyCode::Enter => {
            // Enter expands a super-node (it has no inspectable record);
            // otherwise it opens the inspector for the selected real node.
            let is_super = app
                .explorer
                .ws
                .selected()
                .map(|s| app.explorer.is_super(s))
                .unwrap_or(false);
            if is_super {
                app.explorer.expand_selected(&app.repo, Dir::Both);
            } else {
                app.toggle_inspector();
            }
        }
        _ => {}
    }
}

/// Key handling while the node inspector overlay is open (modal). Two pages:
/// Relations (counts, scrollable) and Neighbors (selectable, Enter hops to one);
/// Tab switches between them.
fn handle_inspector(app: &mut App, key: KeyEvent) {
    use crate::tui::inspector::InspectorView;
    let view = app.inspector.as_ref().map(|d| d.view);
    match key.code {
        KeyCode::Esc => app.close_inspector(),
        KeyCode::Tab => {
            if let Some(d) = app.inspector.as_mut() {
                d.toggle_view();
            }
        }
        KeyCode::Char('1') => {
            if let Some(d) = app.inspector.as_mut() {
                d.view = InspectorView::Relations;
            }
        }
        KeyCode::Char('2') => {
            if let Some(d) = app.inspector.as_mut() {
                d.view = InspectorView::Neighbors;
            }
        }
        KeyCode::Char('m') => app.cycle_count_mode(),
        KeyCode::Enter => match view {
            Some(InspectorView::Neighbors) => {
                let id = app
                    .inspector
                    .as_ref()
                    .and_then(|d| d.selected_neighbor_id())
                    .map(str::to_string);
                if let Some(id) = id {
                    app.goto_node(&id);
                } else {
                    app.close_inspector();
                }
            }
            _ => app.close_inspector(),
        },
        KeyCode::Up | KeyCode::Char('k') => {
            if let Some(d) = app.inspector.as_mut() {
                match d.view {
                    InspectorView::Neighbors => d.nbr_prev(),
                    InspectorView::Relations => d.scroll_up(),
                }
            }
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if let Some(d) = app.inspector.as_mut() {
                match d.view {
                    InspectorView::Neighbors => d.nbr_next(),
                    InspectorView::Relations => d.scroll_down(1),
                }
            }
        }
        _ => {}
    }
}

/// Pan the explorer view by 15% of the visible span in the arrow direction.
fn pan_with_key(app: &mut App, code: KeyCode) {
    let Some(vp) = app.last_canvas_viewport.get() else {
        return;
    };
    let step_x = (0.15 * (vp.x_bounds[1] - vp.x_bounds[0])) as f32;
    let step_y = (0.15 * (vp.y_bounds[1] - vp.y_bounds[0])) as f32;
    match code {
        KeyCode::Left => app.explorer.pan_by(-step_x, 0.0),
        KeyCode::Right => app.explorer.pan_by(step_x, 0.0),
        KeyCode::Up => app.explorer.pan_by(0.0, step_y),
        KeyCode::Down => app.explorer.pan_by(0.0, -step_y),
        _ => {}
    }
}

fn handle_explorer_editing(app: &mut App, key: KeyEvent) {
    let Some(finder) = app.node_search.as_mut() else {
        // No finder active — fall back to closing edit mode.
        app.close_node_search();
        return;
    };
    match key.code {
        KeyCode::Esc => {
            app.close_node_search();
            app.status_msg = "Ready".into();
        }
        KeyCode::Enter => {
            let id = finder.selected_id().map(str::to_string);
            if let Some(id) = id {
                app.close_node_search();
                app.explorer.seed(&app.repo, &id);
            } else {
                app.close_node_search();
            }
        }
        KeyCode::Up => finder.select_prev(),
        KeyCode::Down => finder.select_next(),
        KeyCode::Backspace => finder.pop_char(),
        KeyCode::Char(c) => finder.push_char(c),
        _ => {}
    }
}

/// Left-click on the explorer canvas selects the node nearest the click.
fn handle_mouse(app: &mut App, me: MouseEvent) {
    if app.screen != Screen::Explorer {
        return;
    }
    match me.kind {
        MouseEventKind::ScrollUp => {
            app.explorer.zoom_in();
            app.needs_redraw = true;
            return;
        }
        MouseEventKind::ScrollDown => {
            app.explorer.zoom_out();
            app.needs_redraw = true;
            return;
        }
        MouseEventKind::Down(MouseButton::Left) => {}
        _ => return,
    }
    app.needs_redraw = true;
    let Some(vp) = app.last_canvas_viewport.get() else {
        return;
    };
    let area = vp.area;
    let x_span = vp.x_bounds[1] - vp.x_bounds[0];
    let y_span = vp.y_bounds[1] - vp.y_bounds[0];
    if area.width == 0 || area.height == 0 || x_span <= 0.0 || y_span <= 0.0 {
        return;
    }

    // Project each node into screen space and pick the one nearest the click,
    // so the hit-test matches what the user sees (aspect distortion included).
    let candidates: Vec<(NodeId, f64, f64)> = {
        let positions = app.explorer.positions();
        app.explorer
            .ws
            .nodes()
            .iter()
            .filter_map(|n| {
                positions
                    .get(&n.id)
                    .map(|p| (n.id.clone(), p.x as f64, p.y as f64))
            })
            .collect()
    };
    if let Some(id) = nearest_node_to_click(vp, &candidates, me.column, me.row) {
        // Clicking a node goes to its graph view: re-centre on it, select it,
        // and reveal its neighbourhood.
        app.explorer.reset_pan();
        app.explorer.ws.select(id);
        app.explorer.expand_selected(&app.repo, Dir::Both);
    }
}

fn nearest_node_to_click(
    vp: CanvasViewport,
    nodes: &[(NodeId, f64, f64)],
    col: u16,
    row: u16,
) -> Option<NodeId> {
    let area = vp.area;
    let x_span = vp.x_bounds[1] - vp.x_bounds[0];
    let y_span = vp.y_bounds[1] - vp.y_bounds[0];
    if area.width == 0 || area.height == 0 || x_span <= 0.0 || y_span <= 0.0 {
        return None;
    }
    let mut best_d = f64::INFINITY;
    let mut best: Option<NodeId> = None;
    for (id, px, py) in nodes {
        let fx = (px - vp.x_bounds[0]) / x_span;
        let fy = (vp.y_bounds[1] - py) / y_span;
        let sx = area.x as f64 + fx * area.width as f64;
        let sy = area.y as f64 + fy * area.height as f64;
        let d = (sx - col as f64).powi(2) + (sy - row as f64).powi(2);
        if d < best_d {
            best_d = d;
            best = Some(id.clone());
        }
    }

    match best {
        Some(id) if best_d <= 16.0 => Some(id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    fn viewport() -> CanvasViewport {
        CanvasViewport {
            area: Rect::new(0, 0, 100, 50),
            x_bounds: [0.0, 100.0],
            y_bounds: [0.0, 50.0],
        }
    }

    #[test]
    fn click_selects_nearest_node_with_y_flip() {
        let nodes = vec![
            (NodeId("a".into()), 0.0, 50.0),
            (NodeId("b".into()), 100.0, 0.0),
        ];
        assert_eq!(
            nearest_node_to_click(viewport(), &nodes, 1, 1),
            Some(NodeId("a".into()))
        );
        assert_eq!(
            nearest_node_to_click(viewport(), &nodes, 98, 49),
            Some(NodeId("b".into()))
        );
    }

    #[test]
    fn click_with_no_nodes_selects_nothing() {
        assert_eq!(nearest_node_to_click(viewport(), &[], 10, 10), None);
    }

    #[test]
    fn click_far_from_any_node_is_a_miss() {
        let nodes = vec![
            (NodeId("a".into()), 0.0, 50.0),
            (NodeId("b".into()), 100.0, 0.0),
        ];
        assert_eq!(nearest_node_to_click(viewport(), &nodes, 50, 25), None);
    }
}
