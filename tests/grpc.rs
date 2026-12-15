//! gRPC transport tests against an in-process `configserver.v1.ConfigService`.
#![cfg(feature = "grpc")]

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use scconfig_rs::{
    BootstrapConfig, ConfigDocument, EnvironmentFormat, EnvironmentRequest, Error, ResourceRequest,
    SpringConfigClient, Transport,
};
use serde::Deserialize;
use serde_json::json;
use tonic::{
    Request, Response, Status,
    metadata::MetadataMap,
    transport::{Identity, Server, ServerTlsConfig, server::TcpIncoming},
};

#[allow(dead_code, clippy::all)]
mod pb {
    include!("support/generated/configserver.v1.rs");
}

use pb::{
    config_service_server::{ConfigService, ConfigServiceServer},
    property::Value as Typed,
};

/// What the test server saw on its last call.
#[derive(Default)]
struct Seen {
    metadata: Option<MetadataMap>,
    selector: Option<pb::EnvironmentSelector>,
    resolve_placeholders: Option<bool>,
    format: Option<i32>,
    path: Option<String>,
}

#[derive(Clone, Default)]
struct TestService {
    seen: Arc<Mutex<Seen>>,
}

impl TestService {
    fn record<T>(&self, request: &Request<T>, selector: Option<pb::EnvironmentSelector>) {
        let mut seen = self.seen.lock().unwrap();
        seen.metadata = Some(request.metadata().clone());
        seen.selector = selector;
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap()
    }
}

fn property(key: &str, value: Option<Typed>) -> pb::Property {
    pb::Property {
        key: key.to_string(),
        value,
        origin: None,
    }
}

fn error_status(code: tonic::Code, error_code: &str, message: &str) -> Status {
    use prost::Message;

    #[derive(Clone, PartialEq, Message)]
    struct RpcStatus {
        #[prost(int32, tag = "1")]
        code: i32,
        #[prost(string, tag = "2")]
        message: String,
        #[prost(message, repeated, tag = "3")]
        details: Vec<Any>,
    }

    #[derive(Clone, PartialEq, Message)]
    struct Any {
        #[prost(string, tag = "1")]
        type_url: String,
        #[prost(bytes = "vec", tag = "2")]
        value: Vec<u8>,
    }

    let detail = pb::ErrorDetail {
        code: error_code.to_string(),
        detail: message.to_string(),
    };
    let status = RpcStatus {
        code: code as i32,
        message: message.to_string(),
        details: vec![Any {
            type_url: "type.googleapis.com/configserver.v1.ErrorDetail".to_string(),
            value: detail.encode_to_vec(),
        }],
    };
    Status::with_details(code, message, status.encode_to_vec().into())
}

#[tonic::async_trait]
impl ConfigService for TestService {
    async fn get_environment(
        &self,
        request: Request<pb::GetEnvironmentRequest>,
    ) -> Result<Response<pb::GetEnvironmentResponse>, Status> {
        self.record(&request, request.get_ref().selector.clone());
        let message = request.into_inner();
        self.seen().resolve_placeholders = Some(message.resolve_placeholders);

        let selector = message.selector.unwrap_or_default();
        if selector.label == "missing" {
            return Err(error_status(
                tonic::Code::NotFound,
                "CFG-LABEL-NOT-FOUND",
                "No such label: missing",
            ));
        }

        Ok(Response::new(pb::GetEnvironmentResponse {
            selector: Some(selector),
            version: "abc123".to_string(),
            state: String::new(),
            property_sources: vec![
                pb::PropertySource {
                    name: "repo/service/dev/inventory-service.yml".to_string(),
                    path: "service/dev/inventory-service.yml".to_string(),
                    properties: vec![
                        property("server.port", Some(Typed::IntValue(9090))),
                        property("features.enabled", Some(Typed::BoolValue(true))),
                        property("ratio", Some(Typed::DoubleValue(0.75))),
                        property("name", Some(Typed::StringValue("inventory".into()))),
                    ],
                },
                pb::PropertySource {
                    name: "repo/service/dev/application.yml".to_string(),
                    path: "service/dev/application.yml".to_string(),
                    properties: vec![
                        property("server.port", Some(Typed::IntValue(8080))),
                        property("replicas[0].id", Some(Typed::StringValue("blue".into()))),
                        property("replicas[1].id", Some(Typed::StringValue("green".into()))),
                        property(
                            "big.unsigned",
                            Some(Typed::BigIntegerValue("18446744073709551615".into())),
                        ),
                        property(
                            "big.huge",
                            Some(Typed::BigIntegerValue(
                                "123456789012345678901234567890".into(),
                            )),
                        ),
                        property("empty", None),
                    ],
                },
            ],
            not_modified: false,
        }))
    }

