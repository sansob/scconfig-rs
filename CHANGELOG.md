# Changelog

All notable changes to this project are documented in this file.
The project follows [Semantic Versioning](https://semver.org/).

## [2.0.0] - 2026-12-16

The gRPC transport no longer ships a contract of its own. You describe your service by
implementing `scconfig_rs::grpc::GrpcContract` with the client tonic generates from your
proto, and the crate keeps handling the connection. The crate contains no `.proto` file
and no generated code.

For HTTP users the public API is the same as 1.0.1 (`cargo semver-checks` passes as a
minor release with default features), and the only change in behaviour is the fix listed
under Fixed. Everything else below concerns the `grpc` feature.

### Breaking (`grpc` feature)

- The built-in contract and its generated code are gone. Write a contract for your
  service and select it with `SpringConfigClientBuilder::grpc(contract)`, or attach it
  with `BootstrapConfig::grpc_contract(contract)`.
- Selecting gRPC without a contract (`transport(Transport::Grpc)` or
  `SPRING_CONFIG_TRANSPORT=grpc` alone) now fails with the new
  `Error::MissingGrpcContract`.
- `Error::GrpcStatus` is `#[non_exhaustive]`. Its `method` is the contract's method
  constant and its `error_code` comes from `GrpcContract::error_code`, which by default
  reads `google.rpc.ErrorInfo`.
- A call that runs past the client's deadline is reported as `DeadlineExceeded`, the
  gRPC code for it, instead of tonic's `Cancelled`.
- The `grpc` example is removed; the README has a contract template.

### Added

- `scconfig_rs::grpc` module: `GrpcContract`, the call types `EnvironmentCall`,
  `RenderedEnvironmentCall` and `FileCall`, `Selector`, `GrpcFile`, `GrpcChannel`,
  `status_detail` and `MAX_DECODING_MESSAGE_SIZE`.
- `SpringConfigClientBuilder::grpc` and `BootstrapConfig::grpc_contract`.
- `EnvironmentCall::environment` fills an `Environment` the way Spring's JSON endpoint
  does, so a result over gRPC looks like one over HTTP.
- Over gRPC, a request whose application or profiles are nothing but commas and spaces
  fails with `Error::EmptyApplication` or `Error::EmptyProfiles` before the contract
  runs, so `Selector` lists are never empty. `FileCall::path` is the path the HTTP
  transport would request (empty segments dropped).
- A timeout longer than `grpc-timeout` can carry (99,999,999 hours) is cut to that
  limit instead of panicking.

### Fixed

- `fetch_resource` and the methods built on it refuse a path made only of `.`, `..` and
  slash segments (such as `./..` or ` / `) with `Error::EmptyResourcePath`. Before, such
  a path left no file segment in the URL, and Spring answered with the environment
  instead of a file.

### Unchanged

- TLS with the bundled Mozilla roots and the `danger_*` switches, credentials and
  headers as metadata, the user agent, `timeout` as the call deadline (30 seconds when
  unset) and `connect_timeout`, building outside a Tokio runtime, the endpoint rules, and
  `Unavailable` for a server that cannot be reached.
- Minimum supported Rust version 1.85, with and without `grpc`.

### Migrating from 1.x

1. Generate a client for your service's proto (`tonic-prost-build` in `build.rs`, or a
   crate that already contains the generated code).
2. Implement `GrpcContract` for it: `SERVICE`, `fetch_environment`, and, if your service
   has them, `fetch_rendered_environment` and `fetch_file`.
3. Replace `.transport(Transport::Grpc)` with `.grpc(MyContract)`, and call
   `.grpc_contract(MyContract)` on `BootstrapConfig`.
4. If you match on `Error::GrpcStatus`, use `..` in the pattern, and expect the method
   names you set in the contract.

## [1.0.1] - 2026-12-15

Documentation only. The code and the gRPC wire contract are unchanged.

### Documentation

- Reviewed the README, every public doc comment, the proto comments and the examples
  against the code, and rewrote them in plainer language.
- Each builder setting and fetch method now says what it does over gRPC where that
  differs from HTTP: base URL rules, timeouts and deadlines, credentials and headers as
  metadata, labels, placeholder resolution and errors.
- Fixed statements that only held for HTTP or no longer matched the code, such as the
  base URL prefix, the resource path when no label is set, and how text, binary and
  unknown file formats are detected.
- README: install with `scconfig-rs = "1"`, a table of the bootstrap environment
  variables, a client method to HTTP endpoint and RPC table, and what the bundled root
  certificates and the `danger_*` switches mean.

## [1.0.0] - 2026-12-15

Code written for 0.1.x compiles unchanged on 1.0.0 (checked with
`cargo semver-checks` against 0.1.3). The gRPC transport is opt-in, and its two new
error variants only exist when the `grpc` feature is enabled; enabling it is the one
case where an exhaustive `match` on `Error` needs new arms. The only behaviour changes
are the fixes listed below.

### Added

- Optional gRPC transport (`grpc` cargo feature) with a built-in gRPC contract (replaced
  in 2.0.0 by contracts you write). Select it with
  `SpringConfigClientBuilder::transport(Transport::Grpc)`. Every fetch method keeps its
  signature and returns the same types as over HTTP.
- `Transport` enum and `SpringConfigClient::transport()`.
- `BootstrapConfig::transport()` and the `SPRING_CONFIG_TRANSPORT` environment
  variable (`http` or `grpc`).
- `Error::InvalidGrpcEndpoint` and `Error::GrpcStatus` (with the `grpc` feature only).
- GitHub Actions: CI (format, clippy, docs, tests with and without `grpc`, MSRV, semver
  check) and a release workflow that publishes `v*` tags to crates.io.

### Fixed

- `fetch_environment_as_text` and `fetch_environment_document` now request Spring's
  real paths, `/{application}-{profile}.{ext}` and `/{label}/{application}-{profile}.{ext}`.
  The old `/{application}/{profile}[/{label}].{ext}` paths are answered with 404 by
  Spring Cloud Config Server.
- `EnvironmentRequest::resolve_placeholders(false)` now sends `resolvePlaceholders=false`
  instead of nothing, so it can turn off Spring's default resolution. Requests that never
  call it still send no parameter.

### Changed

- reqwest 0.13 and toml 1. The HTTP client keeps trusting the bundled Mozilla root
  certificates only, as before, rather than the operating system's store. Code that
  passes the `source` of `Error::Transport` or `Error::Toml` to its own functions typed
  with reqwest 0.12 or toml 0.8 needs those crates updated too.
- Minimum supported Rust version stays 1.85, with and without the `grpc` feature.

## [0.1.3] and earlier

See the [git history](https://github.com/sansob/scconfig-rs/commits/master).
