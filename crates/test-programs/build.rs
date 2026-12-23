//! Builds SDK driver and scripted adapter `wasm32-wasip3` components and generates `gen.rs`.

fn main() {
    omnia_test::build::Components::in_workspace("../..")
        .package("test-programs")
        .scan("crates/test-programs/programs")
        .sync_examples("crates/test-programs/Cargo.toml")
        .track([
            "Cargo.lock",
            // the root manifest's profiles shape the nested build
            "Cargo.toml",
            "crates/test-programs/src",
            "crates/test-programs/Cargo.toml",
            // the runtime guests drive the engine itself
            "crates/engine/src",
            "wit/change",
            "wit/toolchain",
            "wit/spec",
        ])
        .build()
        .write_gen("gen.rs");
}