    async fn get_rendered_environment(
        &self,
        request: Request<pb::GetRenderedEnvironmentRequest>,
    ) -> Result<Response<pb::GetRenderedEnvironmentResponse>, Status> {
        self.record(&request, request.get_ref().selector.clone());
        let message = request.into_inner();
        {
            let mut seen = self.seen();
            seen.resolve_placeholders = Some(message.resolve_placeholders);
            seen.format = Some(message.format);
        }

        let content = match pb::RenderFormat::try_from(message.format) {
            Ok(pb::RenderFormat::Yaml) => "server:\n  port: 9090\n",
            Ok(pb::RenderFormat::Properties) => "server.port: 9090\n",
            _ => return Err(Status::invalid_argument("bad format")),
        };
        Ok(Response::new(pb::GetRenderedEnvironmentResponse {
            version: "abc123".to_string(),
            format: message.format,
            content: content.to_string(),
            content_type: "application/yaml".to_string(),
        }))
    }

    async fn get_file(
        &self,
        request: Request<pb::GetFileRequest>,
    ) -> Result<Response<pb::GetFileResponse>, Status> {
        self.record(&request, request.get_ref().selector.clone());
        let message = request.into_inner();
        {
            let mut seen = self.seen();
            seen.resolve_placeholders = Some(message.resolve_placeholders);
            seen.path = Some(message.path.clone());
        }

        let content = match message.path.as_str() {
            "keystore.p12" => vec![0, 159, 146, 150, 255],
            "settings.toml" => b"[server]\nport = 7070\n".to_vec(),
            _ => {
                return Err(error_status(
                    tonic::Code::NotFound,
                    "CFG-FILE-NOT-FOUND",
                    "No such file",
                ));
            }
        };
        Ok(Response::new(pb::GetFileResponse {
            version: "abc123".to_string(),
            path: format!("service/dev/{}", message.path),
            content,
            content_type: "application/octet-stream".to_string(),
        }))
    }
}

/// Starts the test service, over TLS with a self-signed `localhost` certificate when
/// `tls` is set.
async fn start(tls: bool) -> (SocketAddr, TestService) {
    let service = TestService::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let mut server = Server::builder();
    if tls {
        let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let identity =
            Identity::from_pem(certified.cert.pem(), certified.signing_key.serialize_pem());
        server = server
            .tls_config(ServerTlsConfig::new().identity(identity))
            .unwrap();
    }

    let router = server.add_service(ConfigServiceServer::new(service.clone()));
    tokio::spawn(router.serve_with_incoming(TcpIncoming::from(listener)));
    (addr, service)
}

fn grpc_client(addr: SocketAddr) -> scconfig_rs::SpringConfigClientBuilder {
    SpringConfigClient::builder(format!("http://{addr}"))
        .unwrap()
        .transport(Transport::Grpc)
}

#[derive(Debug, Deserialize)]
struct AppConfig {
    server: ServerConfig,
    features: Features,
    replicas: Vec<Replica>,
}

#[derive(Debug, Deserialize)]
struct ServerConfig {
    port: u16,
}

