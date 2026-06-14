use crate::db::GraphRepository;
use crate::tui::explorer::Explorer;
use ratatui::layout::Rect;
use std::cell::Cell;

/// Working-set size above which the minimap auto-shows.
pub const MINIMAP_AUTO_NODES: usize = 40;

/// What the user is currently doing in the TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMode {
    #[default]
    Navigating,
    Editing,
}

/// Geometry of the last-rendered explorer canvas, used to hit-test mouse clicks
/// back to world coordinates.
#[derive(Debug, Clone, Copy)]
pub struct CanvasViewport {
    /// Inner drawing area of the canvas, in terminal cells.
    pub area: Rect,
    pub x_bounds: [f64; 2],
    pub y_bounds: [f64; 2],
}

pub struct App {
    pub should_quit: bool,
    pub input_mode: InputMode,

    // Command-palette text (`:`), reused for palette input; Some cursor while open.
    pub input_buffer: String,
    pub cursor_pos: usize,
    // Whether the command palette is open.
    pub palette_open: bool,

    // Status / error bar
    pub status_msg: String,

    // The graph explorer state.
    pub explorer: Explorer,

    // Shared, opened-once database handle.
    pub repo: GraphRepository,

    // Geometry of the last explorer canvas render, for mouse hit-testing.
    pub last_canvas_viewport: Cell<Option<CanvasViewport>>,

    // Set when state changed and the screen should be redrawn.
    pub needs_redraw: bool,

    // Whether the help overlay is currently shown.
    pub show_help: bool,

    // Active fuzzy node finder (Some while the explorer search overlay is open).
    pub node_search: Option<crate::tui::search::NodeFinder>,

    // Open node inspector overlay snapshot (Some while shown).
    pub inspector: Option<crate::tui::inspector::InspectorData>,

    // Count mode for the inspector; persists across opens.
    pub count_mode: crate::tui::inspector::CountMode,

    // Active chrome theme (cycled with `t`).
    pub theme: crate::tui::theme::ThemeKind,

    // Whether the working-set stats dashboard overlay is shown (`s`).
    pub show_stats: bool,

    // Minimap visibility override: None = auto, Some(b) = forced (`M`).
    pub minimap_override: Option<bool>,

    // Monotonic animation frame counter, advanced by the run loop's steady tick
    // and read for the focus-node pulse.
    pub anim_frame: u64,

    // Pending background node-list load for the fuzzy finder (Some while a worker
    // thread is scanning the store, so the UI never blocks on a large dataset).
    pub node_load: Option<std::sync::mpsc::Receiver<Vec<(String, String)>>>,
}

impl App {
    pub fn new(repo: GraphRepository, cfg: &crate::config::DatasetConfig) -> Self {
        let theme = cfg
            .viz
            .theme
            .as_deref()
            .and_then(crate::tui::theme::ThemeKind::from_config_str)
            .unwrap_or_default();

        Self {
            should_quit: false,
            input_mode: InputMode::Navigating,
            input_buffer: String::new(),
            cursor_pos: 0,
            palette_open: false,
            status_msg: String::from("Ready"),
            explorer: Explorer::with_config(cfg),
            repo,
            last_canvas_viewport: Cell::new(None),
            needs_redraw: true,
            show_help: false,
            node_search: None,
            inspector: None,
            count_mode: crate::tui::inspector::CountMode::default(),
            theme,
            show_stats: false,
            minimap_override: None,
            anim_frame: 0,
            node_load: None,
        }
    }

    /// Open the command palette (`:`).
    pub fn open_palette(&mut self) {
        self.palette_open = true;
        self.input_mode = InputMode::Editing;
        self.clear_input();
    }

    /// Close the command palette without running anything.
    pub fn close_palette(&mut self) {
        self.palette_open = false;
        self.input_mode = InputMode::Navigating;
        self.clear_input();
    }

