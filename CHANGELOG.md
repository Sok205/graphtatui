# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Command palette (`:`) inside the explorer — a small filter DSL
  (`seed`/`path`/`neighbors`/`expand`/`traverse` with `via rel>[,…]` direction
  filters and `depth N`) whose results render into the graph and highlight.
  Replaces the separate Queries screen (CLI queries unchanged).
- Big-graph explorer: node inspector, semantic level-of-detail zoom, organic
  egocentric radial layout, and relation-aggregating super-nodes.
- Explorer UI: minimap with viewport, working-set stats dashboard, three color
  themes (synthwave / matrix / mono) that vary border type, canvas marker, text
  emphasis, and panel background, and a breathing focus pulse.
- Usability: `u`/`Backspace` focus-history back-navigation, background
  (non-blocking) node loading for the fuzzy finder with a spinner, colored
  status toasts, `Esc` to reset the view, and `1`/`2` inspector page keys.
- Input formats: N-Triples (`format = "ntriples"`) and Turtle
  (`format = "turtle"`) RDF ingest, in addition to delimited CSV/TSV.
- `peek` command: sniff a data file and print a suggested `dataset.toml`.
- Prebuilt-binary distribution: `cargo-binstall` metadata and a tagged GitHub
  release workflow; CI workflow (fmt + clippy + test).

### Changed
- Streaming import: degrees are computed by a bounded-memory merge-join over the
  sorted adjacency CFs and labels stream through a `nodes`-CF merge operator, so
  import no longer holds the full adjacency/label maps in RAM ("scales past RAM"
  now holds for ingest too).
- Replaced `Box<dyn Error>` in the storage and query layers with a typed
  `GraphError`.

### Fixed
- Synthetic super-node edge ids are namespaced (reserved top bit) so they can
  never collide with real import-time triple ids.

## [0.1.0] - 2026-06-14

Initial public cut: config-driven import of arbitrary triple datasets into an
embedded RocksDB store, a query/traverse CLI, and an interactive ratatui
explorer with lazy egocentric expansion, relation coloring, and a fuzzy finder.
