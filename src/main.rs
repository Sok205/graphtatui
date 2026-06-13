mod config;
mod db;
mod import;
mod ingest;
mod models;
mod queries;
mod tui;

use db::{CF_NAMES, GraphRepository, ROCKS_DB_PATH, connect_to_db};
use queries::Query;
use std::env;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    // Dispatch: cargo run -- query <name> <arg>
    if args.len() >= 3 && args[1] == "query" {
        let query = Query::try_from(args[2].as_str())
            .map_err(|e| format!("{}\nUsage: cargo run -- query <query> <arg>", e))?;
        return run_query(query, &args[3..]);
    }

    // Dispatch: cargo run -- tui
    if args.len() >= 2 && args[1] == "tui" {
        return tui::run();
    }

    // Default: import pipeline
    let cfg = config::DatasetConfig::load(Path::new("./dataset.toml"))?;
    println!("Connecting to database at: {}", cfg.db_path);

    let database = connect_to_db(&cfg.db_path)?;
    println!("Database connection successful!");

    let mut stats = import::import_data(&database, &cfg)?;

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

    let _repo = GraphRepository::new(database);
    Ok(())
}

fn run_query(query: Query, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    println!("Connecting to database at: {}", ROCKS_DB_PATH);

    let database = connect_to_db(ROCKS_DB_PATH)?;
    println!("Database connection successful!");

    let repo = GraphRepository::new(database);

    let resolve = |s: &str| {
        let r = queries::resolve_node_id(s);
        if r != s {
            println!("Resolved '{}' -> '{}'", s, r);
        }
        r
    };

    let node_arg = || -> Result<String, Box<dyn std::error::Error>> {
        let raw = args.get(0).ok_or("missing node argument")?;
        Ok(resolve(raw))
    };

    let start = std::time::Instant::now();

    match query {
        Query::Successors => {
            let arg = node_arg()?;
            println!("\n=== Query: find_successors({}) ===", arg);
            let successors = queries::find_successors(&repo, &arg)?;
            println!("Found {} successor(s):", successors.len());
            let ids: Vec<String> = successors.iter().map(|e| e.target.0.clone()).collect();
            print_label_node_columns(&repo, &ids);
        }
        Query::CountSuccessors => {
            let arg = node_arg()?;
            println!("\n=== Query: count_successors({}) ===", arg);
            let count = queries::count_successors(&repo, &arg)?;
            println!("Successor count: {}", count);
        }
        Query::Predecessors => {
            let arg = node_arg()?;
            println!("\n=== Query: find_predecessors({}) ===", arg);
            let predecessors = queries::find_predecessors(&repo, &arg)?;
            println!("Found {} predecessor(s):", predecessors.len());
            let ids: Vec<String> = predecessors.iter().map(|e| e.target.0.clone()).collect();
            print_label_node_columns(&repo, &ids);
        }
        Query::CountPredecessors => {
            let arg = node_arg()?;
            println!("\n=== Query: count_predecessors({}) ===", arg);
            let count = queries::count_predecessors(&repo, &arg)?;
            println!("Predecessor count: {}", count);
        }
        Query::Neighbors => {
            let arg = node_arg()?;
            println!("\n=== Query: find_neighbors({}) ===", arg);
            let neighbors = queries::find_neighbors(&repo, &arg)?;
            println!("Found {} neighbor(s):", neighbors.len());
            let ids: Vec<String> = neighbors.iter().map(|e| e.target.0.clone()).collect();
            print_label_node_columns(&repo, &ids);
        }
        Query::CountNeighbors => {
            let arg = node_arg()?;
            println!("\n=== Query: count_neighbors({}) ===", arg);
            let count = queries::count_neighbors(&repo, &arg)?;
            println!("Neighbor count: {}", count);
        }
        Query::Grandchildren => {
            let arg = node_arg()?;
            println!("\n=== Query: grandchildren({}) ===", arg);
            let grandchildren = queries::find_grandchildren(&repo, &arg)?;
            println!("Found {} grandchild(ren):", grandchildren.len());
            let ids: Vec<String> = grandchildren.iter().map(|e| e.target.0.clone()).collect();
            print_label_node_columns(&repo, &ids);
        }
        Query::Grandparents => {
            let arg = node_arg()?;
            println!("\n=== Query: grandparents({}) ===", arg);
            let grandparents = queries::find_grandparents(&repo, &arg)?;
            println!("Found {} grandparent(s):", grandparents.len());
            let ids: Vec<String> = grandparents.iter().map(|e| e.target.0.clone()).collect();
            print_label_node_columns(&repo, &ids);
        }
        Query::CountNodes => {
            println!("\n=== Query: count_nodes() ===");
            let count = queries::count_nodes(&repo)?;
            println!("Nodes count: {}", count);
        }
        Query::CountNoSuccessors => {
            println!("\n=== Query: count_no_successors() ===");
            let count = queries::count_no_successors(&repo)?;
            println!("Nodes with no successors count: {}", count);
        }
        Query::CountNoPredecessors => {
            println!("\n=== Query: count_no_predecessors() ===");
            let count = queries::count_no_predecessors(&repo)?;
            println!("Nodes with no predecessors count: {}", count);
        }
        Query::MostNeighbors => {
            println!("\n=== Query: most_neighbors() ===");
            let nodes = queries::most_neighbors(&repo)?;
            println!("Found {} node(s) with most neighbors:", nodes.len());
            print_label_node_columns(&repo, &nodes);
        }
        Query::CountSingleNeighbor => {
            println!("\n=== Query: count_single_neighbor() ===");
            let count = queries::count_single_neighbor(&repo)?;
            println!("Nodes with a single neighbor count: {}", count);
        }
        Query::Rename => {
            let old_raw = args.get(0).ok_or("missing old_node_id")?;
            let new_raw = args.get(1).ok_or("missing new_node_id")?;
            let new_label = args.get(2).ok_or("missing new_node_label")?;
            let old_id = resolve(old_raw);
            let new_id = resolve(new_raw);
            println!(
                "\n=== Query: rename({} -> {}, label: {}) ===",
                old_id, new_id, new_label
            );
            queries::rename(&repo, &old_id, &new_id, new_label)?;
            println!("Rename successful");
        }
        Query::FindSimilar => {
            let arg = node_arg()?;
            println!("\n=== Query: find_similar() ===");
            let nodes = queries::find_similar(&repo, &arg)?;
            println!("Found {} similar nodes: ", nodes.len());
            print_label_node_columns(&repo, &nodes);
        }
        Query::Related => {
            let arg1 = args.get(0).ok_or("missing arg1")?;
            let arg2 = args.get(1).ok_or("missing arg2")?;
            println!("\n=== Query: check_relation() ===");
            let path = match queries::check_relation(&repo, &arg1, &arg2)? {
                Some(path) => {
                    println!("Path length: {}", path.len()-1);
                    print_label_node_columns(&repo, &path);
                },
                None => println!("No path found"),
            };
        }
        Query::DistantSynonyms => {
            let arg = node_arg()?;
            let distance: u64 = args
                .get(1)
                .ok_or("missing distance")?
                .parse()
                .map_err(|_| "distance must be a non-negative integer")?;
            println!(
                "\n=== Query: find_distant_synonyms({}, {}) ===",
                arg, distance
            );
            let synonyms = queries::find_distant_synonyms(&repo, &arg, distance)?;
            println!("Found {} distant synonym(s):", synonyms.len());
            print_label_node_columns(&repo, &synonyms);
        }
        Query::DistantAntonyms => {
            let arg = node_arg()?;
            let distance: u64 = args
                .get(1)
                .ok_or("missing distance")?
                .parse()
                .map_err(|_| "distance must be a non-negative integer")?;
            println!(
                "\n=== Query: find_distant_antonyms({}, {}) ===",
                arg, distance
            );
            let antonyms = queries::find_distant_antonyms(&repo, &arg, distance)?;
            println!("Found {} distant antonym(s):", antonyms.len());
            print_label_node_columns(&repo, &antonyms);
        }
        Query::DebugNodes => {
            let limit: usize = args.get(0).and_then(|s| s.parse().ok()).unwrap_or(10);
            queries::debug_list_nodes(&repo, limit)?;
        }
        Query::DebugKeys => {
            let limit: usize = args.get(0).and_then(|s| s.parse().ok()).unwrap_or(10);
            queries::debug_successors_keys(&repo, limit)?;
        }
    }

    let elapsed = start.elapsed();
    println!("Query executed in {:.4}s", elapsed.as_secs_f64());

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
