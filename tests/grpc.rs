//! Integration tests for the gRPC transport.
//!
//! `FakeSettings` serves the test-only `fixture.v1.Settings` service from
//! `tests/proto/` on a local port. The client reaches it through
//! `adapter::SettingsContract`, which uses nothing but the public API of the crate and
//! so also shows how an application wires up a service of its own.
#![cfg(feature = "grpc")]

use std::{
    ffi::OsStr,
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use prost::Message as _;
use scconfig_rs::{
    BootstrapConfig, ConfigDocument, EnvironmentFormat, EnvironmentRequest, Error, ResourceRequest,
    SpringConfigClient, SpringConfigClientBuilder, Transport,
    grpc::{self, GrpcContract},
};
use serde::Deserialize;
use serde_json::json;
use tonic::{
    Code, Request, Response, Status,
    metadata::MetadataMap,
    transport::{Identity, Server, ServerTlsConfig, server::TcpIncoming},
};

#[allow(dead_code, clippy::all)]
mod pb {
    include!("support/generated/fixture.v1.rs");
}

mod adapter {
    //! `fixture.v1.Settings` mapped onto `GrpcContract`.

    use prost::Message as _;
    use scconfig_rs::{
        Environment, EnvironmentFormat, PropertySource,
        grpc::{
            EnvironmentCall, FileCall, GrpcChannel, GrpcContract, GrpcFile,
            MAX_DECODING_MESSAGE_SIZE, RenderedEnvironmentCall, Target, status_detail,
        },
    };
    use serde_json::Value as Json;
    use tonic::{Request, Status, metadata::MetadataValue};

    use super::pb::{self, settings_client::SettingsClient, value::Kind};

    const SERVICE: &str = "fixture.v1.Settings";

    /// The bearer token `SignsItsOwnCalls` attaches by itself.
    pub const CONTRACT_TOKEN: &str = "Bearer minted-by-contract";

    fn settings(channel: GrpcChannel) -> SettingsClient<GrpcChannel> {
        SettingsClient::new(channel).max_decoding_message_size(MAX_DECODING_MESSAGE_SIZE)
    }

    fn wire_target(target: &Target) -> Option<pb::Target> {
        Some(pb::Target {
            branch: target.label().unwrap_or_default().to_owned(),
            apps: target.applications().join(","),
            profiles: target.profiles().to_vec(),
        })
    }

    /// Base-10 digits of an unsigned big-endian integer of any width.
    fn decimal(bytes: &[u8]) -> String {
        let mut rest = bytes.to_vec();
        let mut digits = Vec::new();
        loop {
            let mut carry = 0_u32;
            for byte in &mut rest {
                let current = carry * 256 + u32::from(*byte);
                *byte = (current / 10) as u8;
                carry = current % 10;
            }
            digits.push(char::from(b'0' + carry as u8));
            if rest.iter().all(|byte| *byte == 0) {
                break;
            }
        }
        digits.iter().rev().collect()
    }

    fn to_json(value: pb::Value) -> Json {
        match value.kind {
            Some(Kind::Flag(flag)) => Json::Bool(flag),
            Some(Kind::Whole(whole)) => Json::from(whole),
            // JSON numbers stop at u64 here; wider values travel as digit strings.
            Some(Kind::Wide(bytes)) => {
                let digits = decimal(&bytes);
                match digits.parse::<u64>() {
                    Ok(number) => Json::from(number),
                    Err(_) => Json::String(digits),
                }
            }
            Some(Kind::Real(real)) => serde_json::Number::from_f64(real)
                .map_or_else(|| Json::String(real.to_string()), Json::Number),
            Some(Kind::Text(text)) => Json::String(text),
            None => Json::Null,
        }
    }

    fn sources(layers: Vec<pb::Layer>) -> Vec<PropertySource> {
        layers
            .into_iter()
            .map(|layer| PropertySource {
                name: layer.name,
                source: layer
                    .values
                    .into_iter()
                    .map(|(key, value)| (key, to_json(value)))
                    .collect(),
            })
            .collect()
    }

    pub struct SettingsContract;

    impl GrpcContract for SettingsContract {
        const SERVICE: &'static str = SERVICE;
        const ENVIRONMENT_METHOD: &'static str = "Load";
        const RENDERED_ENVIRONMENT_METHOD: &'static str = "Render";
        const FILE_METHOD: &'static str = "Read";

        async fn fetch_environment(
            &self,
            call: EnvironmentCall<'_>,
        ) -> Result<Environment, Status> {
            let reply = settings(call.channel())
                .load(pb::LoadRequest {
                    target: wire_target(call.target()),
                })
                .await?
                .into_inner();
            Ok(call.environment(reply.revision, reply.state, sources(reply.layers)))
        }

        async fn fetch_rendered_environment(
            &self,
            call: RenderedEnvironmentCall<'_>,
        ) -> Result<String, Status> {
            let style = match call.format() {
                EnvironmentFormat::Yml | EnvironmentFormat::Yaml => pb::Style::Yaml,
                EnvironmentFormat::Properties => pb::Style::Properties,
            };
            let reply = settings(call.channel())
                .render(pb::RenderRequest {
                    style: style.into(),
                    literal: !call.resolve_placeholders().unwrap_or(true),
                    target: wire_target(call.target()),
                })
                .await?
                .into_inner();
            Ok(reply.document)
        }

        async fn fetch_file(&self, call: FileCall<'_>) -> Result<GrpcFile, Status> {
            let reply = settings(call.channel())
                .read(pb::ReadRequest {
                    file: call.path().to_owned(),
                    target: wire_target(call.target()),
                })
                .await?
                .into_inner();
            Ok(GrpcFile::new(reply.data).with_content_type(reply.media_type))
        }

        fn error_code(&self, status: &Status) -> Option<String> {
            let fault = pb::Fault::decode(status_detail(status, "fixture.v1.Fault")?.as_slice());
            fault
                .ok()
                .map(|fault| fault.slug)
                .filter(|slug| !slug.is_empty())
        }
    }

    pub struct LoadOnly;

    impl GrpcContract for LoadOnly {
        const SERVICE: &'static str = SERVICE;

        async fn fetch_environment(
            &self,
            call: EnvironmentCall<'_>,
        ) -> Result<Environment, Status> {
            SettingsContract.fetch_environment(call).await
        }
    }

    pub struct SignsItsOwnCalls;

    impl GrpcContract for SignsItsOwnCalls {
        const SERVICE: &'static str = SERVICE;

        async fn fetch_environment(
            &self,
            call: EnvironmentCall<'_>,
        ) -> Result<Environment, Status> {
            let mut request = Request::new(pb::LoadRequest {
                target: wire_target(call.target()),
            });
            request
                .metadata_mut()
                .insert("authorization", MetadataValue::from_static(CONTRACT_TOKEN));
            let reply = settings(call.channel()).load(request).await?.into_inner();
            Ok(call.environment(reply.revision, reply.state, sources(reply.layers)))
        }
    }
}

use adapter::{CONTRACT_TOKEN, LoadOnly, SettingsContract, SignsItsOwnCalls};
use pb::{
    settings_server::{Settings, SettingsServer},
    value::Kind,
};

const REVISION: &str = "r2026.12-b7";

/// One request as it arrived at `FakeSettings`.
#[derive(Clone, Debug)]
struct Received {
    metadata: MetadataMap,
    body: Body,
}

#[derive(Clone, Debug)]
enum Body {
    Load(pb::LoadRequest),
    Render(pb::RenderRequest),
    Read(pb::ReadRequest),
}

impl Received {
    fn target(&self) -> &pb::Target {
        let target = match &self.body {
            Body::Load(body) => &body.target,
            Body::Render(body) => &body.target,
            Body::Read(body) => &body.target,
        };
        target.as_ref().expect("every request names a target")
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.metadata.get(name).map(|value| value.to_str().unwrap())
    }

    fn render(&self) -> &pb::RenderRequest {
        match &self.body {
            Body::Render(body) => body,
            other => panic!("expected Render, got {other:?}"),
        }
    }

    fn read(&self) -> &pb::ReadRequest {
        match &self.body {
            Body::Read(body) => body,
            other => panic!("expected Read, got {other:?}"),
        }
    }
}

/// Canned replies keyed on the branch or file of each request, plus a log of every
/// request that came in.
#[derive(Clone, Default)]
struct FakeSettings {
    log: Arc<Mutex<Vec<Received>>>,
}

impl FakeSettings {
    fn last(&self) -> Received {
        let log = self.log.lock().unwrap();
        log.last().cloned().expect("no request has arrived yet")
    }

    fn keep(&self, metadata: &MetadataMap, body: Body) {
        self.log.lock().unwrap().push(Received {
            metadata: metadata.clone(),
            body,
        });
    }
}

/// Hand-written copies of the three well-known messages the tests need to put into
/// `grpc-status-details-bin`.
mod wire {
    /// `google.rpc.Status`.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct RpcStatus {
        #[prost(int32, tag = "1")]
        pub code: i32,
        #[prost(string, tag = "2")]
        pub message: String,
        #[prost(message, repeated, tag = "3")]
        pub details: Vec<Any>,
    }

    /// `google.protobuf.Any`.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Any {
        #[prost(string, tag = "1")]
        pub type_url: String,
        #[prost(bytes = "vec", tag = "2")]
        pub value: Vec<u8>,
    }

    /// `google.rpc.ErrorInfo` with only `reason` and `domain`.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ErrorInfo {
        #[prost(string, tag = "1")]
        pub reason: String,
        #[prost(string, tag = "2")]
        pub domain: String,
    }
}

