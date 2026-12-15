# scconfig-rs

[![CI](https://github.com/sansob/scconfig-rs/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/sansob/scconfig-rs/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/scconfig-rs.svg)](https://crates.io/crates/scconfig-rs)
[![docs.rs](https://docs.rs/scconfig-rs/badge.svg)](https://docs.rs/scconfig-rs)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/sansob/scconfig-rs/blob/master/LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org/)

`scconfig-rs` is a production-oriented Rust library for consuming [Spring Cloud Config Server](https://docs.spring.io/spring-cloud-config/reference/index.html) from non-Spring applications.

It is built for Rust services that need:

- typed configuration loading from the standard Spring `Environment` endpoint
- YAML and Java properties output from the alternative format endpoints
- arbitrary file retrieval through the plain-text resource endpoint
- binary-safe downloads for files such as `.p12`, `.jks`, or any other non-text asset
- an optional gRPC transport for config servers that expose the same model over gRPC
- a clean async API with explicit request models, error types, and documentation

## What This Library Supports

### Spring Cloud Config endpoints

- `GET /{application}/{profile}`
- `GET /{application}/{profile}/{label}`
- `GET /{application}-{profile}.yml`
- `GET /{application}-{profile}.yaml`
- `GET /{application}-{profile}.properties`
- `GET /{label}/{application}-{profile}.yml`
- `GET /{label}/{application}-{profile}.yaml`
- `GET /{label}/{application}-{profile}.properties`
- `GET /{application}/{profile}/{label}/{path}`
- `GET /{application}/{profile}/{path}?useDefaultLabel=true`

### Configuration format support

All file extensions are supported on the resource endpoint.

Built-in parsing and typed deserialization are available for:

- JSON
- YAML / YML
- TOML
- Java properties

Unknown extensions are still supported. The library returns them as UTF-8 text when possible, or as raw bytes otherwise.

## Installation

From crates.io:

```toml
[dependencies]
scconfig-rs = "1.0.0"
serde = { version = "1", features = ["derive"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Cargo features:

- `grpc` (off by default) adds the [gRPC transport](#grpc-transport).

## Quick Start

```rust,no_run
use scconfig_rs::{EnvironmentRequest, SpringConfigClient};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct AppConfig {
    server: ServerConfig,
    features: FeatureFlags,
}

#[derive(Debug, Deserialize)]
struct ServerConfig {
    port: u16,
}

#[derive(Debug, Deserialize)]
struct FeatureFlags {
    enabled: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = SpringConfigClient::builder("http://localhost:8888")?
        .default_label("main")
        .build()?;

    let request = EnvironmentRequest::new("inventory-service", ["dev"])?;
    let config: AppConfig = client.fetch_typed(&request).await?;

    println!("{config:#?}");
    Ok(())
}
```

## Alternative Format Example

```rust,no_run
use scconfig_rs::{EnvironmentFormat, EnvironmentRequest, SpringConfigClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = SpringConfigClient::builder("http://localhost:8888")?.build()?;

    let request = EnvironmentRequest::new("inventory-service", ["dev"])?
        .label("main")
        .resolve_placeholders(true);

    let yaml = client
        .fetch_environment_as_text(&request, EnvironmentFormat::Yaml)
        .await?;

    println!("{yaml}");
    Ok(())
}
```

## Arbitrary File Example

```rust,no_run
use scconfig_rs::{ResourceRequest, SpringConfigClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = SpringConfigClient::builder("http://localhost:8888")?
        .default_label("main")
        .build()?;

    let request = ResourceRequest::new("inventory-service", ["dev"], "nginx.conf")?;
    let resource = client.fetch_resource(&request).await?;

    println!("{}", resource.text()?);
    Ok(())
}
```

## Binary File Example

```rust,no_run
use scconfig_rs::{ConfigDocument, ResourceRequest, SpringConfigClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = SpringConfigClient::builder("http://localhost:8888")?
        .default_label("main")
        .build()?;

    let request = ResourceRequest::new("inventory-service", ["prod"], "keystore.p12")?;
    let resource = client.fetch_resource(&request).await?;

    match resource.parse()? {
        ConfigDocument::Binary(bytes) => println!("downloaded {} bytes", bytes.len()),
        other => println!("received {:?}", other.format()),
    }

    Ok(())
}
```

## Bootstrap From Environment

```rust,no_run
use scconfig_rs::BootstrapConfig;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct AppConfig {
    server: ServerConfig,
}

#[derive(Debug, Deserialize)]
struct ServerConfig {
    port: u16,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bootstrap = BootstrapConfig::from_env()?;
    let config: AppConfig = bootstrap.load_typed().await?;

    println!("server.port={}", config.server.port);
    Ok(())
}
```

Supported bootstrap environment variables:

- `SPRING_CONFIG_SERVER_URL` required
- `SPRING_APPLICATION_NAME` required
- `SPRING_PROFILES_ACTIVE` optional, defaults to `default`
- `SPRING_CONFIG_LABEL` optional
- `SPRING_CONFIG_USERNAME` optional
- `SPRING_CONFIG_PASSWORD` optional
- `SPRING_CONFIG_BEARER_TOKEN` optional
- `SPRING_CONFIG_INSECURE_TLS` optional, defaults to `false`
- `SPRING_CONFIG_TIMEOUT_SECS` optional
- `SPRING_CONFIG_TRANSPORT` optional, `http` (default) or `grpc`; `grpc` needs the `grpc` feature

When bootstrapping against development Config Server endpoints that use private or
self-signed certificates, set `SPRING_CONFIG_INSECURE_TLS=true` to disable both
certificate and hostname validation for bootstrap requests only.

## gRPC Transport

Spring Cloud Config Server itself only speaks HTTP. A config server can also offer the
same model over gRPC, and `scconfig-rs` talks to any server that implements the
`configserver.v1.ConfigService` contract shipped in
[`proto/configserver/v1/config_service.proto`](./proto/configserver/v1/config_service.proto).

Enable the `grpc` feature:

```toml
[dependencies]
scconfig-rs = { version = "1.0.0", features = ["grpc"] }
```

Then pick the transport on the builder. Everything else stays the same:

```rust,ignore
use scconfig_rs::{EnvironmentRequest, SpringConfigClient, Transport};

let client = SpringConfigClient::builder("http://config-server:9090")?
    .transport(Transport::Grpc)
    .default_label("main")
    .build()?;

let request = EnvironmentRequest::new("inventory-service", ["dev"])?;
let config: AppConfig = client.fetch_typed(&request).await?;
```

Each client method maps to one RPC and returns the same types as over HTTP:

| Client method | HTTP | gRPC |
| --- | --- | --- |
| `fetch_environment`, `fetch_typed` | `GET /{application}/{profile}[/{label}]` | `GetEnvironment` |
| `fetch_environment_as_text`, `fetch_environment_document` | `GET [/{label}]/{application}-{profile}.{yml,properties}` | `GetRenderedEnvironment` |
| `fetch_resource`, `fetch_resource_document`, `fetch_resource_typed` | `GET /{application}/{profile}/{label}/{path}` | `GetFile` |

Notes:

- The base URL is the gRPC endpoint without a path: `http://` for plaintext HTTP/2,
  `https://` for TLS.
- Basic and bearer authentication, custom headers, and the user agent are sent as gRPC
  metadata.
- `timeout` becomes the deadline of each call and is sent to the server; when no timeout
  is set, gRPC calls get a 30 second deadline. `connect_timeout` works as over HTTP.
- TLS uses the same bundled Mozilla root certificates and the same `danger_*` switches
  as the HTTP client.
- A failed call returns `Error::GrpcStatus` with the gRPC status and, when the server
  sends one, a machine-readable `error_code` such as `CFG-LABEL-NOT-FOUND`. A server that
  cannot be reached is reported with status `Unavailable`.
- With `BootstrapConfig`, set `SPRING_CONFIG_TRANSPORT=grpc`.

See [`examples/grpc.rs`](./examples/grpc.rs).

## Development TLS

For local development or controlled smoke tests against self-signed or otherwise
untrusted certificates, the builder can disable TLS validation explicitly:

```rust,no_run
use scconfig_rs::{EnvironmentRequest, SpringConfigClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = SpringConfigClient::builder("https://config.dev.example.org")?
        .danger_accept_invalid_tls(true)
        .build()?;

    let request = EnvironmentRequest::new("sample-api", ["dev"])?;
    let environment = client.fetch_environment(&request).await?;

    println!("{}", environment.name);
    Ok(())
}
```

Available builder methods:

- `danger_accept_invalid_certs(true)` disables certificate validation
- `danger_accept_invalid_hostnames(true)` disables hostname validation
- `danger_accept_invalid_tls(true)` disables both

These options are unsafe for production and should only be used when you fully
control the target environment.

## Design Notes

- The `Environment` endpoint is the preferred source when you want typed Rust structs.
- The library preserves Spring property-source precedence. Earlier property sources win.
- Labels containing `/` are automatically encoded as `(_)`, matching Spring Cloud Config server rules.
- Resource downloads always request `application/octet-stream`, which keeps binary retrieval safe without breaking text-based files.
- Smart scalar coercion is enabled for typed binding. Strings such as `"8080"` and `"true"` can bind to numeric and boolean fields.

## Error Handling

All fallible operations return `scconfig_rs::Error`.

Errors include:

- invalid base URL or request input
- transport failures
- non-success HTTP responses with response body captured
- failed gRPC calls with their status and server error code (`grpc` feature)
- invalid JSON, YAML, TOML, or Java properties content
- UTF-8 decoding failures for text resources
- typed binding failures

## Included Examples

- [`examples/load_typed_config.rs`](./examples/load_typed_config.rs)
- [`examples/fetch_resource.rs`](./examples/fetch_resource.rs)
- [`examples/bootstrap_from_env.rs`](./examples/bootstrap_from_env.rs)
- [`examples/grpc.rs`](./examples/grpc.rs) (`grpc` feature)

## References

- [Spring Cloud Config Reference](https://docs.spring.io/spring-cloud-config/reference/index.html)
- [Environment Repository](https://docs.spring.io/spring-cloud-config/reference/server/environment-repository.html)
- [Serving Alternative Formats](https://docs.spring.io/spring-cloud-config/reference/server/serving-alternative-formats.html)
- [Serving Plain Text](https://docs.spring.io/spring-cloud-config/reference/server/serving-plain-text.html)
- [Serving Binary Files](https://docs.spring.io/spring-cloud-config/reference/server/serving-binary-files.html)
