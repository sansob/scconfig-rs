# Changelog

All notable changes to this project are documented in this file.
The project follows [Semantic Versioning](https://semver.org/).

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

- Optional gRPC transport (`grpc` cargo feature) for config servers that implement
  `configserver.v1.ConfigService`; the contract ships in `proto/`. Select it with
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