const FAULT_URL: &str = "type.googleapis.com/fixture.v1.Fault";
const ERROR_INFO_URL: &str = "type.googleapis.com/google.rpc.ErrorInfo";

fn rich_status(code: Code, message: &str, details: Vec<(&str, Vec<u8>)>) -> Status {
    let details = details
        .into_iter()
        .map(|(type_url, value)| wire::Any {
            type_url: type_url.to_owned(),
            value,
        })
        .collect();
    let encoded = wire::RpcStatus {
        code: code.into(),
        message: message.to_owned(),
        details,
    }
    .encode_to_vec();
    Status::with_details(code, message, encoded.into())
}

fn fault(slug: &str, retryable: bool) -> Vec<u8> {
    pb::Fault {
        retryable,
        slug: slug.to_owned(),
    }
    .encode_to_vec()
}

fn error_info(reason: &str) -> Vec<u8> {
    wire::ErrorInfo {
        reason: reason.to_owned(),
        domain: "settings.example.test".to_owned(),
    }
    .encode_to_vec()
}

fn value(kind: Kind) -> pb::Value {
    pb::Value { kind: Some(kind) }
}

/// An unsigned number as the shortest big-endian byte string.
fn wide(number: u128) -> pb::Value {
    let bytes = number.to_be_bytes();
    let start = bytes.iter().position(|byte| *byte != 0).unwrap_or(15);
    value(Kind::Wide(bytes[start..].to_vec()))
}

fn layer(name: &str, values: Vec<(&str, pb::Value)>) -> pb::Layer {
    pb::Layer {
        name: name.to_owned(),
        values: values
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    }
}