    /// Parse and execute the current palette line, then close the palette.
    pub fn run_palette(&mut self) {
        let line = self.input_buffer.trim().to_string();
        self.close_palette();
        if line.is_empty() {
            return;
        }
        match crate::tui::palette::parse(&line) {
            Ok(cmd) => self.exec_palette(cmd),
            Err(e) => self.explorer.status = format!("palette: {e}"),
        }
    }

    /// Run a parsed palette command, rendering results into the graph.
    fn exec_palette(&mut self, cmd: crate::tui::palette::Command) {
        use crate::models::NodeId;
        use crate::queries;
        use crate::tui::palette::{Command, Dir, RelFilter};

        self.explorer.clear_highlight();
        match cmd {
            Command::Help => self.show_help = true,
            Command::Seed(n) => {
                self.explorer.reset_pan();
                self.explorer.seed(&self.repo, &n);
            }
            Command::Path(a, b) => {
                let ra = queries::resolve_node_id(&a);
                let rb = queries::resolve_node_id(&b);
                match queries::check_relation(&self.repo, &ra, &rb) {
                    Ok(Some(path)) => {
                        let n = self.explorer.run_path(&self.repo, &path);
                        self.explorer.status = format!("Path {a} → {b}: {n} node(s)");
                    }
                    Ok(None) => {
                        self.explorer.status = format!("No path between '{a}' and '{b}'");
                    }
                    Err(e) => self.explorer.status = format!("path: {e}"),
                }
            }
            Command::Neighbors {
                node,
                filters,
                depth,
            } => {
                let target = node
                    .map(|s| NodeId(queries::resolve_node_id(&s)))
                    .or_else(|| self.explorer.ws.selected().cloned());
                match target {
                    Some(t) => {
                        let n = self
                            .explorer
                            .run_neighbors(&self.repo, t.clone(), &filters, depth);
                        self.explorer.status = format!("Added {n} node(s) around '{}'", t.0);
                    }
                    None => {
                        self.explorer.status =
                            "neighbors: give a node id or select one first".into();
                    }
                }
            }
            Command::Traverse {
                node,
                relation,
                depth,
            } => {
                // Traversal along one relation is a single-filter expansion.
                let t = NodeId(queries::resolve_node_id(&node));
                let filters = vec![RelFilter {
                    relation,
                    dir: Dir::Both,
                }];
                let n = self
                    .explorer
                    .run_neighbors(&self.repo, t.clone(), &filters, depth);
                self.explorer.status = format!("Traversed from '{}': {n} node(s)", t.0);
            }
        }
    }

    /// Whether a background node-list load is in flight.
    pub fn is_loading(&self) -> bool {
        self.node_load.is_some()
    }

    /// If a background node load has finished, build the finder from it. Returns
    /// true when something changed (so the caller can request a redraw).
    pub fn poll_async(&mut self) -> bool {
        let Some(rx) = &self.node_load else {
            return false;
        };
        match rx.try_recv() {
            Ok(nodes) => {
                let finder = crate::tui::search::NodeFinder::new(nodes);
                self.status_msg =
                    format!("Search {} nodes — type to filter", finder.candidate_count());
                self.node_search = Some(finder);
                self.input_mode = InputMode::Editing;
                self.node_load = None;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                // Worker died without sending — drop the pending load.
                self.status_msg = "Node load failed".into();
                self.node_load = None;
                true
            }
        }
    }

    /// Cycle to the next chrome theme.
    pub fn cycle_theme(&mut self) {
        self.theme = self.theme.next();
        self.status_msg = format!("Theme: {}", self.theme.label());
        self.explorer.status = format!("Theme: {}", self.theme.label());
    }

    /// Toggle the working-set stats dashboard overlay.
    pub fn toggle_stats(&mut self) {
        self.show_stats = !self.show_stats;
    }

    /// Whether the minimap would show on its own: large enough working set, or
    /// zoomed in past the fit-all level.
    pub fn minimap_auto(&self) -> bool {
        self.explorer.ws.node_count() > MINIMAP_AUTO_NODES || self.explorer.zoom() > 1.0
    }

