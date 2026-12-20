# Adapter Examples

Minimal WebAssembly (Wasm) source and target adapters and a sample project fixture for testing `emery` end to end.

## Contents of this directory

| Path | Description |
| --- | --- |
| [`source/`](source/) | Minimal `emery:adapter/source` guest (`example:source@0.1.0`) that extracts claims from Markdown or inline text under `prose/extract.md`. |
| [`target/`](target/) | Minimal `emery:adapter/target` guest (`example:target@0.1.0`) that scaffolds `build/README.md`, builds each approved proposal as Markdown files under `build/`, and verifies the result without changing it. |
| [`docs/greeting.md`](docs/greeting.md) | Sample Markdown source document used by the tutorials. |
| [`emery.toml`](emery.toml) | Annotated sample configuration wiring `example:source@0.1.0` and `example:target@0.1.0`. |

## Build and install the mock adapters

From the repository root, compile both example adapters for `wasm32-wasip3` and copy them into the local adapter store (`~/.emery/adapters`):

```bash
cargo build --release
cargo build --examples --target wasm32-wasip3 --release

mkdir -p ~/.emery/adapters
cp target/wasm32-wasip3/release/examples/source.wasm ~/.emery/adapters/example_source@0.1.0.wasm
cp target/wasm32-wasip3/release/examples/target.wasm ~/.emery/adapters/example_target@0.1.0.wasm
```

## Walkthroughs and guides

Step-by-step walkthroughs and explanations using these examples live in the documentation book ([`docs/`](../docs/index.md)):

- **[Your first change](../docs/tutorials/quickstart.md):** Install `cursor-sdk-bridge`, configure a scratch project with these mock adapters, open a change with `emery change`, review it with `emery show change`, refine it from a change file, and build the approved proposal.
- **[Acceptance journeys](../design/order-export/README.md#run-the-acceptance-journeys):** Two independent local journeys under scripted adapters rather than these mocks: an order export whose changes open side by side, compete, and recover from an interrupted completion by rerunning the same build command; and a delivery tariff change verified against quotation, charge and refund. `cargo test --locked --test journey -- --nocapture` runs them.
- **[Author a custom source or target adapter](../docs/how-to/author-an-adapter.md):** How `source/lib.rs`, `target/lib.rs`, `PROSE`, and model-turn tools (`list_docs`, `read_doc`, `write_files`, `edit_files`) work.
