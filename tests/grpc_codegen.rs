//! Checks that the Rust code generated from `proto/` and committed to the repository is
//! current, so users of the crate never need `protoc` or a build script.
//!
//! After changing the proto file, regenerate with:
//!
//! ```text
//! SCCONFIG_REGENERATE_PROTO=1 cargo test --test grpc_codegen
//! ```

use std::{fs, path::Path};

const PROTO_ROOT: &str = "proto";
const PROTO_FILE: &str = "proto/configserver/v1/config_service.proto";
const GENERATED_FILE: &str = "configserver.v1.rs";

/// Client code used by the library.
const CLIENT_DIR: &str = "src/grpc/generated";
/// Server code used only by the tests.
const SERVER_DIR: &str = "tests/support/generated";

#[test]
fn generated_grpc_code_is_current() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let regenerate = std::env::var_os("SCCONFIG_REGENERATE_PROTO").is_some();
    let scratch = std::env::temp_dir().join(format!("scconfig-codegen-{}", std::process::id()));

    for (dir, client, server) in [(CLIENT_DIR, true, false), (SERVER_DIR, false, true)] {
        let out_dir = scratch.join(dir);
        fs::create_dir_all(&out_dir).unwrap();

        let descriptors = protox::compile([PROTO_FILE], [PROTO_ROOT]).unwrap();
        tonic_prost_build::configure()
            .build_client(client)
            .build_server(server)
            .build_transport(false)
            .emit_rerun_if_changed(false)
            .out_dir(&out_dir)
            .compile_fds(descriptors)
            .unwrap();

        let fresh = fs::read_to_string(out_dir.join(GENERATED_FILE)).unwrap();
        let committed_path = manifest_dir.join(dir).join(GENERATED_FILE);

        if regenerate {
            fs::create_dir_all(committed_path.parent().unwrap()).unwrap();
            fs::write(&committed_path, &fresh).unwrap();
            continue;
        }

        let committed = fs::read_to_string(&committed_path).unwrap_or_default();
        assert!(
            committed == fresh,
            "{} is out of date; run `SCCONFIG_REGENERATE_PROTO=1 cargo test --test grpc_codegen`",
            committed_path.display()
        );
    }

    let _ = fs::remove_dir_all(scratch);
}
