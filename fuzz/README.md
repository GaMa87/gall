# Fuzzing

Coverage-guided fuzz targets for the code that reads input Gall does not control:

| Target | What it feeds | What must hold |
|--------|---------------|----------------|
| `archive` | Any bytes as tar, zip, 7z, rar, ISO and the compressed formats | No panic; nothing written beside the destination folder |
| `drop_portal_client` | Answers of a hostile Drop Portal peer to manifest, digest and read requests | No panic, no unbounded allocation |
| `drop_portal_server` | Requests of a hostile peer to an offer of one file | No panic; only the offered file is read |
| `exec_line` | Desktop-entry `Exec` lines with any file names | No panic |

Requires a nightly toolchain and cargo-fuzz:

```sh
rustup toolchain install nightly
cargo install cargo-fuzz --locked
cd fuzz
cargo +nightly fuzz run archive -- -max_total_time=600
```

A crash is saved under `fuzz/artifacts/<target>/`. Reproduce it with
`cargo +nightly fuzz run <target> artifacts/<target>/<file>`, then add the input as a regular test
next to the code it broke. The randomized tests in `crates/gall-core/tests/` run on stable in CI and
cover the same properties with fixed seeds.
