use std::string::FromUtf8Error;

use reqwest::StatusCode;
use thiserror::Error;

/// Result type used by this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors returned by this crate.
///
/// `InvalidGrpcEndpoint`, `MissingGrpcContract` and `GrpcStatus` exist only with the
/// `grpc` cargo feature. Cargo
/// turns a feature on for the whole build when any crate in the build asks for it, so a
/// `match` that names every variant can stop compiling when some other crate enables
/// `grpc`. Use a wildcard arm for the variants you do not handle.
#[derive(Debug, Error)]
pub enum Error {
    /// The base URL could not be parsed.
    ///
    /// Over HTTP, a URL that parses but cannot take a path, such as
    /// `mailto:admin@example.org`, is also reported this way when a request is made.
    #[error("base URL is invalid: {0}")]
    InvalidBaseUrl(String),

    /// The base URL contains a query string or fragment, which is not supported.
    #[error("base URL must not contain a query string or fragment: {0}")]
    InvalidBaseUrlShape(String),

    /// The application name is empty or blank.
    #[error("application name cannot be empty")]
    EmptyApplication,

    /// No profiles were given, or every profile was blank.
    #[error("at least one profile must be provided")]
    EmptyProfiles,

    /// The resource path is blank once slashes and backslashes at either end are removed.
    #[error("resource path cannot be empty")]
    EmptyResourcePath,

    /// A required bootstrap setting is missing or blank.
    ///
    /// [`BootstrapConfig::from_env`](crate::BootstrapConfig::from_env) returns this when a
    /// required variable is unset or blank.
    /// [`BootstrapConfig::new`](crate::BootstrapConfig::new) returns it when the server URL
    /// or the application name is blank, naming the variable that would supply it.
    #[error("environment variable `{name}` is required")]
    MissingEnvironmentVariable {
        /// The environment variable name.
        name: &'static str,
    },

    /// An environment variable read by
    /// [`BootstrapConfig::from_env`](crate::BootstrapConfig::from_env) has a value it
    /// cannot use.
    ///
    /// This includes `SPRING_CONFIG_TRANSPORT=grpc` when the `grpc` cargo feature is off.
    #[error("environment variable `{name}` is invalid: {reason} (value: {value})")]
    InvalidEnvironmentVariable {
        /// The environment variable name.
        name: &'static str,
        /// Why the value was rejected.
        reason: &'static str,
        /// The value that was read, with surrounding whitespace removed.
        value: String,
    },

    /// The bootstrap settings are incomplete or conflict.
    ///
    /// [`BootstrapConfig::new`](crate::BootstrapConfig::new) returns this when every
    /// profile is blank or none is given, and
    /// [`BootstrapConfig::from_env`](crate::BootstrapConfig::from_env) when a bearer token
    /// is set together with a user name or password.
    #[error("bootstrap configuration is invalid: {0}")]
    InvalidBootstrapConfiguration(String),

    /// A header name passed to
    /// [`SpringConfigClientBuilder::header`](crate::SpringConfigClientBuilder::header) is
    /// not a valid HTTP header name.
    ///
    /// The check is the same for both transports.
    #[error("header name is invalid: {0}")]
    InvalidHeaderName(String),

    /// A header value is invalid.
    ///
    /// [`SpringConfigClientBuilder::header`](crate::SpringConfigClientBuilder::header)
    /// returns this with either transport. With the gRPC transport,
    /// [`build`](crate::SpringConfigClientBuilder::build) also returns it when the user
    /// agent or the bearer token cannot be sent as gRPC metadata. Over HTTP, `build`
    /// reports an invalid user agent as [`Error::Transport`], and an invalid bearer token
    /// makes each fetch fail with [`Error::Transport`].
    #[error("header value is invalid for `{name}`: {value}")]
    InvalidHeaderValue {
        /// The header name.
        name: String,
        /// The rejected value, or `<redacted>` for a bearer token.
        value: String,
    },

    /// The HTTP client could not be created, or an HTTP request failed before the response
    /// was fully read.
    ///
    /// For requests, this covers connection, TLS and timeout errors, errors while reading
    /// the body, and requests that cannot be built, such as one whose bearer token is not a
    /// valid header value. [`build`](crate::SpringConfigClientBuilder::build) returns it
    /// when the HTTP client cannot be created, for example because the user agent is not a
    /// valid header value. HTTP transport only: gRPC calls fail with `Error::GrpcStatus`.
    #[error("request to {url} failed: {source}")]
    Transport {
        /// The request URL, or the base URL when the HTTP client could not be created.
        url: String,
        /// The error from `reqwest`.
        #[source]
        source: reqwest::Error,
    },

    /// The config server returned a non-success HTTP status.
    ///
    /// HTTP transport only: a gRPC server reports failures as `Error::GrpcStatus`.
    #[error("config server returned {status} for {url}: {body}")]
    HttpStatus {
        /// The HTTP status code.
        status: StatusCode,
        /// The request URL.
        url: String,
        /// The response body, or an empty string if it could not be read.
        body: String,
    },

    /// JSON content could not be parsed.
    ///
    /// Returned when the HTTP `Environment` response is not valid JSON or does not have
    /// the shape of an `Environment`, and for JSON resources fetched over either transport.
    #[error("response from {url} is not valid JSON: {source}")]
    Json {
        /// Where the content came from: the request URL over HTTP, or a description of the
        /// call over gRPC.
        url: String,
        /// The parse error.
        #[source]
        source: serde_json::Error,
    },

