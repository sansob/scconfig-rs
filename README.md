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
- switch to gRPC (`grpc` feature) for a configuration service you describe with a small contract of your own; the fetch methods and their return types stay the same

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
scconfig-rs = "2"
serde = { version = "1", features = ["derive"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

`serde` is for your own config types. The fetch methods are async and need a Tokio
runtime (reqwest and tonic both run on Tokio); the `tokio` line above gives you
`#[tokio::main]`, as used in the examples. The crate needs Rust 1.85 or newer, with or
without the `grpc` feature.

Cargo features:

- `grpc` (off by default) adds the [gRPC transport](#grpc-transport), which talks to
  your service through a contract you write.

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
as UTF-8. Here the client calls `GET /inventory-service/dev/main/server.conf`; without a
label or default label it would call
`GET /inventory-service/dev/server.conf?useDefaultLabel=true`. Spring serves that
unlabelled route only for files directly in a search location, so set a label to fetch a
file from a subdirectory.

```rust,no_run
use scconfig_rs::{ResourceRequest, SpringConfigClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = SpringConfigClient::builder("http://localhost:8888")?
        .default_label("main")
        .build()?;

    let request = ResourceRequest::new("inventory-service", ["dev"], "server.conf")?;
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
| `SPRING_CONFIG_TRANSPORT` | no | `http` (default) or `grpc`, any case; `grpc` needs the `grpc` feature and a contract set with `BootstrapConfig::grpc_contract` |

A missing required variable gives `Error::MissingEnvironmentVariable`, a value that cannot
be parsed gives `Error::InvalidEnvironmentVariable`, and a bearer token together with a
user name or password gives `Error::InvalidBootstrapConfiguration`.

`SPRING_CONFIG_INSECURE_TLS=true` turns off both the certificate and the host name check
for the client that `BootstrapConfig` builds, like `danger_accept_invalid_tls` (see
[Development TLS](#development-tls)). Use it only against development servers with
self-signed or private certificates.

## gRPC Transport

Spring Cloud Config Server only has an HTTP API. If your configuration service also
speaks gRPC, the `grpc` feature lets the same client use it. The crate ships no `.proto`
file and no generated code: you describe your service to the client by implementing one
trait, `scconfig_rs::grpc::GrpcContract`, with the client that tonic generates from your
own proto.

The work is split like this:

- scconfig-rs owns the connection: the channel (opened on the first call), TLS with the
  bundled root certificates and the `danger_*` switches, Basic and Bearer credentials,
  custom headers, the user agent, the deadline, and error reporting.
- Your contract only maps messages: it builds your request from the call, sends it with
  your generated client, and turns the reply into the crate's types.

Each client method calls one contract method. Only `fetch_environment` is required; the
other two answer `Unimplemented` until you write them.

| Client method | Over HTTP | Contract method |
| --- | --- | --- |
| `fetch_environment`, `fetch_typed` | `GET /{application}/{profile}[/{label}]` | `fetch_environment` |
| `fetch_environment_as_text`, `fetch_environment_document` | `GET [/{label}]/{application}-{profile}.{yml,yaml,properties}` | `fetch_rendered_environment` |
| `fetch_resource`, `fetch_resource_document`, `fetch_resource_typed` | `GET /{application}/{profile}/{label}/{path}`, or `/{application}/{profile}/{path}?useDefaultLabel=true` without a label | `fetch_file` |

### Setup

```toml
[dependencies]
scconfig-rs = { version = "2", features = ["grpc"] }
tonic = "0.14"        # the same minor version scconfig-rs uses
tonic-prost = "0.14"
prost = "0.14"

[build-dependencies]
tonic-prost-build = "0.14"
```

Generate a client for your proto in `build.rs`. The channel comes from scconfig-rs, so
the transport helpers are not needed:

```rust,ignore
fn main() -> Result<(), Box<dyn std::error::Error>> {
    tonic_prost_build::configure()
        .build_server(false)
        .build_transport(false)
        .compile_protos(&["proto/example/config/v1/config.proto"], &["proto"])?;
    Ok(())
}
```

If your organization already publishes a crate with the generated code, depend on that
instead.

### Writing a contract

The message and field names below are placeholders for whatever your proto defines.

```rust,ignore
use scconfig_rs::grpc::{
    EnvironmentCall, FileCall, GrpcContract, GrpcFile, MAX_DECODING_MESSAGE_SIZE,
    RenderedEnvironmentCall, Selector,
};
use scconfig_rs::{Environment, EnvironmentFormat, PropertySource};
use tonic::Status;

mod pb {
    tonic::include_proto!("example.config.v1");
}
use pb::config_store_client::ConfigStoreClient;

pub struct MyContract;

fn target(selector: &Selector) -> Option<pb::Target> {
    Some(pb::Target {
        applications: selector.applications().to_vec(),
        profiles: selector.profiles().to_vec(),
        // An empty label asks the server for its default label.
        label: selector.label().unwrap_or_default().to_string(),
    })
}

impl GrpcContract for MyContract {
    const SERVICE: &'static str = "example.config.v1.ConfigStore";
    const ENVIRONMENT_METHOD: &'static str = "LoadEnvironment";
    const RENDERED_ENVIRONMENT_METHOD: &'static str = "RenderEnvironment";
    const FILE_METHOD: &'static str = "ReadFile";

    async fn fetch_environment(&self, call: EnvironmentCall<'_>) -> Result<Environment, Status> {
        let reply = ConfigStoreClient::new(call.channel())
            .max_decoding_message_size(MAX_DECODING_MESSAGE_SIZE)
            .load_environment(pb::EnvironmentQuery { target: target(call.selector()) })
            .await? // a failed call's Status passes through as it is
            .into_inner();

        let sources = reply
            .sources
            .into_iter()
            .map(|source| PropertySource {
                name: source.name,
                // Turn each typed value into a serde_json::Value.
                source: source.entries.into_iter().map(|e| (e.key, to_json(e.value))).collect(),
            })
            .collect();

        // Fills name, profiles and label the way Spring's JSON endpoint does.
        Ok(call.environment(reply.version, reply.state, sources))
    }

    async fn fetch_rendered_environment(
        &self,
        call: RenderedEnvironmentCall<'_>,
    ) -> Result<String, Status> {
        let reply = ConfigStoreClient::new(call.channel())
            .max_decoding_message_size(MAX_DECODING_MESSAGE_SIZE)
            .render_environment(pb::RenderQuery {
                target: target(call.selector()),
                yaml: !matches!(call.format(), EnvironmentFormat::Properties),
                // Spring resolves placeholders unless the caller turned it off.
                resolve_placeholders: call.resolve_placeholders().unwrap_or(true),
            })
            .await?
            .into_inner();
        Ok(reply.text)
    }

    async fn fetch_file(&self, call: FileCall<'_>) -> Result<GrpcFile, Status> {
        let reply = ConfigStoreClient::new(call.channel())
            .max_decoding_message_size(MAX_DECODING_MESSAGE_SIZE)
            .read_file(pb::FileQuery {
                target: target(call.selector()),
                path: call.path().to_string(),
            })
            .await?
            .into_inner();
        Ok(GrpcFile::new(reply.content).with_content_type(reply.content_type))
    }
}
```

Then hand the contract to the builder, which also selects the gRPC transport, and pass
the gRPC endpoint as the base URL:

```rust,ignore
let client = SpringConfigClient::builder("https://config.example.org:9090")?
    .grpc(MyContract)
    .bearer_auth(token)
    .default_label("main")
    .build()?;

let request = EnvironmentRequest::new("inventory-service", ["dev"])?;
let config: AppConfig = client.fetch_typed(&request).await?;
```

With `BootstrapConfig`, attach the contract and let `SPRING_CONFIG_TRANSPORT` choose the
transport. Over HTTP the contract is simply not used:

```rust,ignore
let config: AppConfig = BootstrapConfig::from_env()?
    .grpc_contract(MyContract)
    .load_typed()
    .await?;
```

### What to know

- The base URL is the gRPC endpoint: `http://host:port` for plaintext HTTP/2,
  `https://host:port` for TLS. Without a port, 80 or 443 is used. It cannot carry a path
  prefix such as `/config` (a trailing `/` is fine), and credentials go through
  `basic_auth` rather than the URL. Another scheme, a path or credentials in the URL make
  `build()` return `Error::InvalidGrpcEndpoint`. Selecting gRPC without a contract gives
  `Error::MissingGrpcContract`.
- `build()` does not connect. The channel opens on the first call, so a wrong host or
  port shows up as an error from the first fetch, and `build()` works outside a Tokio
  runtime.
- The channel adds `authorization`, your custom headers and `grpc-timeout` to every
  request that does not set them itself, so a contract never has to. The user agent is
  `scconfig-rs/<version>` with tonic's own `tonic/<version>` appended.
- `timeout` becomes the deadline of each call and is sent to the server as
  `grpc-timeout`; without a timeout, gRPC calls get 30 seconds. A call that runs out of
  time fails with `DeadlineExceeded`. `connect_timeout` works as over HTTP.
- `call.selector()` gives the applications and profiles split on commas and the label
  with Spring's `(_)` escape turned back into `/`. The label is the request's label,
  else the builder's default label, else none.
- Pass `MAX_DECODING_MESSAGE_SIZE` (64 MiB) to your generated client as above. Without
  it, tonic stops at 4 MiB and a large reply fails with `OutOfRange`.
- A failed call becomes `Error::GrpcStatus` with the endpoint, the contract's method
  constant, the gRPC status and an `error_code`. By default `error_code` is the `reason`
  of a `google.rpc.ErrorInfo` in the status details. If your service sends its own
  detail message, override `GrpcContract::error_code` and read it with
  `grpc::status_detail`. An unreachable server, or a TLS handshake that fails, gives
  `Unavailable`.
- Use the same tonic minor version as scconfig-rs (0.14), because the contract builds
  its client on `grpc::GrpcChannel` and returns `tonic::Status`.

### Moving from 1.x

The 1.x `grpc` feature shipped a built-in contract; 2.0 removed it. To keep using a
service you reached through it, write a contract for its proto as shown above, replace
`.transport(Transport::Grpc)` with `.grpc(MyContract)`, and call
`.grpc_contract(MyContract)` on `BootstrapConfig`. `Error::GrpcStatus` is now
`#[non_exhaustive]`, so patterns that take it apart need `..`; its `method` holds the
contract's method constant, `error_code` comes from `GrpcContract::error_code`, and a
client deadline is reported as `DeadlineExceeded` instead of `Cancelled`. For HTTP users
the API is unchanged; the only difference is a fix for resource paths made only of `.`,
`..` and slashes (see the changelog).

### Same shape in .NET

[ScConfig.Net](https://github.com/sansob/scconfig-net) has the same gRPC contract, so one
service can be used from Rust and .NET in the same way:

| scconfig-rs | ScConfig.Net |
| --- | --- |
| `grpc::GrpcContract` | `ScConfig.Net.Grpc.GrpcContract` |
| `fetch_environment`, `fetch_rendered_environment`, `fetch_file` | `FetchEnvironmentAsync`, `FetchRenderedEnvironmentAsync`, `FetchFileAsync` |
| `SpringConfigClientBuilder::grpc(contract)` | `options.UseGrpc(contract)` |
| `BootstrapConfig::grpc_contract` with `SPRING_CONFIG_TRANSPORT` | `options.GrpcContract` with `Spring:Cloud:Config:Transport` |
| `Error::GrpcStatus` | `ConfigServerGrpcException` |

`ConfigDocument`, the `fetch_*_document` methods, `fetch_resource_typed` and the YAML,
TOML and properties parsing are Rust-only; in .NET, typed configuration goes through
`IConfiguration` binding.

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
  (`GET /{application}/{profile}[/{label}]` over HTTP, the contract's `fetch_environment`
  over gRPC),
  merges the property sources and binds the result. `fetch_resource_typed` binds a single
  file instead.
- When property sources are merged, earlier sources win, the same precedence Spring uses.
- `fetch_environment` and `fetch_typed` return values as written: `${...}` placeholders
  are not resolved, just as with Spring's JSON endpoint. Rendered YAML and properties are
  resolved by default; see `EnvironmentRequest::resolve_placeholders`.
- Over HTTP, a `/` in the label is sent as `(_)`, the escape Spring Cloud Config Server
  expects in URLs; application and profile names get the same treatment. Over gRPC the
  contract gets them from `call.selector()` with a plain `/`, and any `(_)` is turned
  back into `/`.
- Files come back exactly as stored. Over HTTP the resource request sends
  `Accept: application/octet-stream`, which selects Spring's binary file endpoint, so
  binary files arrive intact and `${...}` placeholders in text files are not resolved.
  Over gRPC, the contract's `fetch_file` asks for the file as stored and returns raw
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
  `InvalidGrpcEndpoint` and `MissingGrpcContract`
- bootstrap settings: `MissingEnvironmentVariable`, `InvalidEnvironmentVariable`,
  `InvalidBootstrapConfiguration`
- HTTP: `Transport` when the HTTP client cannot be built or a request fails (connection,
  TLS, timeout, reading the body), and `HttpStatus` for a response outside 2xx, with the
  response body
- gRPC (`grpc` feature): `GrpcStatus` for every failed call, including an unreachable
  server (`Unavailable`) and a call past its deadline (`DeadlineExceeded`), with the
  `error_code` the contract finds in the status
- content: `Json`, `Yaml`, `Toml` or `Properties` when a document does not parse, and
  `Utf8` when text is not valid UTF-8
- binding: `Bind` when the data does not fit your type, and `UnsupportedBindingFormat`
  when you try to deserialize plain text or binary content

## Included Examples

Run them with `cargo run --example <name>`. `load_typed_config` and `fetch_resource`
expect a config server at `http://localhost:8888`, and `bootstrap_from_env` reads the
`SPRING_*` variables. For gRPC, see the contract template under
[gRPC Transport](#grpc-transport).

- [`load_typed_config`](https://github.com/sansob/scconfig-rs/blob/master/examples/load_typed_config.rs): fetch the environment and bind it to a struct
- [`fetch_resource`](https://github.com/sansob/scconfig-rs/blob/master/examples/fetch_resource.rs): download a file and parse it
- [`bootstrap_from_env`](https://github.com/sansob/scconfig-rs/blob/master/examples/bootstrap_from_env.rs): build the client from environment variables and load typed configuration

## References

- [Spring Cloud Config Reference](https://docs.spring.io/spring-cloud-config/reference/index.html)
- [Environment Repository](https://docs.spring.io/spring-cloud-config/reference/server/environment-repository.html)
- [Serving Alternative Formats](https://docs.spring.io/spring-cloud-config/reference/server/serving-alternative-formats.html)
- [Serving Plain Text](https://docs.spring.io/spring-cloud-config/reference/server/serving-plain-text.html)
- [Serving Binary Files](https://docs.spring.io/spring-cloud-config/reference/server/serving-binary-files.html)
