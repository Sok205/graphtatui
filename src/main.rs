mod cli;
mod config;
mod db;
mod error;
mod import;
mod ingest;
mod models;
mod ntriples;
mod peek;
mod queries;
mod tui;
mod turtle;

use clap::Parser;
use cli::{Cli, Command};
use config::DatasetConfig;
use db::{CF_NAMES, GraphRepository, connect_read_optimized, connect_to_db};
use queries::Query;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    // `peek` inspects a raw file and needs no dataset config — handle it before
    // loading one (the whole point is that the config doesn't exist yet).
    if let Command::Peek { path } = &cli.command {
        print!("{}", peek::suggest(Path::new(path))?);
        return Ok(());
    }

    let cfg = DatasetConfig::load(Path::new(&cli.config))?;

    match cli.command {
        Command::Import => run_import(&cfg),
        Command::Query {
            name,
            args,
            relation,
        } => {
            let query = Query::try_from(name.as_str())
                .map_err(|e| format!("{e}\nUsage: graphtatui query <query> <args...>"))?;
            run_query(&cfg, query, &args, relation.as_deref())
        }
        Command::Traverse {
            node,
            relation,
            distance,
        } => run_traverse(&cfg, &node, &relation, distance),
        Command::Tui => tui::run(&cfg),
        Command::Peek { .. } => unreachable!("peek handled before config load"),
    }
}