    /// YAML content could not be parsed.
    ///
    /// Returned for YAML from
    /// [`fetch_environment_document`](crate::SpringConfigClient::fetch_environment_document)
    /// and for YAML resources, over either transport.
    #[error("response from {url} is not valid YAML: {source}")]
    Yaml {
        /// Where the content came from: the request URL over HTTP, or a description of the
        /// call over gRPC.
        url: String,
        /// The parse error.
        #[source]
        source: serde_yaml::Error,
    },

    /// A TOML resource could not be parsed.
    #[error("response from {url} is not valid TOML: {source}")]
    Toml {
        /// Where the content came from: the request URL over HTTP, or a description of the
        /// call over gRPC.
        url: String,
        /// The parse error.
        #[source]
        source: toml::de::Error,
    },

    /// Java properties text could not be parsed.
    ///
    /// The parser rejects only a malformed `\uXXXX` escape or one that names a UTF-16
    /// surrogate. Returned for properties from
    /// [`fetch_environment_document`](crate::SpringConfigClient::fetch_environment_document),
    /// for properties resources, and by
    /// [`PropertiesDocument::parse`](crate::PropertiesDocument::parse).
    #[error("response from {origin} is not valid Java properties: {reason}")]
    Properties {
        /// Where the text came from: the request URL over HTTP, a description of the call
        /// over gRPC, or the `origin` passed to `PropertiesDocument::parse`.
        origin: String,
        /// What is wrong, starting with the line number, such as `line 3: ...`.
        reason: String,
    },

    /// Content that should be text is not valid UTF-8.
    ///
    /// Returned for HTTP response bodies read as text, and for resources read with
    /// [`ConfigResource::text`](crate::ConfigResource::text) or parsed when the file
    /// extension or content type names a text format, over either transport.
    #[error("response from {url} is not valid UTF-8: {source}")]
    Utf8 {
        /// Where the content came from: the request URL over HTTP, or a description of the
        /// call over gRPC.
        url: String,
        /// The UTF-8 decode error.
        #[source]
        source: FromUtf8Error,
    },

    /// The document is plain text or binary, so it cannot be converted to a value or
    /// deserialized into a Rust type.
    #[error("typed deserialization is not supported for {format}")]
    UnsupportedBindingFormat {
        /// `text` or `binary`.
        format: &'static str,
    },

    /// The base URL cannot be used as a gRPC endpoint.
    ///
    /// [`build`](crate::SpringConfigClientBuilder::build) returns this with the gRPC
    /// transport when the scheme is not `http` or `https`, the URL has a path other than
    /// `/`, it contains a user name or password, or its host cannot be used in a URI. Only
    /// exists with the `grpc` cargo feature.
    #[cfg(feature = "grpc")]
    #[error("gRPC endpoint {endpoint} is invalid: {reason}")]
    InvalidGrpcEndpoint {
        /// The base URL.
        endpoint: String,
        /// Why it cannot be used.
        reason: &'static str,
    },

    /// The gRPC transport was selected without a contract.
    ///
    /// [`build`](crate::SpringConfigClientBuilder::build) and
    /// [`BootstrapConfig::build_client`](crate::BootstrapConfig::build_client) return this
    /// when the transport is gRPC, for example from `SPRING_CONFIG_TRANSPORT=grpc`, and no
    /// contract was given with `SpringConfigClientBuilder::grpc` or
    /// `BootstrapConfig::grpc_contract`. Only exists with the `grpc` cargo feature.
    #[cfg(feature = "grpc")]
    #[error("the gRPC transport needs a contract; pass one to `grpc` or `grpc_contract`")]
    MissingGrpcContract,

    /// A gRPC call failed.
    ///
    /// This covers a non-OK status sent by the server and failures on the client side,
    /// which tonic also reports as a status: an unreachable server or a failed TLS
    /// handshake gives `Unavailable`, a call that runs past its deadline (the builder's
    /// `timeout`, 30 seconds by default) gives `DeadlineExceeded`, and a reply
    /// larger than the generated client accepts gives `OutOfRange` (see
    /// `grpc::MAX_DECODING_MESSAGE_SIZE`). Only exists with the `grpc` cargo feature.
    ///
    /// The variant is `#[non_exhaustive]`: match it with `..` so fields can be added later.
    #[cfg(feature = "grpc")]
    #[non_exhaustive]
    #[error(
        "gRPC call {method} to {endpoint} failed with {code:?}: {message}",
        code = .status.code(),
        message = .status.message()
    )]
    GrpcStatus {
        /// The endpoint the call went to, such as `http://localhost:9090`.
        endpoint: String,
        /// The contract's name for the operation that failed: its `ENVIRONMENT_METHOD`,
        /// `RENDERED_ENVIRONMENT_METHOD` or `FILE_METHOD` constant.
        method: &'static str,
        /// The machine-readable code from the contract's `error_code`, which by default
        /// reads `google.rpc.ErrorInfo`, or `None`.
        error_code: Option<String>,
        /// The gRPC status, with its code and message.
        #[source]
        status: Box<tonic::Status>,
    },

    /// The configuration could not be deserialized into the requested Rust type.
    #[error("failed to bind configuration from {origin}: {source}")]
    Bind {
        /// What was being deserialized, such as `YAML document`.
        origin: String,
        /// The Serde error.
        #[source]
        source: serde_json::Error,
    },
}