    /// Effective minimap visibility: the manual override if set, else the auto rule.
    pub fn minimap_visible(&self) -> bool {
        self.minimap_override.unwrap_or_else(|| self.minimap_auto())
    }

    /// Force the minimap on/off (flips the current effective visibility).
    pub fn toggle_minimap(&mut self) {
        self.minimap_override = Some(!self.minimap_visible());
    }

    /// Toggle the node inspector for the currently selected explorer node.
    pub fn toggle_inspector(&mut self) {
        if self.inspector.is_some() {
            self.close_inspector();
        } else {
            self.open_inspector();
        }
    }

    /// Build an inspector snapshot for the selected node and show it. Sets a
    /// status hint and does nothing when nothing is selected or the breakdown
    /// scan fails.
    pub fn open_inspector(&mut self) {
        use crate::queries::{self, RelationCounts};
        use std::collections::{HashMap, HashSet};

        let Some(node) = self.explorer.ws.selected().cloned() else {
            self.explorer.status = "Select a node first (j/k)".into();
            return;
        };
        // Super-nodes have no DB record — expand them with `e` instead.
        if self.explorer.is_super(&node) {
            self.explorer.status = "Group node — press e to expand it".into();
            return;
        }
        let id = node.0.clone();
        let label = self
            .explorer
            .ws
            .label(&node)
            .map(str::to_string)
            .or_else(|| queries::get_node_label(&self.repo, &id))
            .unwrap_or_else(|| id.clone());

        let degree = queries::get_degree(&self.repo, &id);
        let global = match queries::relation_breakdown(&self.repo, &id) {
            Ok(g) => g,
            Err(e) => {
                self.explorer.status = format!("Inspector: {e}");
                return;
            }
        };

        // Local counts from the working set: distinct neighbours per relation,
        // split by direction, plus the distinct-neighbour total.
        let mut out: HashMap<String, HashSet<String>> = HashMap::new();
        let mut inc: HashMap<String, HashSet<String>> = HashMap::new();
        let mut neighbours: HashSet<String> = HashSet::new();
        for e in self.explorer.ws.edges() {
            if e.source == node {
                out.entry(e.relation.clone())
                    .or_default()
                    .insert(e.target.0.clone());
                neighbours.insert(e.target.0.clone());
            } else if e.target == node {
                inc.entry(e.relation.clone())
                    .or_default()
                    .insert(e.source.0.clone());
                neighbours.insert(e.source.0.clone());
            }
        }
        let relations: HashSet<String> = out.keys().chain(inc.keys()).cloned().collect();
        let local: Vec<RelationCounts> = relations
            .into_iter()
            .map(|r| RelationCounts {
                out: out.get(&r).map_or(0, |s| s.len() as u64),
                in_: inc.get(&r).map_or(0, |s| s.len() as u64),
                relation: r,
            })
            .collect();

        // Full neighbour list (from the store), so the inspector can hop to any
        // connected node — even ones not yet pulled into the working set.
        let neighbor_entries = self.build_neighbor_entries(&id);

        let data = crate::tui::inspector::InspectorData::build(
            id,
            label,
            degree,
            global,
            local,
            neighbours.len() as u64,
            neighbor_entries,
        );
        self.inspector = Some(data);
    }

    /// Collect the focused node's neighbours from the store as inspector rows:
    /// successors and predecessors, deduplicated by node, labelled, capped.
    fn build_neighbor_entries(&self, id: &str) -> Vec<crate::tui::inspector::NeighborEntry> {
        use crate::models::NodeId;
        use crate::queries;
        use std::collections::HashSet;
        const NEIGHBOR_CAP: usize = 500;

        let mut seen: HashSet<String> = HashSet::new();
        let mut entries: Vec<crate::tui::inspector::NeighborEntry> = Vec::new();

        let mut push = |edges: Vec<crate::models::Edge>, outgoing: bool, app: &App| {
            for e in edges {
                let nid = e.target.0;
                if !seen.insert(nid.clone()) {
                    continue;
                }
                let label = queries::get_node_label(&app.repo, &nid).unwrap_or_else(|| nid.clone());
                let loaded = app.explorer.ws.contains_node(&NodeId(nid.clone()));
                entries.push(crate::tui::inspector::NeighborEntry {
                    id: nid,
                    label,
                    relation: e.relation,
                    outgoing,
                    loaded,
                });
            }
        };

        push(
            queries::find_successors(&self.repo, id).unwrap_or_default(),
            true,
            self,
        );
        push(
            queries::find_predecessors(&self.repo, id).unwrap_or_default(),
            false,
            self,
        );

        // Group by relation, then label, for a predictable list.
        entries.sort_by(|a, b| {
            a.relation
                .cmp(&b.relation)
                .then_with(|| a.label.cmp(&b.label))
        });
        entries.truncate(NEIGHBOR_CAP);
        entries
    }

