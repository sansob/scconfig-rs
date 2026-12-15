//! Checks that the test-only code generated from `tests/proto/` is current.
//!
//! ```text
//! SCCONFIG_REGENERATE_PROTO=1 cargo test --features grpc --test grpc_codegen
//! ```
#![cfg(feature = "grpc")]

use std::{fs, path::Path};

const PROTO_ROOT: &str = "tests/proto";
const PROTO_FILE: &str = "tests/proto/fixture/v1/settings.proto";
const GENERATED_FILE: &str = "fixture.v1.rs";
const OUT_DIR: &str = "tests/support/generated";

#[test]
fn generated_fixture_code_is_current() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let regenerate = std::env::var_os("SCCONFIG_REGENERATE_PROTO").is_some();
    let scratch = std::env::temp_dir().join(format!("scconfig-codegen-{}", std::process::id()));
    fs::create_dir_all(&scratch).unwrap();

    let descriptors = protox::compile([PROTO_FILE], [PROTO_ROOT]).unwrap();
    tonic_prost_build::configure()
        .build_client(true)
        .build_server(true)
        .build_transport(false)
        .emit_rerun_if_changed(false)
        .out_dir(&scratch)
        .compile_fds(descriptors)
        .unwrap();

    let fresh = fs::read_to_string(scratch.join(GENERATED_FILE)).unwrap();
    let committed_path = manifest_dir.join(OUT_DIR).join(GENERATED_FILE);
    if regenerate {
        fs::create_dir_all(committed_path.parent().unwrap()).unwrap();
        fs::write(&committed_path, &fresh).unwrap();
    } else {
        let committed = fs::read_to_string(&committed_path).unwrap_or_default();
        assert!(
            committed == fresh,
            "{} is out of date",
            committed_path.display()
        );
    }
    let _ = fs::remove_dir_all(scratch);
}
