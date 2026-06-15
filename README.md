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

![graphtatui exploring a knowledge graph: relation-colored edges, a collapsed super-node, the minimap, and the relation legend](docs/prev.png)

> RocksDB is vendored through the `rocksdb` crate — **you do not install RocksDB
> separately**; it builds when you compile (first build is slow, and needs a
> `clang`/`libclang` toolchain installed). To skip the C++ build entirely once a
> release is published, install a prebuilt binary with
> [`cargo binstall graphtatui`](https://github.com/cargo-bins/cargo-binstall).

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

The explorer in action — seed a node, expand its neighbourhood, run a `:path`
query, open the stats dashboard, and cycle themes (regenerate with
`vhs docs/demo.tape`):

![graphtatui demo](docs/demo.gif)

### Not sure how your file maps? `peek` it

`peek` sniffs a data file and prints a ready-to-use config — delimiter, header,
the three triple roles, or an RDF format — so you don't hand-author the TOML:

```bash
graphtatui peek mydata.tsv > dataset.toml   # then: graphtatui import
```

It recognizes delimited tables (CSV/TSV, with or without a header) and RDF
(N-Triples / Turtle).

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

[viz]
theme = "synthwave"              # optional: "synthwave" (default), "matrix", or "mono"

[viz.relation_colors]             # optional: pin colors for relation types
"/r/IsA" = "green"
"/r/RelatedTo" = "cyan"
```

Only `source`, `relation`, and `target` are required. Example configs live in
[`examples/`](examples/).

### RDF input (N-Triples / Turtle)

If your data is already RDF, point the format at it and skip the column mapping
entirely — node labels are derived from each IRI's local name. Two formats are
supported:

- **N-Triples** (`format = "ntriples"`) — line-based `<s> <p> <o> .`, the common
  form of DBpedia/Wikidata/YAGO dumps.
- **Turtle** (`format = "turtle"`) — adds `@prefix`, prefixed names (`ex:Thing`),
  the `a` keyword, and `;`/`,` predicate-object lists. (Nested blank-node lists
  `[ … ]` and collections `( … )` are skipped, not imported.)

```toml
[input]
path = "data/mydata.ttl"
format = "turtle"        # "csv"/"tsv" (default), "ntriples", or "turtle"
```

```bash
graphtatui --config examples/demo-ntriples.dataset.toml import
graphtatui --config examples/demo-ntriples.dataset.toml tui
```

IRIs (`<...>`), blank nodes (`_:b`), and literals (`"..."`, `"..."@en`,
`"..."^^<type>`) are all handled; the `[columns]` block is ignored.

## A real dataset: YAGO3-10

The bundled `examples/demo.tsv` is tiny (11 nodes) — fine for a smoke test, but
to see the explorer do real work, point it at [YAGO3-10][yago] (a subset of the
YAGO knowledge base: people, places, awards, teams). It's a single
tab-separated `head <tab> relation <tab> tail` file with no header, so it maps
straight onto column indices.

```bash
./examples/fetch-yago3-10.sh    # downloads ~49 MB into ./data/yago3-10/
graphtatui --config examples/yago3-10.dataset.toml import
graphtatui --config examples/yago3-10.dataset.toml tui   # seed e.g. Albert_Einstein, then e/i/b
```

Import on a laptop (release build):

| Metric | Value |
|--------|-------|
| Triples imported | 1,079,040 (0 failed) |
| Unique nodes | 123,143 |
| Relation types | 37 |
| Import + compaction | ~22 s (~60k rows/s) |
| DB on disk | 172 MiB |

```
$ graphtatui --config examples/yago3-10.dataset.toml query neighbors Albert_Einstein --relation graduatedFrom
=== Query: find_neighbors(Albert_Einstein) ===
Found 1 neighbor(s):
  ETH_Zurich  ETH_Zurich

$ graphtatui --config examples/yago3-10.dataset.toml traverse Albert_Einstein influences 2
=== Query: traverse(Albert_Einstein, influences, 2) ===
Found 205 node(s) at distance 2:
  Carl_Jung ... Friedrich_Nietzsche ... Erwin_Schrödinger ...
```

[yago]: https://github.com/TimDettmers/ConvE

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

- `/` — **fuzzy-find** a node by name (type to filter, `↑`/`↓` to pick, `Enter` to seed)
- `e` / `i` / `b` — expand outgoing / incoming / both
- `Enter` — **inspect** the selected node (degree + per-relation breakdown); `m` toggles loaded/global/local counts; **`Tab` switches to a Neighbors list** — `↑/↓` to pick any connected node (even unexpanded ones), `Enter` to hop to it; `Esc` closes
- `j`/`k` (or `↑`/`↓`) — select · `x` dismiss · `p` pin · `u` (or `Backspace`) **go back** through focus history
- scroll or `±` — **semantic zoom**: tiers from whole-graph overview → 3/2/1 hops around the focused node; `0` resets to overview · arrows — pan · click a node to open it
- `s` — **stats dashboard**: relation mix, degree distribution, and hub/leaf/super counts for everything on the canvas
- `M` — toggle the **minimap** (auto-shows on large or zoomed-in graphs) · `t` — cycle the **color theme**
- `:` — **command palette**: run a query and have its result render *into the graph* (see below)
- `?` — help overlay · `q` — quit

### Command palette (`:`)

Press `:` to query without leaving the explorer — results are added to the
canvas and **highlighted**, not dumped as text:

```
:seed Albert_Einstein                  jump to a node
:path Albert_Einstein Niels_Bohr       shortest path, highlighted
:neighbors Einstein via influences> depth 2   filtered expansion (outgoing)
:expand via bornIn<,isA                expand the selection, filtered (incoming/both)
:traverse Einstein influences 2        follow one relation N hops
```

A relation suffix sets direction: `>` outgoing, `<` incoming, none = both.
`Esc` clears the highlight. This replaces the old separate query screen; the same
queries remain available from the CLI (`graphtatui query …`).

The selected node is marked by a gently **breathing halo** so the focus stays
easy to find. A **minimap** in the bottom-right corner shows the whole working
set with a rectangle for the part you're viewing — handy once the graph outgrows
the screen. Three **themes** (`synthwave`, `matrix`, `mono`) re-skin the chrome
live with `t`; set a default with `[viz] theme = "matrix"` in the config.

Edges are colored by relation type (with a legend); nodes are colored by degree
on a perceptual ramp so hubs stand out (truecolor, with a 256-color fallback).
Relation colors honor `[viz.relation_colors]`. The fuzzy finder makes large
datasets navigable — on YAGO3-10 you can type `einst` to land on
`Albert_Einstein` without knowing the exact id.

The layout is **egocentric**: the focused node is pinned at the center and its
neighborhood relaxes around it with a force-directed pass. To avoid the
clumping that force layouts fall into from a cold start, the positions are
**seeded radially by hop-distance** (direct neighbors first, then theirs, …) so
the relaxation begins already spread out and settles into an organic,
readable node-link shape rather than a hairball.

High-degree hubs are tamed by **relation aggregation**: expanding a node adds
small relation groups as individual nodes, but any relation with more than ~15
neighbors collapses into a single **super-node** drawn as a box, labeled with a
sample of its contents — `▣ isAffiliatedTo ×340: Bayern, Ajax, …` — instead of
340 nodes. Many *medium* groups collapse too: once an expansion would add more
than ~25 individual nodes, the largest remaining groups also fold up, so a node
with a dozen relations never floods the canvas. Counting is a prefix scan, so a
10k-degree hub never enumerates its neighbors. Select a super-node and press
`e`/Enter to materialize its members a page at a time (the box shrinks to
`▣ ×290`, then disappears when emptied).

Because a terminal cell is coarse, zoom is **semantic**, not just geometric:
scrolling in tightens a *detail radius* around the focused node (overview →
3 hops → 2 hops → focus+ring), folding far rings away. A node at the visible
edge that hides further neighbors shows a `+N` badge, and the title reports the
active tier — so a million-edge graph stays legible a few hops at a time.
Expanding (`e`/`i`/`b`) or clicking a node re-centers the rings on it; `j`/`k`
just moves the cursor without reshuffling. The inspector (`Enter`) shows the full
per-relation breakdown for whatever you've focused.

## How it works

Triples are projected at import time into seven RocksDB column families
(`nodes`, `triples`, `successors`, `predecessors`, `degrees`, `relation_index`,
`metadata`). Adjacency becomes an ordered prefix scan; relation filters are a
tighter prefix on `relation_index`; the explorer expands one node's neighbors at
a time, degree-guarded, so it never has to hold the whole graph in memory.

## Development

Before opening a PR, run the **maintainer** checklist (formatting, clippy with
warnings-as-errors, tests, and a scan for debug leftovers):

```bash
./scripts/graphtatui-maintainer.sh
```

A Claude Code hook (`.claude/settings.json` → `.claude/hooks/graphtatui-maintainer.sh`)
runs this same script automatically before any `git push` or `gh pr create` and
**blocks** the command if the repo isn't clean — so a PR is never opened over
unformatted, lint-dirty, or failing code. The same checks run in CI
(`.github/workflows/ci.yml`).

## License

Dual-licensed under either of [MIT](LICENSE-MIT) or
[Apache 2.0](LICENSE-APACHE) at your option.