    /// Navigate to a connected node from the inspector: add it to the working
    /// set (if absent), focus and expand it, and re-centre the view.
    pub fn goto_node(&mut self, id: &str) {
        self.explorer.reset_pan();
        self.explorer.seed(&self.repo, id);
        self.explorer
            .expand_selected(&self.repo, crate::tui::explorer::Dir::Both);
        self.close_inspector();
        self.status_msg = format!("Jumped to '{id}'");
    }

    /// Close the node inspector overlay.
    pub fn close_inspector(&mut self) {
        self.inspector = None;
    }

    /// Cycle the inspector count mode (no-op when the overlay is closed).
    pub fn cycle_count_mode(&mut self) {
        self.count_mode = self.count_mode.next();
    }

    /// Open the fuzzy node finder. The candidate set is loaded on a background
    /// thread (the store can hold 100k+ nodes), so the UI shows a spinner instead
    /// of freezing; `poll_async` swaps in the finder once it's ready.
    pub fn open_node_search(&mut self) {
        if self.node_search.is_some() || self.node_load.is_some() {
            return;
        }
        let repo = self.repo.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let nodes = crate::queries::load_all_nodes(&repo).unwrap_or_default();
            let _ = tx.send(nodes);
        });
        self.node_load = Some(rx);
        self.status_msg = "Loading nodes…".into();
    }

    /// Close the fuzzy node finder (and cancel any in-flight background load).
    pub fn close_node_search(&mut self) {
        self.node_search = None;
        self.node_load = None;
        self.input_mode = InputMode::Navigating;
    }

    /// Move cursor in input buffer.
    pub fn cursor_left(&mut self) {
        if !self.input_buffer.is_empty() && self.cursor_pos > 0 {
            self.cursor_pos -= 1;
        }
    }

    pub fn cursor_right(&mut self) {
        let chars: Vec<char> = self.input_buffer.chars().collect();
        if self.cursor_pos < chars.len() {
            self.cursor_pos += 1;
        }
    }

    pub fn insert_char(&mut self, ch: char) {
        let chars: Vec<char> = self.input_buffer.chars().collect();
        let byte_pos: usize = chars[..self.cursor_pos].iter().map(|c| c.len_utf8()).sum();
        self.input_buffer.insert(byte_pos, ch);
        self.cursor_pos += 1;
    }

    pub fn delete_char(&mut self) {
        let chars: Vec<char> = self.input_buffer.chars().collect();
        if self.cursor_pos < chars.len() {
            let byte_pos: usize = chars[..self.cursor_pos].iter().map(|c| c.len_utf8()).sum();
            self.input_buffer.remove(byte_pos);
        }
    }

    pub fn backspace(&mut self) {
        if !self.input_buffer.is_empty() && self.cursor_pos > 0 {
            let chars: Vec<char> = self.input_buffer.chars().collect();
            let byte_pos: usize = chars[..self.cursor_pos - 1]
                .iter()
                .map(|c| c.len_utf8())
                .sum();
            self.input_buffer.remove(byte_pos);
            self.cursor_pos -= 1;
        }
    }

    pub fn clear_input(&mut self) {
        self.input_buffer.clear();
        self.cursor_pos = 0;
    }
}