#[tonic::async_trait]
impl Settings for FakeSettings {
    async fn load(
        &self,
        request: Request<pb::LoadRequest>,
    ) -> Result<Response<pb::LoadReply>, Status> {
        let (metadata, _, body) = request.into_parts();
        self.keep(&metadata, Body::Load(body.clone()));
        let branch = body.target.unwrap_or_default().branch;

        match branch.as_str() {
            "tarpit" => tokio::time::sleep(Duration::from_secs(5)).await,
            "frozen" => {
                return Err(rich_status(
                    Code::FailedPrecondition,
                    "branch frozen is locked for a migration",
                    vec![(FAULT_URL, fault("branch-frozen", true))],
                ));
            }
            "quota" => {
                return Err(rich_status(
                    Code::ResourceExhausted,
                    "too many loads for this branch today",
                    vec![(ERROR_INFO_URL, error_info("QUOTA_SPENT"))],
                ));
            }
            "bare" => {
                return Ok(Response::new(pb::LoadReply {
                    layers: Vec::new(),
                    state: "draft".to_owned(),
                    revision: String::new(),
                }));
            }
            _ => {}
        }

        Ok(Response::new(pb::LoadReply {
            layers: vec![
                layer(
                    "fixture/orders-qa.yml",
                    vec![
                        ("limits.workers", value(Kind::Whole(12))),
                        ("clock.offset", value(Kind::Whole(-40))),
                        ("limits.burst", value(Kind::Real(2.5))),
                        ("cache.enabled", value(Kind::Flag(true))),
                        ("region", value(Kind::Text("eu-west".to_owned()))),
                    ],
                ),
                layer(
                    "fixture/application.yml",
                    vec![
                        ("limits.workers", value(Kind::Whole(4))),
                        ("limits.quota", wide(12_000_000_000_000_000_000)),
                        ("limits.ceiling", wide(40_000_000_000_000_000_000_000)),
                        ("queues[0].name", value(Kind::Text("inbound".to_owned()))),
                        ("queues[1].name", value(Kind::Text("outbound".to_owned()))),
                        ("retired", pb::Value { kind: None }),
                    ],
                ),
            ],
            state: String::new(),
            revision: REVISION.to_owned(),
        }))
    }

    async fn render(
        &self,
        request: Request<pb::RenderRequest>,
    ) -> Result<Response<pb::RenderReply>, Status> {
        let (metadata, _, body) = request.into_parts();
        self.keep(&metadata, Body::Render(body.clone()));
        let branch = body.target.unwrap_or_default().branch;

        let document = match (branch.as_str(), pb::Style::try_from(body.style)) {
            ("garbled", _) => "limits: [workers\n",
            (_, Ok(pb::Style::Yaml)) => "limits:\n  workers: 12\n",
            (_, Ok(pb::Style::Properties)) => "limits.workers=12\n",
            _ => return Err(Status::invalid_argument("style must be YAML or PROPERTIES")),
        };
        Ok(Response::new(pb::RenderReply {
            document: document.to_owned(),
        }))
    }

    async fn read(
        &self,
        request: Request<pb::ReadRequest>,
    ) -> Result<Response<pb::ReadReply>, Status> {
        let (metadata, _, body) = request.into_parts();
        self.keep(&metadata, Body::Read(body.clone()));

        let (data, media_type) = match body.file.as_str() {
            "img/badge.png" => (PNG_HEAD.to_vec(), "image/png"),
            "pool.conf" => (POOL_TOML.as_bytes().to_vec(), "application/toml"),
            "vault/root.key" => {
                return Err(rich_status(
                    Code::PermissionDenied,
                    "files under vault/ are not served",
                    vec![(FAULT_URL, fault("path-forbidden", false))],
                ));
            }
            _ => return Err(Status::not_found("no such file")),
        };
        Ok(Response::new(pb::ReadReply {
            data,
            media_type: media_type.to_owned(),
        }))
    }
}

/// The eight-byte PNG signature; its first byte is not valid UTF-8.
const PNG_HEAD: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const POOL_TOML: &str = "[pool]\nsize = 6\nidle_secs = 90\n";

/// Serves a fresh `FakeSettings` on a free local port. With `tls` it presents a
/// certificate for `localhost` generated on the spot, so no root store trusts it.
async fn launch(tls: bool) -> (SocketAddr, FakeSettings) {
    let fake = FakeSettings::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let mut server = Server::builder();
    if tls {
        let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let identity =
            Identity::from_pem(generated.cert.pem(), generated.signing_key.serialize_pem());
        server = server
            .tls_config(ServerTlsConfig::new().identity(identity))
            .unwrap();
    }
    let router = server.add_service(SettingsServer::new(fake.clone()));
    tokio::spawn(router.serve_with_incoming(TcpIncoming::from(listener)));
    (addr, fake)
}

fn builder_for(addr: SocketAddr) -> SpringConfigClientBuilder {
    SpringConfigClient::builder(format!("http://{addr}"))
        .unwrap()
        .grpc(SettingsContract)
}

fn orders() -> EnvironmentRequest {
    EnvironmentRequest::new("orders", ["qa"]).unwrap()
}

/// Unwraps `Error::GrpcStatus`; any other error fails the test.
fn grpc_failure(error: Error) -> (&'static str, Option<String>, Status) {
    match error {
        Error::GrpcStatus {
            method,
            error_code,
            status,
            ..
        } => (method, error_code, *status),
        other => panic!("expected Error::GrpcStatus, got {other:?}"),
    }
}

#[derive(Debug, Deserialize)]
struct OrdersConfig {
    region: String,
    limits: Limits,
    cache: Cache,
    queues: Vec<Queue>,
}

