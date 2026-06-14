# Graphtatui

**Terminal-native graph explorer for arbitrary triple datasets.**

Point it at any `(source, relation, target)` tabular file, describe the columns
in a small TOML config, and walk the graph interactively in your terminal —
lazy egocentric expansion backed by an embedded RocksDB store, relation-aware
coloring, no server or browser required.

Graph visualization is crowded (Gephi, Neo4j Bloom, Cytoscape, Graphistry). What
is rare is a **terminal-native, zero-setup, single binary** explorer backed by an
**embedded on-disk store doing lazy expansion** — so it scales past RAM and
starts instantly. Think `less`/`htop`, but for knowledge graphs.

> RocksDB is vendored through the `rocksdb` crate — **you do not install RocksDB
> separately**; it builds when you compile (first build is slow).

## Quick start

```bash
cargo build --release

# Import the bundled demo dataset (any triple TSV/CSV works — see Config below)
./target/release/graphtatui --config examples/demo.dataset.toml import

# Query it
./target/release/graphtatui --config examples/demo.dataset.toml query neighbors /c/en/cat
./target/release/graphtatui --config examples/demo.dataset.toml traverse /c/en/puppy /r/IsA 2

# Explore it interactively
./target/release/graphtatui --config examples/demo.dataset.toml tui
```

`--config` defaults to `./dataset.toml`, so you can drop a config there and omit
the flag.

## Dataset config

A dataset is described by one TOML file that maps your columns onto the triple
model. Columns may be referenced **by header name or by 0-based index**.

```toml
name = "demo"
db_path = "./data/demo-rocksdb"

[input]
path = "examples/demo.tsv"
delimiter = "\t"        # "," for CSV
has_header = true

[columns]
source = "node1"
relation = "relation"
target = "node2"
source_label = "node1;label"      # optional
target_label = "node2;label"      # optional
relation_label = "relation;label" # optional

[id]
dedup_columns = ["source"]        # optional: extra columns folded into the triple id

[viz.relation_colors]             # optional: pin colors for relation types
"/r/IsA" = "green"
"/r/RelatedTo" = "cyan"
```

Only `source`, `relation`, and `target` are required. Example configs live in
[`examples/`](examples/).

## Queries

```
graphtatui --config <cfg> query <name> [args...] [--relation R]
graphtatui --config <cfg> traverse <node> <relation> <distance>
```

Adjacency queries (`successors`, `predecessors`, `neighbors`, and their
`count-*` forms, `grandchildren`, `grandparents`) accept an optional
`--relation` filter. `traverse` walks a single relation to an exact distance.

Available query names (numeric aliases `1`–`16` also work):
`successors`, `count-successors`, `predecessors`, `count-predecessors`,
`neighbors`, `count-neighbors`, `grandchildren`, `grandparents`, `count-nodes`,
`count-no-successors`, `count-no-predecessors`, `most-neighbors`,
`count-single-neighbor`, `rename`, `similar`, `related` (shortest path), plus
`debug-nodes` / `debug-keys`.

Example session against the bundled demo:

```
$ graphtatui --config examples/demo.dataset.toml query neighbors /c/en/cat --relation /r/IsA
=== Query: find_neighbors(/c/en/cat) ===
Found 3 neighbor(s):
  mammal  /c/en/mammal
  pet     /c/en/pet
  kitten  /c/en/kitten

$ graphtatui --config examples/demo.dataset.toml traverse /c/en/puppy /r/IsA 2
=== Query: traverse(/c/en/puppy, /r/IsA, 2) ===
Found 2 node(s) at distance 2:
  mammal  /c/en/mammal
  pet     /c/en/pet

$ graphtatui --config examples/demo.dataset.toml query related /c/en/puppy /c/en/kitten
=== Query: check_relation(/c/en/puppy, /c/en/kitten) ===
Path length: 3
  puppy   /c/en/puppy
  dog     /c/en/dog
  cat     /c/en/cat
  kitten  /c/en/kitten
```

## Interactive explorer (TUI)

```bash
graphtatui --config <cfg> tui
```

- `/` — search a node id to seed the view
- `e` / `i` / `b` — expand outgoing / incoming / both
- `j`/`k` (or `↑`/`↓`) — select · `x` dismiss · `p` pin
- scroll or `±` / `0` — zoom · arrows — pan · click a node to open it
- `Tab` — switch between the explorer and the query list · `q` — quit

Edges are colored by relation type (with a legend); nodes are colored by degree
so hubs stand out. Relation colors honor `[viz.relation_colors]`.

## How it works

Triples are projected at import time into seven RocksDB column families
(`nodes`, `triples`, `successors`, `predecessors`, `degrees`, `relation_index`,
`metadata`). Adjacency becomes an ordered prefix scan; relation filters are a
tighter prefix on `relation_index`; the explorer expands one node's neighbors at
a time, degree-guarded, so it never has to hold the whole graph in memory.

## License

Dual-licensed under either of [MIT](LICENSE-MIT) or
[Apache 2.0](LICENSE-APACHE) at your option.