#[derive(Debug, Deserialize)]
struct Features {
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct Replica {
    id: String,
}

#[tokio::test]
async fn fetches_environment_over_grpc() {
    let (addr, service) = start(false).await;
    let client = grpc_client(addr)
        .default_label("main")
        .bearer_auth("secret-token")
        .header("x-tenant", "acme")
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(client.transport(), Transport::Grpc);

    let request = EnvironmentRequest::new("shared,inventory-service", ["dev", "aws"]).unwrap();
    let environment = client.fetch_environment(&request).await.unwrap();

    assert_eq!(environment.name, "shared,inventory-service");
    assert_eq!(environment.profiles, ["dev,aws"]);
    assert_eq!(environment.label.as_deref(), Some("main"));
    assert_eq!(environment.version.as_deref(), Some("abc123"));
    assert_eq!(environment.state.as_deref(), Some(""));
    assert_eq!(environment.property_sources.len(), 2);

    let properties = environment.effective_properties();
    assert_eq!(properties["server.port"], json!(9090));
    assert_eq!(properties["features.enabled"], json!(true));
    assert_eq!(properties["ratio"], json!(0.75));
    assert_eq!(properties["big.unsigned"], json!(u64::MAX));
    assert_eq!(
        properties["big.huge"],
        json!("123456789012345678901234567890")
    );
    assert_eq!(properties["empty"], json!(null));

    let seen = service.seen();
    let selector = seen.selector.as_ref().unwrap();
    assert_eq!(selector.applications, ["shared", "inventory-service"]);
    assert_eq!(selector.profiles, ["dev", "aws"]);
    assert_eq!(selector.label, "main");
    assert_eq!(seen.resolve_placeholders, Some(false));

    let metadata = seen.metadata.as_ref().unwrap();
    assert_eq!(
        metadata.get("authorization").unwrap(),
        "Bearer secret-token"
    );
    assert_eq!(metadata.get("x-tenant").unwrap(), "acme");
    assert!(metadata.get("grpc-timeout").is_some());
    assert!(
        metadata
            .get("user-agent")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("scconfig-rs/")
    );
}

#[tokio::test]
async fn binds_typed_configuration_over_grpc() {
    let (addr, service) = start(false).await;
    let client = grpc_client(addr)
        .basic_auth("config", "s3cret")
        .build()
        .unwrap();

    let request = EnvironmentRequest::new("inventory-service", ["dev"])
        .unwrap()
        .label("feature(_)x");
    let config: AppConfig = client.fetch_typed(&request).await.unwrap();

    assert_eq!(config.server.port, 9090);
    assert!(config.features.enabled);
    assert_eq!(config.replicas[0].id, "blue");
    assert_eq!(config.replicas[1].id, "green");

    let seen = service.seen();
    assert_eq!(seen.selector.as_ref().unwrap().label, "feature/x");
    assert_eq!(
        seen.metadata
            .as_ref()
            .unwrap()
            .get("authorization")
            .unwrap(),
        "Basic Y29uZmlnOnMzY3JldA=="
    );
}

#[tokio::test]
async fn fetches_rendered_environment_over_grpc() {
    let (addr, service) = start(false).await;
    let client = grpc_client(addr).build().unwrap();
    let request = EnvironmentRequest::new("inventory-service", ["dev"]).unwrap();

    let yaml = client
        .fetch_environment_as_text(&request, EnvironmentFormat::Yml)
        .await
        .unwrap();
    assert_eq!(yaml, "server:\n  port: 9090\n");
    {
        let seen = service.seen();
        assert_eq!(seen.format, Some(pb::RenderFormat::Yaml as i32));
        // Spring resolves placeholders unless the request says otherwise.
        assert_eq!(seen.resolve_placeholders, Some(true));
        assert_eq!(seen.selector.as_ref().unwrap().label, "");
    }

    let request = request.resolve_placeholders(false);
    let document = client
        .fetch_environment_document(&request, EnvironmentFormat::Properties)
        .await
        .unwrap();
    match document {
        ConfigDocument::Properties(properties) => {
            assert_eq!(
                properties.entries().get("server.port").map(String::as_str),
                Some("9090")
            );
        }
        other => panic!("expected properties, got {other:?}"),
    }
    let seen = service.seen();
    assert_eq!(seen.format, Some(pb::RenderFormat::Properties as i32));
    assert_eq!(seen.resolve_placeholders, Some(false));
}

#[tokio::test]
async fn fetches_files_over_grpc() {
    let (addr, service) = start(false).await;
    let client = grpc_client(addr).build().unwrap();

    let binary = ResourceRequest::new("inventory-service", ["dev"], "keystore.p12").unwrap();
    let resource = client.fetch_resource(&binary).await.unwrap();
    assert_eq!(resource.bytes(), &[0, 159, 146, 150, 255]);
    assert_eq!(resource.content_type(), Some("application/octet-stream"));
    assert!(matches!(
        resource.parse().unwrap(),
        ConfigDocument::Binary(_)
    ));
    {
        let seen = service.seen();
        assert_eq!(seen.path.as_deref(), Some("keystore.p12"));
        assert_eq!(seen.resolve_placeholders, Some(false));
    }

    #[derive(Debug, Deserialize)]
    struct Settings {
        server: ServerConfig,
    }
    let toml = ResourceRequest::new("inventory-service", ["dev"], "settings.toml").unwrap();
    let settings: Settings = client.fetch_resource_typed(&toml).await.unwrap();
    assert_eq!(settings.server.port, 7070);
}

#[tokio::test]
async fn reports_grpc_status_and_error_code() {
    let (addr, _) = start(false).await;
    let client = grpc_client(addr).build().unwrap();

    let request = EnvironmentRequest::new("inventory-service", ["dev"])
        .unwrap()
        .label("missing");
    match client.fetch_environment(&request).await.unwrap_err() {
        Error::GrpcStatus {
            method,
            error_code,
            status,
            ..
        } => {
            assert_eq!(method, "GetEnvironment");
            assert_eq!(error_code.as_deref(), Some("CFG-LABEL-NOT-FOUND"));
            assert_eq!(status.code(), tonic::Code::NotFound);
        }
        other => panic!("unexpected error: {other}"),
    }

    let request = ResourceRequest::new("inventory-service", ["dev"], "nope.txt").unwrap();
    match client.fetch_resource(&request).await.unwrap_err() {
        Error::GrpcStatus { error_code, .. } => {
            assert_eq!(error_code.as_deref(), Some("CFG-FILE-NOT-FOUND"));
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[tokio::test]
async fn reports_unreachable_server_as_unavailable() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);

    let client = grpc_client(addr)
        .connect_timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let request = EnvironmentRequest::new("inventory-service", ["dev"]).unwrap();
    match client.fetch_environment(&request).await.unwrap_err() {
        Error::GrpcStatus { status, .. } => assert_eq!(status.code(), tonic::Code::Unavailable),
        other => panic!("unexpected error: {other}"),
    }
}

#[tokio::test]
async fn connects_over_tls() {
    let (addr, _) = start(true).await;
    let request = EnvironmentRequest::new("inventory-service", ["dev"]).unwrap();
    let url = format!("https://localhost:{}", addr.port());

    // A self-signed certificate is refused by default...
    let strict = SpringConfigClient::builder(&url)
        .unwrap()
        .transport(Transport::Grpc)
        .build()
        .unwrap();
    match strict.fetch_environment(&request).await.unwrap_err() {
        Error::GrpcStatus { status, .. } => assert_eq!(status.code(), tonic::Code::Unavailable),
        other => panic!("unexpected error: {other}"),
    }

    // ...and ignoring only the host name does not help with an untrusted chain...
    let hostnames_only = SpringConfigClient::builder(&url)
        .unwrap()
        .transport(Transport::Grpc)
        .danger_accept_invalid_hostnames(true)
        .build()
        .unwrap();
    assert!(hostnames_only.fetch_environment(&request).await.is_err());

    // ...but is accepted when certificate validation is turned off.
    let insecure = SpringConfigClient::builder(&url)
        .unwrap()
        .transport(Transport::Grpc)
        .danger_accept_invalid_tls(true)
        .build()
        .unwrap();
    let environment = insecure.fetch_environment(&request).await.unwrap();
    assert_eq!(
        environment.effective_properties()["server.port"],
        json!(9090)
    );
}

#[test]
fn builds_outside_a_runtime_and_connects_inside_one() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (addr, _) = runtime.block_on(start(false));

    // No runtime is running here: building must not need one.
    let client = grpc_client(addr).build().unwrap();

    let request = EnvironmentRequest::new("inventory-service", ["dev"]).unwrap();
    let environment = runtime
        .block_on(client.fetch_environment(&request))
        .unwrap();
    assert_eq!(environment.property_sources.len(), 2);
}

#[test]
fn rejects_unusable_grpc_endpoints() {
    for url in [
        "http://localhost:9090/config",
        "ftp://localhost:9090",
        "http://user:pass@localhost:9090",
    ] {
        let error = SpringConfigClient::builder(url)
            .unwrap()
            .transport(Transport::Grpc)
            .build()
            .unwrap_err();
        assert!(
            matches!(error, Error::InvalidGrpcEndpoint { .. }),
            "{url}: {error}"
        );
    }

    // A trailing slash is not a path.
    SpringConfigClient::builder("https://config.example.org/")
        .unwrap()
        .transport(Transport::Grpc)
        .build()
        .unwrap();
}

#[tokio::test]
async fn bootstraps_over_grpc_from_the_environment() {
    let (addr, service) = start(false).await;
    let server_url = format!("http://{addr}");

    let bootstrap = temp_env::with_vars(
        [
            ("SPRING_CONFIG_SERVER_URL", Some(server_url.as_str())),
            ("SPRING_APPLICATION_NAME", Some("inventory-service")),
            ("SPRING_PROFILES_ACTIVE", Some("dev")),
            ("SPRING_CONFIG_LABEL", Some("main")),
            ("SPRING_CONFIG_TRANSPORT", Some("GRPC")),
        ],
        BootstrapConfig::from_env,
    )
    .unwrap();

    assert_eq!(
        bootstrap.build_client().unwrap().transport(),
        Transport::Grpc
    );
    let config: AppConfig = bootstrap.load_typed().await.unwrap();
    assert_eq!(config.server.port, 9090);
    assert_eq!(service.seen().selector.as_ref().unwrap().label, "main");

    let error = temp_env::with_vars(
        [
            ("SPRING_CONFIG_SERVER_URL", Some(server_url.as_str())),
            ("SPRING_APPLICATION_NAME", Some("inventory-service")),
            ("SPRING_CONFIG_TRANSPORT", Some("carrier-pigeon")),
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
