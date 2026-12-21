# Open Stutter

A stutter and glitch effect for bass (VST3 and CLAP): the highs repeat their last slice on a
tempo-synced grid, and the lows pass through untouched so the low end stays solid. Written in
Rust with [nice-plug](https://codeberg.org/RustAudio/nice-plug).

Status: early skeleton. See [ADR 0001](docs/adr/0001-stutter-glitch-design.md) for the design and
the plan.

## Build

```sh
cargo test --lib
cargo xtask bundle stutter --release
```

Licence: GPL-3.0-or-later (see COPYING).