fn run_import(cfg: &DatasetConfig) -> Result<(), Box<dyn std::error::Error>> {
    println!("Importing dataset '{}' from {}", cfg.name, cfg.input.path);
    // Import rebuilds the store from scratch. Always clear any existing store
    // first: reopening a previously-imported (and compacted) DB with the
    // bulk-load options fails with "db has more levels than options.num_levels".
    // remove_dir_all on a missing path is a no-op we ignore, so this is safe to
    // run unconditionally and can't leave a stale store behind.
    let db_path = Path::new(&cfg.db_path);
    match std::fs::remove_dir_all(db_path) {
        Ok(()) => println!(
            "Cleared existing store at {} for a fresh import",
            cfg.db_path
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }

    println!("Connecting to database at: {}", cfg.db_path);
    let database = connect_to_db(&cfg.db_path)?;
    println!("Database connection successful!");

    let mut stats = import::import_data(&database, cfg)?;

    println!("\n=== Post-import compaction ===");
    import::compact_all_cfs(&database, &mut stats);

    stats.print_summary();

    let size = import::dir_size(Path::new(&cfg.db_path));
    println!("DB on disk:      {}", import::format_bytes(size));

    println!("\n=== RocksDB Per-CF Stats ===");
    for name in CF_NAMES {
        let cf = match database.cf_handle(name) {
            Some(cf) => cf,
            None => continue,
        };
        let keys = database
            .property_value_cf(cf, "rocksdb.estimate-num-keys")
            .ok()
            .flatten()
            .unwrap_or_else(|| "?".into());
        let size = database
            .property_value_cf(cf, "rocksdb.total-sst-files-size")
            .ok()
            .flatten()
            .unwrap_or_else(|| "0".into());
        let mem = database
            .property_value_cf(cf, "rocksdb.cur-size-all-mem-tables")
            .ok()
            .flatten()
            .unwrap_or_else(|| "0".into());
        println!(
            "{:<16} keys≈{:<12} sst={:<12} memtable={}",
            name, keys, size, mem
        );
    }

    if let Ok(Some(s)) = database.property_value("rocksdb.dbstats") {
        println!("\n=== RocksDB DB Stats ===\n{}", s);
    }

    Ok(())
}

fn run_traverse(
    cfg: &DatasetConfig,
    node: &str,
    relation: &str,
    distance: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = GraphRepository::new(connect_read_optimized(&cfg.db_path)?);
    let node = queries::resolve_node_id(node);
    let start = std::time::Instant::now();
    println!("\n=== Query: traverse({node}, {relation}, {distance}) ===");
    let nodes = queries::traverse(&repo, &node, relation, distance)?;
    println!("Found {} node(s) at distance {}:", nodes.len(), distance);
    print_label_node_columns(&repo, &nodes);
    println!("Query executed in {:.4}s", start.elapsed().as_secs_f64());
    Ok(())
}

fn run_query(
    cfg: &DatasetConfig,
    query: Query,
    args: &[String],
    relation: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = GraphRepository::new(connect_read_optimized(&cfg.db_path)?);

    let resolve = |s: &str| {
        let r = queries::resolve_node_id(s);
        if r != s {
            println!("Resolved '{}' -> '{}'", s, r);
        }
        r
    };

    let node_arg = || -> Result<String, Box<dyn std::error::Error>> {
        let raw = args.first().ok_or("missing node argument")?;
        Ok(resolve(raw))
    };

    // Keep only edges matching the optional relation filter.
    let filter = |edges: Vec<models::Edge>| -> Vec<String> {
        edges
            .into_iter()
            .filter(|e| relation.is_none_or(|r| e.relation == r))
            .map(|e| e.target.0)
            .collect()
    };

    let start = std::time::Instant::now();

    match query {
        Query::Successors => {
            let arg = node_arg()?;
            println!("\n=== Query: find_successors({arg}) ===");
            let ids = filter(queries::find_successors(&repo, &arg)?);
            println!("Found {} successor(s):", ids.len());
            print_label_node_columns(&repo, &ids);
        }
        Query::CountSuccessors => {
            let arg = node_arg()?;
            println!("\n=== Query: count_successors({arg}) ===");
            if relation.is_some() {
                let ids = filter(queries::find_successors(&repo, &arg)?);
                println!("Successor count: {}", ids.len());
            } else {
                println!(
                    "Successor count: {}",
                    queries::count_successors(&repo, &arg)?
                );
            }
        }
        Query::Predecessors => {
            let arg = node_arg()?;
            println!("\n=== Query: find_predecessors({arg}) ===");
            let ids = filter(queries::find_predecessors(&repo, &arg)?);
            println!("Found {} predecessor(s):", ids.len());
            print_label_node_columns(&repo, &ids);
        }
        Query::CountPredecessors => {
            let arg = node_arg()?;
            println!("\n=== Query: count_predecessors({arg}) ===");
            if relation.is_some() {
                let ids = filter(queries::find_predecessors(&repo, &arg)?);
                println!("Predecessor count: {}", ids.len());
            } else {
                println!(
                    "Predecessor count: {}",
                    queries::count_predecessors(&repo, &arg)?
                );
            }
        }
        Query::Neighbors => {
            let arg = node_arg()?;
            println!("\n=== Query: find_neighbors({arg}) ===");
            let ids = filter(queries::find_neighbors(&repo, &arg)?);
            println!("Found {} neighbor(s):", ids.len());
            print_label_node_columns(&repo, &ids);
        }
        Query::CountNeighbors => {
            let arg = node_arg()?;
            println!("\n=== Query: count_neighbors({arg}) ===");
            if relation.is_some() {
                let ids = filter(queries::find_neighbors(&repo, &arg)?);
                println!("Neighbor count: {}", ids.len());
            } else {
                println!("Neighbor count: {}", queries::count_neighbors(&repo, &arg)?);
            }
        }
        Query::Grandchildren => {
            let arg = node_arg()?;
            println!("\n=== Query: grandchildren({arg}) ===");
            let ids = filter(queries::find_grandchildren(&repo, &arg)?);
            println!("Found {} grandchild(ren):", ids.len());
            print_label_node_columns(&repo, &ids);
        }
        Query::Grandparents => {
            let arg = node_arg()?;
            println!("\n=== Query: grandparents({arg}) ===");
            let ids = filter(queries::find_grandparents(&repo, &arg)?);
            println!("Found {} grandparent(s):", ids.len());
            print_label_node_columns(&repo, &ids);
        }
        Query::CountNodes => {
            println!("\n=== Query: count_nodes() ===");
            println!("Nodes count: {}", queries::count_nodes(&repo)?);
        }
        Query::CountNoSuccessors => {
            println!("\n=== Query: count_no_successors() ===");
            println!(
                "Nodes with no successors count: {}",
                queries::count_no_successors(&repo)?
            );
        }
        Query::CountNoPredecessors => {
            println!("\n=== Query: count_no_predecessors() ===");
            println!(
                "Nodes with no predecessors count: {}",
                queries::count_no_predecessors(&repo)?
            );
        }
        Query::MostNeighbors => {
            println!("\n=== Query: most_neighbors() ===");
            let nodes = queries::most_neighbors(&repo)?;
            println!("Found {} node(s) with most neighbors:", nodes.len());
            print_label_node_columns(&repo, &nodes);
        }
        Query::CountSingleNeighbor => {
            println!("\n=== Query: count_single_neighbor() ===");
            println!(
                "Nodes with a single neighbor count: {}",
                queries::count_single_neighbor(&repo)?
            );
        }
        Query::Rename => {
            let old_raw = args.first().ok_or("missing old_node_id")?;
            let new_raw = args.get(1).ok_or("missing new_node_id")?;
            let new_label = args.get(2).ok_or("missing new_node_label")?;
            let old_id = resolve(old_raw);
            let new_id = resolve(new_raw);
            println!("\n=== Query: rename({old_id} -> {new_id}, label: {new_label}) ===");
            queries::rename(&repo, &old_id, &new_id, new_label)?;
            println!("Rename successful");
        }
        Query::FindSimilar => {
            let arg = node_arg()?;
            println!("\n=== Query: find_similar({arg}) ===");
            let nodes = queries::find_similar(&repo, &arg)?;
            println!("Found {} similar node(s):", nodes.len());
            print_label_node_columns(&repo, &nodes);
        }
        Query::Related => {
            let arg1 = args.first().ok_or("missing arg1")?;
            let arg2 = args.get(1).ok_or("missing arg2")?;
            println!("\n=== Query: check_relation({arg1}, {arg2}) ===");
            match queries::check_relation(&repo, arg1, arg2)? {
                Some(path) => {
                    println!("Path length: {}", path.len() - 1);
                    print_label_node_columns(&repo, &path);
                }
                None => println!("No path found"),
            }
        }
        Query::DebugNodes => {
            let limit: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(10);
            queries::debug_list_nodes(&repo, limit)?;
        }
        Query::DebugKeys => {
            let limit: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(10);
            queries::debug_successors_keys(&repo, limit)?;
        }
    }

    println!("Query executed in {:.4}s", start.elapsed().as_secs_f64());
    Ok(())
}

fn print_label_node_columns(repo: &GraphRepository, node_ids: &[String]) {
    let labels: Vec<String> = node_ids
        .iter()
        .map(|id| queries::get_node_label(repo, id).unwrap_or_else(|| id.clone()))
        .collect();
    let max_len = labels.iter().map(|l| l.len()).max().unwrap_or(0);
    for (label, id) in labels.iter().zip(node_ids) {
        println!("  {:<width$}  {}", label, id, width = max_len);
    }
}
