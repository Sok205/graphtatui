use clap::{Parser, Subcommand, ValueEnum};

use crate::queries::Query;

#[derive(Parser, Debug)]
#[command(
    name = "Database2",
    about = "Graph DB over RocksDB — CLI, TUI, and interactive shell"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    Query {
        #[arg(value_enum)]
        kind: QueryKind,
        arg: String,
    },
    Tui,
    Import,
    Shell,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
pub enum QueryKind {
    Successors,
    CountSuccessors,
    Predecessors,
    CountPredecessors,
    Neighbors,
    CountNeighbors,
    DebugNodes,
    DebugKeys,
}

impl From<QueryKind> for Query {
    fn from(k: QueryKind) -> Self {
        match k {
            QueryKind::Successors => Query::Successors,
            QueryKind::CountSuccessors => Query::CountSuccessors,
            QueryKind::Predecessors => Query::Predecessors,
            QueryKind::CountPredecessors => Query::CountPredecessors,
            QueryKind::Neighbors => Query::Neighbors,
            QueryKind::CountNeighbors => Query::CountNeighbors,
            QueryKind::DebugNodes => Query::DebugNodes,
            QueryKind::DebugKeys => Query::DebugKeys,
        }
    }
}