#[derive(Debug, Deserialize)]
struct Limits {
    workers: u32,
    quota: u64,
}

#[derive(Debug, Deserialize)]
struct Cache {
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct Queue {
    name: String,
}

#[tokio::test]
async fn load_maps_values_target_and_metadata() {
    let (addr, fake) = launch(false).await;
    let client = builder_for(addr)
        .default_label(" main ")
        .bearer_auth("t0ken-a")
        .header("x-run-id", "41")
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(client.transport(), Transport::Grpc);

    let request =
        EnvironmentRequest::new(" common, ,orders ", ["qa , eu", " ", "ops(_)blue"]).unwrap();
    let environment = client.fetch_environment(&request).await.unwrap();
    let layers: Vec<_> = environment
        .property_sources
        .iter()
        .map(|source| source.name.as_str())
        .collect();
    assert_eq!(layers, ["fixture/orders-qa.yml", "fixture/application.yml"]);

    let merged = environment.effective_properties();
    // The QA layer comes first, so its limits.workers beats the shared one.
    assert_eq!(merged["limits.workers"], json!(12));
    assert_eq!(merged["clock.offset"], json!(-40));
    assert_eq!(merged["limits.burst"], json!(2.5));
    assert_eq!(merged["cache.enabled"], json!(true));
    assert_eq!(merged["region"], json!("eu-west"));
    assert_eq!(
        merged["limits.quota"],
        json!(12_000_000_000_000_000_000_u64)
    );
    assert_eq!(merged["limits.ceiling"], json!("40000000000000000000000"));
    assert_eq!(merged["retired"], json!(null));

    let received = fake.last();
    let target = received.target();
    assert_eq!(target.apps, "common,orders");
    assert_eq!(target.profiles, ["qa", "eu", "ops/blue"]);
    assert_eq!(target.branch, "main");

    assert_eq!(received.header("authorization"), Some("Bearer t0ken-a"));
    assert_eq!(received.header("x-run-id"), Some("41"));
    assert!(received.header("grpc-timeout").is_some());
    let agent = received.header("user-agent").unwrap();
    assert!(agent.starts_with("scconfig-rs/"), "{agent}");
}

#[tokio::test]
async fn environment_from_call_matches_spring_json() {
    let (addr, fake) = launch(false).await;
    let client = builder_for(addr).build().unwrap();

    let request = EnvironmentRequest::new("orders", ["qa", "eu"])
        .unwrap()
        .label("users(_)ana(_)draft");
    let environment = client.fetch_environment(&request).await.unwrap();
    assert_eq!(environment.name, "orders");
    assert_eq!(environment.profiles, ["qa,eu"]);
    assert_eq!(environment.label.as_deref(), Some("users/ana/draft"));
    assert_eq!(environment.version.as_deref(), Some(REVISION));
    assert_eq!(environment.state.as_deref(), Some(""));
    assert_eq!(fake.last().target().branch, "users/ana/draft");

    let environment = client
        .fetch_environment(&orders().label("bare"))
        .await
        .unwrap();
    assert_eq!(environment.version, None);
    assert_eq!(environment.state.as_deref(), Some("draft"));
    assert!(environment.property_sources.is_empty());

    let environment = client.fetch_environment(&orders()).await.unwrap();
    assert_eq!(environment.label, None);
    assert_eq!(fake.last().target().branch, "");

    let with_default = builder_for(addr).default_label("main").build().unwrap();
    let environment = with_default.fetch_environment(&orders()).await.unwrap();
    assert_eq!(environment.label.as_deref(), Some("main"));
    let environment = with_default
        .fetch_environment(&orders().label("next"))
        .await
        .unwrap();
    assert_eq!(environment.label.as_deref(), Some("next"));
    assert_eq!(fake.last().target().branch, "next");
}

#[tokio::test]
async fn fetch_typed_binds_a_struct_with_basic_auth() {
    let (addr, fake) = launch(false).await;
    let client = builder_for(addr)
        .basic_auth("auditor", "l1mit")
        .build()
        .unwrap();

    let config: OrdersConfig = client.fetch_typed(&orders()).await.unwrap();
    assert_eq!(config.region, "eu-west");
    assert_eq!(config.limits.workers, 12);
    assert_eq!(config.limits.quota, 12_000_000_000_000_000_000);
    assert!(config.cache.enabled);
    let queue_names: Vec<_> = config
        .queues
        .iter()
        .map(|queue| queue.name.as_str())
        .collect();
    assert_eq!(queue_names, ["inbound", "outbound"]);

    assert_eq!(
        fake.last().header("authorization"),
        Some("Basic YXVkaXRvcjpsMW1pdA==")
    );
}

#[tokio::test]
async fn render_sends_style_and_placeholder_choice() {
    let (addr, fake) = launch(false).await;
    let client = builder_for(addr).build().unwrap();

    let text = client
        .fetch_environment_as_text(&orders(), EnvironmentFormat::Yml)
        .await
        .unwrap();
    assert_eq!(text, "limits:\n  workers: 12\n");
    let received = fake.last();
    assert_eq!(received.render().style, i32::from(pb::Style::Yaml));
    // No choice on the request means "resolve", which this service spells literal = false.
    assert!(!received.render().literal);
    assert_eq!(received.target().branch, "");

    let document = client
        .fetch_environment_document(
            &orders().resolve_placeholders(false),
            EnvironmentFormat::Properties,
        )
        .await
        .unwrap();
    let ConfigDocument::Properties(properties) = document else {
        panic!("expected a properties document, got {document:?}");
    };
    assert_eq!(
        properties
            .entries()
            .get("limits.workers")
            .map(String::as_str),
        Some("12")
    );
    let received = fake.last();
    assert_eq!(received.render().style, i32::from(pb::Style::Properties));
    assert!(received.render().literal);

    let document = client
        .fetch_environment_document(
            &orders().resolve_placeholders(true),
            EnvironmentFormat::Yaml,
        )
        .await
        .unwrap();
    assert_eq!(
        document.to_value().unwrap(),
        json!({ "limits": { "workers": 12 } })
    );
    let received = fake.last();
    assert_eq!(received.render().style, i32::from(pb::Style::Yaml));
    assert!(!received.render().literal);
}

#[tokio::test]
async fn invalid_rendered_yaml_names_the_render_rpc() {
    let (addr, _) = launch(false).await;
    let client = builder_for(addr).build().unwrap();

    let error = client
        .fetch_environment_document(&orders().label("garbled"), EnvironmentFormat::Yaml)
        .await
        .unwrap_err();
    let Error::Yaml { url, .. } = error else {
        panic!("expected Error::Yaml, got {error:?}");
    };
    let rpc = format!(
        "http://{addr}/{}/{}",
        SettingsContract::SERVICE,
        SettingsContract::RENDERED_ENVIRONMENT_METHOD
    );
    assert!(url.contains(&rpc), "{url}");
    assert_eq!(url, format!("{rpc} orders/qa/garbled"));
}

#[tokio::test]
async fn read_returns_binary_and_toml_with_media_type() {
    let (addr, fake) = launch(false).await;
    let client = builder_for(addr).build().unwrap();

    let badge = ResourceRequest::new("orders", ["qa"], "img/badge.png").unwrap();
    let resource = client.fetch_resource(&badge).await.unwrap();
    assert_eq!(resource.bytes(), PNG_HEAD);
    assert_eq!(resource.content_type(), Some("image/png"));
    assert!(matches!(
        resource.parse().unwrap(),
        ConfigDocument::Binary(_)
    ));
    assert_eq!(fake.last().read().file, "img/badge.png");

    #[derive(Debug, Deserialize)]
    struct PoolFile {
        pool: Pool,
    }
    #[derive(Debug, Deserialize)]
    struct Pool {
        size: u32,
        idle_secs: u64,
    }
    // The name has no known extension, so the media type has to pick TOML.
    let pool = ResourceRequest::new("orders", ["qa"], "pool.conf").unwrap();
    let resource = client.fetch_resource(&pool).await.unwrap();
    assert_eq!(resource.content_type(), Some("application/toml"));
    assert!(matches!(resource.parse().unwrap(), ConfigDocument::Toml(_)));
    let file: PoolFile = client.fetch_resource_typed(&pool).await.unwrap();
    assert_eq!((file.pool.size, file.pool.idle_secs), (6, 90));
    assert_eq!(fake.last().read().file, "pool.conf");
}

#[tokio::test]
async fn server_faults_become_grpc_status_with_slug() {
    let (addr, _) = launch(false).await;
    let client = builder_for(addr).build().unwrap();

    let error = client
        .fetch_environment(&orders().label("frozen"))
        .await
        .unwrap_err();
    let Error::GrpcStatus { endpoint, .. } = &error else {
        panic!("expected Error::GrpcStatus, got {error:?}");
    };
    assert_eq!(*endpoint, format!("http://{addr}"));
    let (method, error_code, status) = grpc_failure(error);
    assert_eq!(method, "Load");
    assert_eq!(error_code.as_deref(), Some("branch-frozen"));
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("locked"), "{}", status.message());

