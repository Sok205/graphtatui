use crate::db::GraphRepository;
use crate::queries::Query;
use crate::tui::explorer::Explorer;
use ratatui::layout::Rect;
use ratatui::widgets::ListState;
use std::cell::Cell;
use std::fmt;

/// A result row to display in the results panel.
#[derive(Debug, Clone)]
pub struct ResultRow {
    pub label: String,
    pub id: String,
}

/// The overall result of executing a query.
#[derive(Debug, Clone, Default)]
pub struct QueryResult {
    pub title: String,
    pub rows: Vec<ResultRow>,
    pub error: Option<String>,
    pub elapsed_ms: f64,
}

/// What the user is currently doing in the TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMode {
    #[default]
    Navigating,
    Editing,
}

/// Which top-level screen is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Screen {
    #[default]
    Queries,
    Explorer,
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

    // Query selection list
    pub query_list_state: ListState,
    pub query_items: Vec<QueryItem>,

    // Input buffer for node_id argument
    pub input_buffer: String,
    pub cursor_pos: usize,

    // Latest query result
    pub result: Option<QueryResult>,

    // Status / error bar
    pub status_msg: String,

    // Which screen is active, and the graph explorer state.
    pub screen: Screen,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryItem {
    pub label: String,
    pub query: Query,
}

impl fmt::Display for QueryItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.label)
    }
}

impl App {
    pub fn new(repo: GraphRepository, cfg: &crate::config::DatasetConfig) -> Self {
        let query_items = vec![
            QueryItem {
                label: "successors".into(),
                query: Query::Successors,
            },
            QueryItem {
                label: "count-successors".into(),
                query: Query::CountSuccessors,
            },
            QueryItem {
                label: "predecessors".into(),
                query: Query::Predecessors,
            },
            QueryItem {
                label: "count-predecessors".into(),
                query: Query::CountPredecessors,
            },
            QueryItem {
                label: "neighbors".into(),
                query: Query::Neighbors,
            },
            QueryItem {
                label: "count-neighbors".into(),
                query: Query::CountNeighbors,
            },
            QueryItem {
                label: "grandchildren".into(),
                query: Query::Grandchildren,
            },
            QueryItem {
                label: "grandparents".into(),
                query: Query::Grandparents,
            },
            QueryItem {
                label: "count-nodes".into(),
                query: Query::CountNodes,
            },
            QueryItem {
                label: "count-no-successors".into(),
                query: Query::CountNoSuccessors,
            },
            QueryItem {
                label: "count-no-predecessors".into(),
                query: Query::CountNoPredecessors,
            },
            QueryItem {
                label: "most-neighbors".into(),
                query: Query::MostNeighbors,
            },
            QueryItem {
                label: "rename".into(),
                query: Query::Rename,
            },
            QueryItem {
                label: "find-similar".into(),
                query: Query::FindSimilar,
            },
            QueryItem {
                label: "related".into(),
                query: Query::Related,
            },
            QueryItem {
                label: "debug-nodes".into(),
                query: Query::DebugNodes,
            },
            QueryItem {
                label: "debug-keys".into(),
                query: Query::DebugKeys,
            },
        ];

        let mut query_list_state = ListState::default();
        query_list_state.select(Some(0));

        Self {
            should_quit: false,
            input_mode: InputMode::Navigating,
            query_list_state,
            query_items,
            input_buffer: String::new(),
            cursor_pos: 0,
            result: None,
            status_msg: String::from("Ready"),
            screen: Screen::default(),
            explorer: Explorer::with_config(cfg),
            repo,
            last_canvas_viewport: Cell::new(None),
            needs_redraw: true,
            show_help: false,
            node_search: None,
        }
    }

    /// Open the fuzzy node finder, loading the candidate node set on first use.
    pub fn open_node_search(&mut self) {
        let nodes = crate::queries::load_all_nodes(&self.repo).unwrap_or_default();
        let finder = crate::tui::search::NodeFinder::new(nodes);
        self.status_msg = format!("Search {} nodes — type to filter", finder.candidate_count());
        self.node_search = Some(finder);
        self.input_mode = InputMode::Editing;
    }

    /// Close the fuzzy node finder.
    pub fn close_node_search(&mut self) {
        self.node_search = None;
        self.input_mode = InputMode::Navigating;
    }

    /// Get the currently selected query item, if any.
    pub fn selected_query(&self) -> Option<&QueryItem> {
        self.query_list_state
            .selected()
            .and_then(|i| self.query_items.get(i))
    }

    /// Move selection up.
    pub fn select_previous(&mut self) {
        if self.input_mode != InputMode::Navigating {
            return;
        }
        if let Some(i) = self.query_list_state.selected()
            && i > 0 {
                self.query_list_state.select(Some(i - 1));
            }
    }

    /// Move selection down.
    pub fn select_next(&mut self) {
        if self.input_mode != InputMode::Navigating {
            return;
        }
        if let Some(i) = self.query_list_state.selected()
            && i + 1 < self.query_items.len() {
                self.query_list_state.select(Some(i + 1));
            }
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

    /// Switch between the query and explorer screens.
    pub fn toggle_screen(&mut self) {
        self.screen = match self.screen {
            Screen::Queries => Screen::Explorer,
            Screen::Explorer => Screen::Queries,
        };
        self.input_mode = InputMode::Navigating;
        self.clear_input();
    }
}
