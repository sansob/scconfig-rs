# scconfig-rs

[![CI](https://github.com/sansob/scconfig-rs/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/sansob/scconfig-rs/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/scconfig-rs.svg)](https://crates.io/crates/scconfig-rs)
[![docs.rs](https://docs.rs/scconfig-rs/badge.svg)](https://docs.rs/scconfig-rs)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/sansob/scconfig-rs/blob/master/LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org/)

`scconfig-rs` is an async client for [Spring Cloud Config Server](https://docs.spring.io/spring-cloud-config/reference/index.html), for Rust services that read their configuration from it.

With it you can:

- load the `Environment` for an application, its profiles and a label, and deserialize the merged properties into your own structs
- fetch the same configuration rendered as one YAML or Java properties document
- download any file from the config repository, text or binary (`.p12`, `.jks` and so on), and parse JSON, YAML, TOML and properties files
- build a client at startup from `SPRING_*` environment variables
- switch to gRPC (`grpc` feature) for config servers that implement the `configserver.v1.ConfigService` contract; the fetch methods and their return types stay the same

## What This Library Supports

### HTTP endpoints

With the default HTTP transport the client calls these Spring Cloud Config Server
endpoints. The base URL may include a path prefix such as `/config`, which goes in front
of every path below; a base URL with a query string or fragment is rejected with
`Error::InvalidBaseUrlShape`. The label comes from the request or from the builder's
`default_label`; when neither is set, the server uses its default label. The gRPC calls
are listed under [gRPC Transport](#grpc-transport).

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

The YAML and properties requests carry `resolvePlaceholders=true` or `false` only if you
called `EnvironmentRequest::resolve_placeholders`. Otherwise the server default applies,
and Spring resolves placeholders by default.

### File formats

`fetch_resource` fetches any file and returns its bytes unchanged. When you parse a file
(`ConfigResource::parse`, `fetch_resource_document`, `fetch_resource_typed`), the file
extension picks the parser:

- JSON: `.json`
- YAML: `.yml`, `.yaml`
- TOML: `.toml`
- Java properties: `.properties`, `.props`

For any other extension, the content type reported by the server is used when it names
one of these formats, so a `.conf` file served as `application/json` is parsed as JSON.
Everything else comes back as `ConfigDocument::Text` when it is valid UTF-8 and as
`ConfigDocument::Binary` when it is not. The one exception is content the server labels
`text/*`: it must be valid UTF-8, or `parse` returns `Error::Utf8`. Text and binary
content can be read but not deserialized into a struct.

## Installation

From crates.io:

```toml
[dependencies]
scconfig-rs = "1"
serde = { version = "1", features = ["derive"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

`serde` is for your own config types. The fetch methods are async and need a Tokio
runtime (reqwest and tonic both run on Tokio); the `tokio` line above gives you
`#[tokio::main]`, as used in the examples. The crate needs Rust 1.85 or newer, with or
without the `grpc` feature.

Cargo features:

- `grpc` (off by default) adds the [gRPC transport](#grpc-transport).

## Quick Start

Load the configuration of `inventory-service` with the `dev` profile into your own types.
With `default_label("main")` the client calls
`GET http://localhost:8888/inventory-service/dev/main`, merges the property sources and
deserializes the result.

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

`fetch_environment_as_text` returns the whole environment as one YAML or Java properties
document. The code below calls
`GET /main/inventory-service-dev.yaml?resolvePlaceholders=true`. Spring resolves
placeholders in these formats by default, so `.resolve_placeholders(true)` only makes
that explicit; pass `false` to keep `${...}` as written.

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

## Text File Example

`fetch_resource` downloads one file from the config repository, and `text()` decodes it
as UTF-8. Here the client calls `GET /inventory-service/dev/main/nginx.conf`; without a
label or default label it would call
`GET /inventory-service/dev/nginx.conf?useDefaultLabel=true`.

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

Binary files use the same call and come back byte for byte. `bytes()` or `into_bytes()`
gives you the content as it is. A PKCS#12 keystore is not valid UTF-8, so `parse()`, used
below, returns it as `ConfigDocument::Binary`.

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

`BootstrapConfig` builds the client and the request from environment variables, so a
service can load its configuration at startup without hard-coded settings.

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

`BootstrapConfig::from_env` reads these variables. Surrounding whitespace is trimmed and
an empty value counts as unset.

| Variable | Required | Meaning |
| --- | --- | --- |
| `SPRING_CONFIG_SERVER_URL` | yes | Config server base URL; the gRPC endpoint when the transport is `grpc` |
| `SPRING_APPLICATION_NAME` | yes | Application name |
| `SPRING_PROFILES_ACTIVE` | no | Comma-separated profiles, default `default` |
| `SPRING_CONFIG_LABEL` | no | Branch, tag or commit; without it the server's default label is used |
| `SPRING_CONFIG_USERNAME` | no | User name for Basic authentication |
| `SPRING_CONFIG_PASSWORD` | no | Password for Basic authentication; ignored without a user name |
| `SPRING_CONFIG_BEARER_TOKEN` | no | Bearer token; cannot be combined with a user name or password |
| `SPRING_CONFIG_INSECURE_TLS` | no | `true` or `false` (also `yes`/`no`, `1`/`0`, any case), default `false` |
| `SPRING_CONFIG_TIMEOUT_SECS` | no | Timeout per request in whole seconds; unset means no timeout over HTTP and 30 seconds over gRPC |
| `SPRING_CONFIG_TRANSPORT` | no | `http` (default) or `grpc`, any case; `grpc` needs the `grpc` feature |

A missing required variable gives `Error::MissingEnvironmentVariable`, a value that cannot
be parsed gives `Error::InvalidEnvironmentVariable`, and a bearer token together with a
user name or password gives `Error::InvalidBootstrapConfiguration`.

`SPRING_CONFIG_INSECURE_TLS=true` turns off both the certificate and the host name check
for the client that `BootstrapConfig` builds, like `danger_accept_invalid_tls` (see
[Development TLS](#development-tls)). Use it only against development servers with
self-signed or private certificates.

## gRPC Transport

Spring Cloud Config Server has only an HTTP API. With the `grpc` feature, `scconfig-rs`
can also talk to any server that implements the `configserver.v1.ConfigService` contract
in
[`proto/configserver/v1/config_service.proto`](https://github.com/sansob/scconfig-rs/blob/master/proto/configserver/v1/config_service.proto).

Enable the `grpc` feature. The generated protobuf code ships with the crate, so you do not
need `protoc`:

```toml
[dependencies]
scconfig-rs = { version = "1", features = ["grpc"] }
```

Then select the transport on the builder and pass the gRPC endpoint as the base URL.
Requests, fetch methods and return types are the same as over HTTP:

```rust,ignore
use scconfig_rs::{EnvironmentRequest, SpringConfigClient, Transport};

let client = SpringConfigClient::builder("http://config-server:9090")?
    .transport(Transport::Grpc)
    .default_label("main")
    .build()?;

let request = EnvironmentRequest::new("inventory-service", ["dev"])?;
let config: AppConfig = client.fetch_typed(&request).await?;
```

Each client method maps to one RPC:

| Client method | HTTP | gRPC |
| --- | --- | --- |
| `fetch_environment`, `fetch_typed` | `GET /{application}/{profile}[/{label}]` | `GetEnvironment` |
| `fetch_environment_as_text`, `fetch_environment_document` | `GET [/{label}]/{application}-{profile}.{yml,yaml,properties}` | `GetRenderedEnvironment` |
| `fetch_resource`, `fetch_resource_document`, `fetch_resource_typed` | `GET /{application}/{profile}/{label}/{path}`, or `/{application}/{profile}/{path}?useDefaultLabel=true` without a label | `GetFile` |

Notes:

- The base URL is the gRPC endpoint: `http://host:port` for plaintext HTTP/2,
  `https://host:port` for TLS. Without a port, 80 or 443 is used. Unlike over HTTP, the
  URL cannot carry a path prefix such as `/config` (a trailing `/` is fine), and
  credentials go through `basic_auth` rather than the URL. Another scheme, a path or
  credentials in the URL make `build()` return `Error::InvalidGrpcEndpoint`.
- `build()` does not connect. The channel opens on the first call, so a wrong host or
  port shows up as an error from the first fetch, and `build()` works outside a Tokio
  runtime.
- Basic and bearer authentication (as `authorization`) and custom headers are sent as
  gRPC metadata. The user agent is sent as `user-agent`, with tonic's own
  `tonic/<version>` appended.
- `timeout` becomes the deadline of each call and is also sent to the server as
  `grpc-timeout`; when no timeout is set, gRPC calls get a 30 second deadline.
  `connect_timeout` works as over HTTP.
- For the YAML and properties methods, `GetRenderedEnvironment` gets
  `resolve_placeholders = true` unless you called `resolve_placeholders(false)`, the same
  default as Spring's HTTP endpoints. `GetEnvironment` and `GetFile` are always called
  without placeholder resolution.
- `fetch_environment` fills `name`, `profiles` and `label` of the `Environment` from the
  request: `profiles` holds the requested profiles as one comma-joined entry, such as
  `["dev,aws"]`, and `label` is the request's label or the default label.
- TLS uses the same bundled Mozilla root certificates and the same `danger_*` switches
  as the HTTP client; see [Development TLS](#development-tls).
- A failed call returns `Error::GrpcStatus` with the gRPC status and, when the server
  sends one, a machine-readable `error_code` such as `CFG-LABEL-NOT-FOUND`, taken from
  the `ErrorDetail` in `grpc-status-details-bin`. A server that cannot be reached, or a
  TLS handshake that fails, is reported with status `Unavailable`.
- Responses up to 64 MiB are accepted.
- With `BootstrapConfig`, set `SPRING_CONFIG_TRANSPORT=grpc` or call
  `BootstrapConfig::transport`.

See [`examples/grpc.rs`](https://github.com/sansob/scconfig-rs/blob/master/examples/grpc.rs)
for a complete program that also handles `Error::GrpcStatus`.

## Development TLS

Both transports trust only the Mozilla root certificates bundled with the crate (from
`webpki-root-certs`), not the operating system's certificate store, and there is no
option to add your own CA. A server with a self-signed certificate, or one issued by a
private CA, therefore fails the TLS check. For local development or smoke tests against
such a server you can turn validation off on the builder:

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

- `danger_accept_invalid_certs(true)` accepts any server certificate, including one
  issued for another host
- `danger_accept_invalid_hostnames(true)` skips only the host name check; the
  certificate chain is still verified against the bundled roots
- `danger_accept_invalid_tls(true)` sets both

They apply to both transports. With them, anyone between your service and the server can
read and change the traffic, so use them only against servers you control, never in
production.

## Design Notes

- For typed structs, `fetch_typed` is usually the right call: it reads the `Environment`
  (`GET /{application}/{profile}[/{label}]` over HTTP, `GetEnvironment` over gRPC),
  merges the property sources and binds the result. `fetch_resource_typed` binds a single
  file instead.
- When property sources are merged, earlier sources win, the same precedence Spring uses.
- `fetch_environment` and `fetch_typed` return values as written: `${...}` placeholders
  are not resolved, just as with Spring's JSON endpoint. Rendered YAML and properties are
  resolved by default; see `EnvironmentRequest::resolve_placeholders`.
- Over HTTP, a `/` in the label is sent as `(_)`, the escape Spring Cloud Config Server
  expects in URLs; application and profile names get the same treatment. Over gRPC the
  values are sent with a plain `/`, and any `(_)` is turned back into `/`.
- Files come back exactly as stored. Over HTTP the resource request sends
  `Accept: application/octet-stream`, which selects Spring's binary file endpoint, so
  binary files arrive intact and `${...}` placeholders in text files are not resolved.
  Over gRPC, `GetFile` is called with `resolve_placeholders = false` and returns raw
  bytes. In both cases the content type is whatever the server reports.
- Typed binding (`fetch_typed`, `fetch_resource_typed` and the `deserialize` methods)
  uses `ScalarCoercion::Smart`. Strings that look like numbers or booleans, such as
  `"8080"` and `"true"`, are converted first, so they bind to numeric and boolean fields.
  The catch is that such a value no longer binds to a `String` field. When you need that,
  call `fetch_environment` (or `fetch_resource_document`) and then `deserialize_strict`,
  which keeps every string as a string.

## Error Handling

All fallible operations return `scconfig_rs::Error`. The variants fall into a few groups:

- invalid input: `InvalidBaseUrl`, `InvalidBaseUrlShape` (query string or fragment in
  the base URL), `EmptyApplication`, `EmptyProfiles`, `EmptyResourcePath`,
  `InvalidHeaderName`, `InvalidHeaderValue`, and with the `grpc` feature
  `InvalidGrpcEndpoint`
- bootstrap settings: `MissingEnvironmentVariable`, `InvalidEnvironmentVariable`,
  `InvalidBootstrapConfiguration`
- HTTP: `Transport` when the HTTP client cannot be built or a request fails (connection,
  TLS, timeout, reading the body), and `HttpStatus` for a response outside 2xx, with the
  response body
- gRPC (`grpc` feature): `GrpcStatus` for every failed call, including an unreachable
  server (`Unavailable`), with the server's `error_code` when it sent one
- content: `Json`, `Yaml`, `Toml` or `Properties` when a document does not parse, and
  `Utf8` when text is not valid UTF-8
- binding: `Bind` when the data does not fit your type, and `UnsupportedBindingFormat`
  when you try to deserialize plain text or binary content

## Included Examples

Run them with `cargo run --example <name>`; the gRPC one needs `--features grpc`.
`load_typed_config` and `fetch_resource` expect a config server at
`http://localhost:8888`, `grpc` expects a gRPC server at `http://localhost:9090`, and
`bootstrap_from_env` reads the `SPRING_*` variables.

- [`load_typed_config`](https://github.com/sansob/scconfig-rs/blob/master/examples/load_typed_config.rs): fetch the environment and bind it to a struct
- [`fetch_resource`](https://github.com/sansob/scconfig-rs/blob/master/examples/fetch_resource.rs): download a file and parse it
- [`bootstrap_from_env`](https://github.com/sansob/scconfig-rs/blob/master/examples/bootstrap_from_env.rs): build the client from environment variables and load typed configuration
- [`grpc`](https://github.com/sansob/scconfig-rs/blob/master/examples/grpc.rs): load typed configuration over gRPC and handle `Error::GrpcStatus`

## References

- [Spring Cloud Config Reference](https://docs.spring.io/spring-cloud-config/reference/index.html)
- [Environment Repository](https://docs.spring.io/spring-cloud-config/reference/server/environment-repository.html)
- [Serving Alternative Formats](https://docs.spring.io/spring-cloud-config/reference/server/serving-alternative-formats.html)
- [Serving Plain Text](https://docs.spring.io/spring-cloud-config/reference/server/serving-plain-text.html)
- [Serving Binary Files](https://docs.spring.io/spring-cloud-config/reference/server/serving-binary-files.html)