    let vault = ResourceRequest::new("orders", ["qa"], "vault/root.key").unwrap();
    let (method, error_code, status) =
        grpc_failure(client.fetch_resource(&vault).await.unwrap_err());
    assert_eq!(method, "Read");
    assert_eq!(error_code.as_deref(), Some("path-forbidden"));
    assert_eq!(status.code(), Code::PermissionDenied);

    // A status with no details at all still arrives, just without a code.
    let unknown = ResourceRequest::new("orders", ["qa"], "docs/intro.md").unwrap();
    let (method, error_code, status) =
        grpc_failure(client.fetch_resource(&unknown).await.unwrap_err());
    assert_eq!(method, "Read");
    assert_eq!(error_code, None);
    assert_eq!(status.code(), Code::NotFound);
}

#[tokio::test]
async fn closed_port_gives_unavailable() {
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();

    let client = builder_for(addr)
        .connect_timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let (method, error_code, status) =
        grpc_failure(client.fetch_environment(&orders()).await.unwrap_err());
    assert_eq!(method, "Load");
    assert_eq!(error_code, None);
    assert_eq!(status.code(), Code::Unavailable);
}

#[tokio::test]
async fn client_timeout_gives_deadline_exceeded() {
    let (addr, fake) = launch(false).await;
    let client = builder_for(addr)
        .timeout(Duration::from_millis(250))
        .build()
        .unwrap();

    let began = Instant::now();
    let error = client
        .fetch_environment(&orders().label("tarpit"))
        .await
        .unwrap_err();
    assert!(
        began.elapsed() < Duration::from_secs(3),
        "{:?}",
        began.elapsed()
    );
    let (method, _, status) = grpc_failure(error);
    assert_eq!(method, "Load");
    assert_eq!(status.code(), Code::DeadlineExceeded, "{status:?}");
    assert_eq!(fake.last().header("grpc-timeout"), Some("250000u"));
}

