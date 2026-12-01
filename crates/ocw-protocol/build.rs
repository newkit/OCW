//! Compiles `proto/` with protox (pure Rust), so no `protoc` binary is needed.

use prost::Message;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let proto_root = "../../proto";
    let files = ["ocw/v1/messages.proto"];
    for f in &files {
        println!("cargo:rerun-if-changed={proto_root}/{f}");
    }
    let descriptors = protox::compile(files, [proto_root])?;
    // The schema's field lists for the wire-completeness tests (spec
    // 11.4.3 T1, T5; feature `testkit`): without the comments.
    let mut bare = descriptors.clone();
    for f in &mut bare.file {
        f.source_code_info = None;
    }
    let out = std::env::var("OUT_DIR")?;
    std::fs::write(
        std::path::Path::new(&out).join("ocw_descriptor.bin"),
        bare.encode_to_vec(),
    )?;
    prost_build::Config::new().compile_fds(descriptors)?;
    Ok(())
}
