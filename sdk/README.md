# Motif reader SDK v1

The host compiles bindings from [reader.wit](wit/reader.wit). The
[manifest schema](schema/manifest.json) defines the standard limits and
permissions. A reader sees only its input. Store raw references and source
anchors so that the broker can resolve them later.

From the repository root, run the checked-in example or create a starter.

```sh
cargo test --manifest-path tools/motif-dev/Cargo.toml
cargo run --manifest-path tools/motif-dev/Cargo.toml -- test sdk/fixtures/gltf
cargo run --manifest-path tools/motif-dev/Cargo.toml -- new frost
cargo run --manifest-path tools/motif-dev/Cargo.toml -- inspect frost
cargo run --manifest-path tools/motif-dev/Cargo.toml -- test frost
cargo run --manifest-path tools/motif-dev/Cargo.toml -- pack frost --out frost.json
```

## Rebuild a component

The starter, glTF example and intentionally invalid test reader ship with
built components. The CLI executes the manifest entry directly. Rebuild it
after changing Rust source. With the Rust target wasm32-unknown-unknown
installed, use the following commands for the starter.

```sh
cargo build --manifest-path frost/Cargo.toml --locked --release --target wasm32-unknown-unknown
cargo run --manifest-path tools/motif-dev/Cargo.toml --example componentize -- \
  frost/target/wasm32-unknown-unknown/release/reader.wasm frost/reader.wasm
```

For the other guests substitute the corresponding directory and core module.

| Directory | Core module |
| --- | --- |
| sdk/fixtures/gltf | gltf_example.wasm |
| tools/motif-dev/template | reader.wasm |
| tools/motif-dev/tests/negative | negative.wasm |

## Conformance

Use [fixture.json](fixtures/gltf/fixture.json) as a starting point.
Each input can be a UTF-8 string or an array of bytes. The truncated sample
must be a strict prefix. Keep all five checks enabled. The runner probes
up to 64 KiB, calls extract twice on the same instance, and compares canonical
JSON with the complete expected batch. Object key order is ignored. Array
order and record IDs must remain stable. Malformed and truncated samples run
in fresh instances and must return Partial or Quarantined.

The developer runner uses Wasmtime in process with fuel, epoch interruption,
guest memory limits and no WASI. The timer starts after component compilation.
The host checks record counts and serialized size after lifting the batch.
Production process isolation and publisher review are separate deployment tasks.

## Package format

The deterministic JSON bundle includes only manifest.json, fixture.json
and the declared component. The files map contains standard Base64 data.
The digests map contains lowercase SHA-256 hashes of the original bytes.
The package sha256 covers the compact UTF-8 JSON serialization of the
digests map with keys sorted lexicographically. Inspect computes the same
digest. Pack requires a new output path.