#[tokio::test]
async fn tls_trust_switches() {
    let (addr, _) = launch(true).await;
    let url = format!("https://localhost:{}", addr.port());
    let tls_builder = || {
        SpringConfigClient::builder(&url)
            .unwrap()
            .grpc(SettingsContract)
    };

    let strict = tls_builder().build().unwrap();
    let (_, _, status) = grpc_failure(strict.fetch_environment(&orders()).await.unwrap_err());
    assert_eq!(status.code(), Code::Unavailable);

    // The certificate does name localhost; its issuer is what fails.
    let names_unchecked = tls_builder()
        .danger_accept_invalid_hostnames(true)
        .build()
        .unwrap();
    let (_, _, status) = grpc_failure(
        names_unchecked
            .fetch_environment(&orders())
            .await
            .unwrap_err(),
    );
    assert_eq!(status.code(), Code::Unavailable);

    let unchecked = tls_builder()
        .danger_accept_invalid_tls(true)
        .build()
        .unwrap();
    let environment = unchecked.fetch_environment(&orders()).await.unwrap();
    assert_eq!(
        environment.effective_properties()["region"],
        json!("eu-west")
    );
}

#[test]
fn build_without_runtime_then_call_inside_one() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (addr, _) = runtime.block_on(launch(false));

    assert!(tokio::runtime::Handle::try_current().is_err());
    let client = builder_for(addr).build().unwrap();

    let environment = runtime
        .block_on(client.fetch_environment(&orders()))
        .unwrap();
    assert_eq!(environment.version.as_deref(), Some(REVISION));
}

#[test]
fn endpoint_with_path_scheme_or_userinfo_is_refused() {
    for url in [
        "https://cfg.example.test:8443/api/v2",
        "grpc://127.0.0.1:50051",
        "http://svc@127.0.0.1:50051",
    ] {
        let error = SpringConfigClient::builder(url)
            .unwrap()
            .grpc(SettingsContract)
            .build()
            .unwrap_err();
        assert!(
            matches!(error, Error::InvalidGrpcEndpoint { .. }),
            "{url}: {error:?}"
        );
    }

    for url in ["https://cfg.example.test:8443", "https://cfg.example.test/"] {
        let client = SpringConfigClient::builder(url)
            .unwrap()
            .grpc(SettingsContract)
            .build()
            .unwrap();
        assert_eq!(client.transport(), Transport::Grpc, "{url}");
    }
}

#[test]
fn http_transport_after_grpc_wins() {
    // gRPC would refuse this URL because of its path.
    let client = SpringConfigClient::builder("https://cfg.example.test:8443/api/v2")
        .unwrap()
        .grpc(SettingsContract)
        .transport(Transport::Http)
        .build()
        .unwrap();
    assert_eq!(client.transport(), Transport::Http);
}

#[tokio::test]
async fn env_selects_grpc_and_code_adds_the_contract() {
    let (addr, fake) = launch(false).await;
    let server_url = format!("http://{addr}");

    let from_env = temp_env::with_vars(
        [
            ("SPRING_CONFIG_SERVER_URL", Some(server_url.as_str())),
            ("SPRING_APPLICATION_NAME", Some("orders")),
            ("SPRING_PROFILES_ACTIVE", Some("qa")),
            ("SPRING_CONFIG_LABEL", Some("main")),
            ("SPRING_CONFIG_TRANSPORT", Some("GRPC")),
        ],
        BootstrapConfig::from_env,
    )
    .unwrap();
    assert!(matches!(
        from_env.build_client(),
        Err(Error::MissingGrpcContract)
    ));

    let bootstrap = from_env.grpc_contract(SettingsContract);
    assert_eq!(
        bootstrap.build_client().unwrap().transport(),
        Transport::Grpc
    );
    let config: OrdersConfig = bootstrap.load_typed().await.unwrap();
    assert_eq!(config.limits.workers, 12);
    let received = fake.last();
    assert_eq!(received.target().branch, "main");
    assert_eq!(received.target().apps, "orders");

    let error = temp_env::with_vars(
        [
            ("SPRING_CONFIG_SERVER_URL", Some(server_url.as_str())),
            ("SPRING_APPLICATION_NAME", Some("orders")),
            ("SPRING_CONFIG_TRANSPORT", Some("sneakernet")),
        ],
        BootstrapConfig::from_env,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::InvalidEnvironmentVariable {
            name: "SPRING_CONFIG_TRANSPORT",
            ..
        }
    ));
}

#[test]
fn bootstrap_equality_follows_the_contract_instance() {
    let plain = || {
        BootstrapConfig::new("http://127.0.0.1:50051", "orders", ["qa"])
            .unwrap()
            .transport(Transport::Grpc)
    };
    assert_eq!(plain(), plain());

    let attached = plain().grpc_contract(SettingsContract);
    let copy = attached.clone();
    assert_eq!(copy, attached);
    assert_ne!(attached, plain());

    let first = plain().grpc_contract(SettingsContract);
    let second = plain().grpc_contract(SettingsContract);
    assert_ne!(first, second);
}

