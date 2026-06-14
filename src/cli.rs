use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "graphtatui",
    version,
    about = "Terminal-native graph explorer for arbitrary triple datasets"
)]
pub struct Cli {
    /// Path to the dataset config (TOML).
    #[arg(long, default_value = "./dataset.toml", global = true)]
    pub config: String,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Import the dataset described by --config into RocksDB.
    Import,

    /// Run a single query.
    Query {
        /// Query name or numeric alias (e.g. successors, neighbors, 5).
        name: String,
        /// Positional arguments for the query (node ids, etc.).
        #[arg(num_args = 0..)]
        args: Vec<String>,
        /// Restrict adjacency queries to a single relation.
        #[arg(long)]
        relation: Option<String>,
    },

    /// Breadth-first traversal along one relation to an exact distance.
    Traverse {
        node: String,
        relation: String,
        distance: u64,
    },

    /// Launch the interactive terminal explorer.
    Tui,

    /// Inspect a data file and print a suggested dataset.toml (does not import).
    Peek {
        /// Path to the data file to inspect.
        path: String,
    },
}