#[tokio::test]
async fn grpc_without_contract_and_unimplemented_defaults() {
    let error = SpringConfigClient::builder("http://127.0.0.1:50051")
        .unwrap()
        .transport(Transport::Grpc)
        .build()
        .unwrap_err();
    assert!(matches!(error, Error::MissingGrpcContract), "{error:?}");

    // grpc_contract only attaches; the transport stays HTTP until something selects gRPC.
    let attached = BootstrapConfig::new("http://127.0.0.1:50051", "orders", ["qa"])
        .unwrap()
        .grpc_contract(SettingsContract)
        .build_client()
        .unwrap();
    assert_eq!(attached.transport(), Transport::Http);

    let (addr, _) = launch(false).await;
    let client = SpringConfigClient::builder(format!("http://{addr}"))
        .unwrap()
        .grpc(LoadOnly)
        .build()
        .unwrap();
    let environment = client.fetch_environment(&orders()).await.unwrap();
    assert_eq!(environment.version.as_deref(), Some(REVISION));

    assert_eq!(LoadOnly::ENVIRONMENT_METHOD, "environment");
    let (method, error_code, status) = grpc_failure(
        client
            .fetch_environment_as_text(&orders(), EnvironmentFormat::Properties)
            .await
            .unwrap_err(),
    );
    assert_eq!(method, "rendered_environment");
    assert_eq!(error_code, None);
    assert_eq!(status.code(), Code::Unimplemented);
    assert!(status.message().contains(LoadOnly::SERVICE));

    let pool = ResourceRequest::new("orders", ["qa"], "pool.conf").unwrap();
    let (method, error_code, status) =
        grpc_failure(client.fetch_resource(&pool).await.unwrap_err());
    assert_eq!(method, "file");
    assert_eq!(error_code, None);
    assert_eq!(status.code(), Code::Unimplemented);
    assert!(status.message().contains(LoadOnly::SERVICE));
}

#[tokio::test]
async fn per_request_authorization_is_left_alone() {
    let (addr, fake) = launch(false).await;
    let client = SpringConfigClient::builder(format!("http://{addr}"))
        .unwrap()
        .grpc(SignsItsOwnCalls)
        .bearer_auth("client-side")
        .header("x-run-id", "9")
        .unwrap()
        .build()
        .unwrap();
    client.fetch_environment(&orders()).await.unwrap();

    let received = fake.last();
    let authorization: Vec<_> = received.metadata.get_all("authorization").iter().collect();
    assert_eq!(authorization, [CONTRACT_TOKEN]);
    assert_eq!(received.header("x-run-id"), Some("9"));
}

#[test]
fn builder_and_bootstrap_are_send_sync_unpin_unwind_safe() {
    fn check<T>()
    where
        T: Send + Sync + Unpin + std::panic::UnwindSafe + std::panic::RefUnwindSafe,
    {
    }
    check::<SpringConfigClientBuilder>();
    check::<BootstrapConfig>();
}

#[tokio::test]
async fn resource_url_names_service_and_read_rpc() {
    let (addr, _) = launch(false).await;
    let client = builder_for(addr).default_label("main").build().unwrap();

    let request = ResourceRequest::new("common,orders", ["qa", "eu"], "pool.conf").unwrap();
    let resource = client.fetch_resource(&request).await.unwrap();
    assert_eq!(resource.path(), "pool.conf");
    let expected = format!(
        "http://{addr}/{}/{} common,orders/qa,eu/main/pool.conf",
        SettingsContract::SERVICE,
        SettingsContract::FILE_METHOD
    );
    assert_eq!(resource.url(), expected);
}

#[tokio::test]
async fn default_error_code_uses_error_info_reason_and_futures_spawn() {
    let (addr, fake) = launch(false).await;
    let quota = orders().label("quota");

    // The trait's own error_code reads google.rpc.ErrorInfo.
    let defaults = SpringConfigClient::builder(format!("http://{addr}"))
        .unwrap()
        .grpc(LoadOnly)
        .header("grpc-timeout", "1S")
        .unwrap()
        .build()
        .unwrap();
    let spawned = tokio::spawn({
        let defaults = defaults.clone();
        let quota = quota.clone();
        async move { defaults.fetch_environment(&quota).await }
    });
    let (method, error_code, status) = grpc_failure(spawned.await.unwrap().unwrap_err());
    assert_eq!(method, "environment");
    assert_eq!(error_code.as_deref(), Some("QUOTA_SPENT"));
    assert_eq!(status.code(), Code::ResourceExhausted);
    // A grpc-timeout header from the builder is overwritten with the 30 s default.
    assert_eq!(fake.last().header("grpc-timeout"), Some("30000000u"));

    // SettingsContract only looks for fixture.v1.Fault.
    let client = builder_for(addr).build().unwrap();
    let (_, error_code, _) = grpc_failure(client.fetch_environment(&quota).await.unwrap_err());
    assert_eq!(error_code, None);

    let empty_reason = rich_status(
        Code::ResourceExhausted,
        "no reason",
        vec![(ERROR_INFO_URL, error_info(""))],
    );
    assert_eq!(LoadOnly.error_code(&empty_reason), None);
    let blank_reason = rich_status(
        Code::ResourceExhausted,
        "blank reason",
        vec![(ERROR_INFO_URL, error_info("   "))],
    );
    assert_eq!(LoadOnly.error_code(&blank_reason), None);
    assert_eq!(LoadOnly.error_code(&Status::internal("plain")), None);

    let rendered = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .fetch_environment_as_text(&orders(), EnvironmentFormat::Yaml)
                .await
        }
    });
    let read = tokio::spawn({
        let client = client.clone();
        async move {
            let pool = ResourceRequest::new("orders", ["qa"], "pool.conf").unwrap();
            client.fetch_resource(&pool).await
        }
    });
    assert_eq!(rendered.await.unwrap().unwrap(), "limits:\n  workers: 12\n");
    assert_eq!(read.await.unwrap().unwrap().bytes(), POOL_TOML.as_bytes());
}

#[test]
fn status_detail_matching_rules() {
    const FAULT: &str = "fixture.v1.Fault";
    let wanted = fault("first-match", false);

    for type_url in [
        FAULT_URL,
        "example.test/registry/fixture.v1.Fault",
        "https://types.example.test/a/b/fixture.v1.Fault",
        FAULT,
    ] {
        let status = rich_status(
            Code::Aborted,
            "conflict",
            vec![
                (ERROR_INFO_URL, error_info("IGNORED")),
                (type_url, wanted.clone()),
                (type_url, fault("second-match", true)),
            ],
        );
        assert_eq!(
            grpc::status_detail(&status, FAULT).as_deref(),
            Some(wanted.as_slice()),
            "{type_url}"
        );
        assert_eq!(
            SettingsContract.error_code(&status).as_deref(),
            Some("first-match"),
            "{type_url}"
        );
    }

    let status = rich_status(Code::Aborted, "conflict", vec![(FAULT_URL, wanted.clone())]);
    for name in [
        "v1.Fault",
        "Fault",
        "fixture.v1.Faults",
        "fixture.v2.Fault",
        "",
    ] {
        assert_eq!(grpc::status_detail(&status, name), None, "{name:?}");
    }
    let near_miss = rich_status(
        Code::Aborted,
        "conflict",
        vec![("type.googleapis.com/xfixture.v1.Fault", wanted.clone())],
    );
    assert_eq!(grpc::status_detail(&near_miss, FAULT), None);

    let no_details = rich_status(Code::Aborted, "conflict", Vec::new());
    assert_eq!(grpc::status_detail(&no_details, FAULT), None);
    assert_eq!(
        grpc::status_detail(&Status::aborted("conflict"), FAULT),
        None
    );

    let garbage = Status::with_details(Code::Aborted, "conflict", vec![0x0a, 0xff, 0x01].into());
    assert_eq!(grpc::status_detail(&garbage, FAULT), None);
    assert_eq!(SettingsContract.error_code(&garbage), None);
}

#[test]
fn no_proto_or_generated_code_in_the_crate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        !root.join("proto").exists(),
        "a proto/ directory exists at the repository root"
    );

    let mut dirs = vec![root.join("src")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                assert_ne!(path.file_name(), Some(OsStr::new("generated")), "{path:?}");
                dirs.push(path);
            } else {
                assert_ne!(path.extension(), Some(OsStr::new("proto")), "{path:?}");
            }
        }
    }
}

#[tokio::test]
async fn comma_only_names_are_refused_before_the_contract() {
    let (addr, fake) = launch(false).await;
    let client = builder_for(addr).build().unwrap();

    // Both requests pass their own validation but leave nothing after the comma split.
    let no_application = EnvironmentRequest::new(" , ", ["qa"]).unwrap();
    assert!(matches!(
        client.fetch_environment(&no_application).await.unwrap_err(),
        Error::EmptyApplication
    ));
    let no_profiles = EnvironmentRequest::new("orders", [",", " "]).unwrap();
    assert!(matches!(
        client
            .fetch_environment_as_text(&no_profiles, EnvironmentFormat::Yaml)
            .await
            .unwrap_err(),
        Error::EmptyProfiles
    ));
    let file = ResourceRequest::new(",", ["qa"], "pool.conf").unwrap();
    assert!(matches!(
        client.fetch_resource(&file).await.unwrap_err(),
        Error::EmptyApplication
    ));

    assert!(
        fake.log.lock().unwrap().is_empty(),
        "no call may reach the server"
    );
}

#[tokio::test]
async fn file_paths_reach_the_contract_as_http_would_send_them() {
    let (addr, fake) = launch(false).await;
    let client = builder_for(addr).build().unwrap();

    // Whitespace before the slash keeps the slash in ResourceRequest::path().
    let leading = ResourceRequest::new("orders", ["qa"], " /pool.conf").unwrap();
    assert_eq!(leading.path(), "/pool.conf");
    let resource = client.fetch_resource(&leading).await.unwrap();
    assert_eq!(fake.last().read().file, "pool.conf");
    assert!(
        resource.url().ends_with(" orders/qa/pool.conf"),
        "{}",
        resource.url()
    );

    let doubled = ResourceRequest::new("orders", ["qa"], "img//badge.png").unwrap();
    client.fetch_resource(&doubled).await.unwrap();
    assert_eq!(fake.last().read().file, "img/badge.png");

    // Dot segments are dropped, not resolved, as the HTTP request path drops them.
    let dotted = ResourceRequest::new("orders", ["qa"], "./img/../badge.png").unwrap();
    client.fetch_resource(&dotted).await.unwrap();
    assert_eq!(fake.last().read().file, "img/badge.png");
    let climbing = ResourceRequest::new("orders", ["qa"], "../pool.conf").unwrap();
    client.fetch_resource(&climbing).await.unwrap();
    assert_eq!(fake.last().read().file, "pool.conf");
    let only_dots = ResourceRequest::new("orders", ["qa"], "./..").unwrap();
    assert!(matches!(
        client.fetch_resource(&only_dots).await.unwrap_err(),
        Error::EmptyResourcePath
    ));
}

#[tokio::test]
async fn a_huge_timeout_is_capped_instead_of_panicking() {
    let (addr, fake) = launch(false).await;
    let client = builder_for(addr)
        .timeout(Duration::from_secs(u64::MAX))
        .build()
        .unwrap();
    client.fetch_environment(&orders()).await.unwrap();
    assert_eq!(fake.last().header("grpc-timeout"), Some("99999999H"));

    // The same value can come from the environment.
    let server_url = format!("http://{addr}");
    let bootstrap = temp_env::with_vars(
        [
            ("SPRING_CONFIG_SERVER_URL", Some(server_url.as_str())),
            ("SPRING_APPLICATION_NAME", Some("orders")),
            ("SPRING_PROFILES_ACTIVE", Some("qa")),
            ("SPRING_CONFIG_TRANSPORT", Some("grpc")),
            ("SPRING_CONFIG_TIMEOUT_SECS", Some("18446744073709551615")),
        ],
        BootstrapConfig::from_env,
    )
    .unwrap()
    .grpc_contract(SettingsContract);
    bootstrap.build_client().unwrap();
}
