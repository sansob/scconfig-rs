use std::{env, time::Duration};

use serde::de::DeserializeOwned;

use crate::{Environment, EnvironmentRequest, Error, Result, SpringConfigClient, Transport};

/// Settings for fetching configuration from a config server when a service starts.
///
/// Create it from `SPRING_*` environment variables with [`from_env`](Self::from_env), or
/// from explicit values with [`new`](Self::new). [`load_typed`](Self::load_typed) and
/// [`load_environment`](Self::load_environment) build a client and fetch in one call; they
/// need a Tokio runtime. For other calls, such as
/// [`SpringConfigClient::fetch_environment_as_text`], take the client and the request from
/// [`build_client`](Self::build_client) and
/// [`environment_request`](Self::environment_request).
///
/// The `Debug` output includes the password and bearer token, so do not log it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapConfig {
    server_url: String,
    application: String,
    profiles: Vec<String>,
    label: Option<String>,
    username: Option<String>,
    password: Option<String>,
    bearer_token: Option<String>,
    accept_invalid_tls: bool,
    timeout: Option<Duration>,
    transport: Transport,
    #[cfg(feature = "grpc")]
    grpc_contract: Option<crate::grpc::ContractHandle>,
}

impl BootstrapConfig {
    /// Environment variable used for the config server base URL, or the gRPC endpoint when
    /// the transport is `grpc`.
    pub const SERVER_URL_ENV: &'static str = "SPRING_CONFIG_SERVER_URL";
    /// Environment variable used for the application name.
    pub const APPLICATION_ENV: &'static str = "SPRING_APPLICATION_NAME";
    /// Environment variable used for the active profiles, as a comma-separated list.
    pub const PROFILES_ENV: &'static str = "SPRING_PROFILES_ACTIVE";
    /// Environment variable used for the config label.
    pub const LABEL_ENV: &'static str = "SPRING_CONFIG_LABEL";
    /// Environment variable used for the config server user name.
    pub const USERNAME_ENV: &'static str = "SPRING_CONFIG_USERNAME";
    /// Environment variable used for the config server password.
    pub const PASSWORD_ENV: &'static str = "SPRING_CONFIG_PASSWORD";
    /// Environment variable used for a config server bearer token.
    pub const BEARER_TOKEN_ENV: &'static str = "SPRING_CONFIG_BEARER_TOKEN";
    /// Environment variable used to disable TLS certificate and host name validation.
    pub const INSECURE_TLS_ENV: &'static str = "SPRING_CONFIG_INSECURE_TLS";
    /// Environment variable used for the request timeout, in whole seconds.
    pub const TIMEOUT_SECONDS_ENV: &'static str = "SPRING_CONFIG_TIMEOUT_SECS";
    /// Environment variable used to select the transport: `http` (default) or `grpc`.
    pub const TRANSPORT_ENV: &'static str = "SPRING_CONFIG_TRANSPORT";

    /// Creates a bootstrap configuration from explicit values instead of environment
    /// variables.
    ///
    /// Values are trimmed and blank profiles are dropped. The transport is HTTP, with no
    /// label, credentials or timeout and with TLS checks on; the setter methods change
    /// them. The URL is not checked until [`build_client`](Self::build_client).
    ///
    /// # Errors
    ///
    /// A blank `server_url` or `application` returns [`Error::MissingEnvironmentVariable`]
    /// naming [`SERVER_URL_ENV`](Self::SERVER_URL_ENV) or
    /// [`APPLICATION_ENV`](Self::APPLICATION_ENV), even though no environment variable is
    /// read. A profile list with no non-blank entry returns
    /// [`Error::InvalidBootstrapConfiguration`]; unlike [`from_env`](Self::from_env), there
    /// is no fallback to `default`.
    pub fn new<A, S, I, P>(server_url: A, application: S, profiles: I) -> Result<Self>
    where
        A: Into<String>,
        S: Into<String>,
        I: IntoIterator<Item = P>,
        P: Into<String>,
    {
        Self {
            server_url: server_url.into().trim().to_string(),
            application: application.into().trim().to_string(),
            profiles: profiles
                .into_iter()
                .map(Into::into)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .collect(),
            label: None,
            username: None,
            password: None,
            bearer_token: None,
            accept_invalid_tls: false,
            timeout: None,
            transport: Transport::Http,
            #[cfg(feature = "grpc")]
            grpc_contract: None,
        }
        .validate()
    }

    /// Builds a bootstrap configuration from environment variables.
    ///
    /// Values are trimmed, and a variable that is empty or only whitespace counts as unset.
    ///
    /// Required:
    /// - `SPRING_CONFIG_SERVER_URL`: the config server base URL, or the gRPC endpoint when
    ///   the transport is `grpc`
    /// - `SPRING_APPLICATION_NAME`
    ///
    /// Optional:
    /// - `SPRING_PROFILES_ACTIVE`: comma-separated profiles; defaults to `default`
    /// - `SPRING_CONFIG_LABEL`: a branch, tag or commit; without it the server uses its
    ///   default label
    /// - `SPRING_CONFIG_USERNAME` and `SPRING_CONFIG_PASSWORD`: Basic authentication, used
    ///   only when the user name is set; a missing password is sent as empty
    /// - `SPRING_CONFIG_BEARER_TOKEN`
    /// - `SPRING_CONFIG_INSECURE_TLS`: `true`, `false`, `yes`, `no`, `1` or `0`; defaults to
    ///   `false`. When true, TLS certificate and host name checks are turned off
    /// - `SPRING_CONFIG_TIMEOUT_SECS`: the request timeout in whole seconds; see
    ///   [`timeout`](Self::timeout) for what happens when it is unset
    /// - `SPRING_CONFIG_TRANSPORT`: `http` (default) or `grpc`; `grpc` needs the `grpc`
    ///   cargo feature and a contract set with `grpc_contract` before a client is built
    ///
    /// The boolean and transport values are case-insensitive. The URL is not checked until
    /// [`build_client`](Self::build_client).
    ///
    /// # Errors
    ///
    /// - [`Error::MissingEnvironmentVariable`] when a required variable is unset or empty.
    /// - [`Error::InvalidEnvironmentVariable`] when `SPRING_CONFIG_INSECURE_TLS`,
    ///   `SPRING_CONFIG_TIMEOUT_SECS` or `SPRING_CONFIG_TRANSPORT` cannot be parsed,
    ///   including `grpc` when the `grpc` feature is off.
    /// - [`Error::InvalidBootstrapConfiguration`] when the bearer token is set together with
    ///   a user name or password.
    pub fn from_env() -> Result<Self> {
        let server_url = required_env(Self::SERVER_URL_ENV)?;
        let application = required_env(Self::APPLICATION_ENV)?;
        let profiles = optional_env(Self::PROFILES_ENV)
            .map(split_profiles)
            .filter(|profiles| !profiles.is_empty())
            .unwrap_or_else(|| vec!["default".to_string()]);
        let label = optional_env(Self::LABEL_ENV);
        let username = optional_env(Self::USERNAME_ENV);
        let password = optional_env(Self::PASSWORD_ENV);
        let bearer_token = optional_env(Self::BEARER_TOKEN_ENV);
        let accept_invalid_tls = optional_env(Self::INSECURE_TLS_ENV)
            .map(parse_env_bool)
            .transpose()?
            .unwrap_or(false);
        let timeout = optional_env(Self::TIMEOUT_SECONDS_ENV)
            .map(parse_timeout_seconds)
            .transpose()?;
        let transport = optional_env(Self::TRANSPORT_ENV)
            .map(parse_transport)
            .transpose()?
            .unwrap_or_default();

        Self {
            server_url,
            application,
            profiles,
            label,
            username,
            password,
            bearer_token,
            accept_invalid_tls,
            timeout,
            transport,
            #[cfg(feature = "grpc")]
            grpc_contract: None,
        }
        .validate()
    }

    /// Sets the label to fetch, such as a branch, tag or commit.
    ///
    /// Whitespace is trimmed, and a blank value clears the label, so the server uses its
    /// default label. The label goes into [`environment_request`](Self::environment_request)
    /// and also becomes the default label of the client from
    /// [`build_client`](Self::build_client), which other requests made with that client use
    /// when they set no label of their own.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        let label = label.into().trim().to_string();
        self.label = if label.is_empty() { None } else { Some(label) };
        self
    }

    /// Sets Basic authentication and clears any bearer token.
    ///
    /// Sent as the `Authorization` header over HTTP and as `authorization` metadata over
    /// gRPC.
    pub fn basic_auth(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.username = Some(username.into());
        self.password = Some(password.into());
        self.bearer_token = None;
        self
    }

    /// Sets Bearer token authentication and clears any Basic credentials.
    ///
    /// Sent the same way as [`basic_auth`](Self::basic_auth).
    pub fn bearer_auth(mut self, token: impl Into<String>) -> Self {
        self.bearer_token = Some(token.into());
        self.username = None;
        self.password = None;
        self
    }

    /// Turns off TLS certificate and host name checks when `enabled` is true, on both
    /// transports.
    ///
    /// The client trusts only the Mozilla root certificates bundled with the crate, not the
    /// operating system's store, so a server with a self-signed or private-CA certificate
    /// fails the TLS handshake unless this is on. Use it only in development or tests.
    pub fn danger_accept_invalid_tls(mut self, enabled: bool) -> Self {
        self.accept_invalid_tls = enabled;
        self
    }

    /// Sets the request timeout.
    ///
    /// Over HTTP it limits each whole request, and there is no limit by default. Over gRPC
    /// it is the deadline of each call, and defaults to 30 seconds when unset.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Selects the transport used to reach the config server.
    ///
    /// Without this call the transport is [`Transport::Http`], or for
    /// [`from_env`](Self::from_env) the value of `SPRING_CONFIG_TRANSPORT`. With
    /// `Transport::Grpc` the server URL is the gRPC endpoint: `http://` for plaintext or
    /// `https://` for TLS, such as `http://config-server:9090`, with no path, and a
    /// contract must be set with `grpc_contract`.
    pub fn transport(mut self, transport: Transport) -> Self {
        self.transport = transport;
        self
    }

    /// Sets the contract used when the transport is gRPC, whether that comes from
    /// `SPRING_CONFIG_TRANSPORT=grpc` or from [`transport`](Self::transport). It is ignored
    /// over HTTP, so a service can always set it and let the environment pick the
    /// transport. Needs the `grpc` cargo feature.
    ///
    /// Two configurations compare equal only if they hold the same contract instance;
    /// clones share it.
    #[cfg(feature = "grpc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "grpc")))]
    pub fn grpc_contract(mut self, contract: impl crate::grpc::GrpcContract) -> Self {
        self.grpc_contract = Some(crate::grpc::ContractHandle::new(contract));
        self
    }

    /// Returns the config server base URL, or the gRPC endpoint when the transport is gRPC.
    pub fn server_url(&self) -> &str {
        &self.server_url
    }

    /// Returns the Spring application name.
    pub fn application(&self) -> &str {
        &self.application
    }

    /// Returns the active profiles.
    pub fn profiles(&self) -> &[String] {
        &self.profiles
    }

    /// Returns the configured label, when set.
    pub fn label_ref(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// Builds a [`SpringConfigClient`] from the bootstrap settings.
    ///
    /// The label, when set, becomes the client's default label. Nothing is sent to the
    /// server until the first fetch.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidBaseUrl`] when the server URL does not parse and
    /// [`Error::InvalidBaseUrlShape`] when it has a query string or fragment. With the gRPC
    /// transport, a missing contract returns `Error::MissingGrpcContract` (see
    /// `grpc_contract`), a URL that is not `http://` or `https://`, or that has a path or
    /// credentials, returns `Error::InvalidGrpcEndpoint`, and a bearer token that cannot be
    /// sent as metadata returns [`Error::InvalidHeaderValue`].
    pub fn build_client(&self) -> Result<SpringConfigClient> {
        let mut builder = SpringConfigClient::builder(&self.server_url)?.transport(self.transport);

        #[cfg(feature = "grpc")]
        if let Some(contract) = &self.grpc_contract {
            builder = builder.grpc_contract_handle(contract.clone());
        }

        if self.accept_invalid_tls {
            builder = builder.danger_accept_invalid_tls(true);
        }

        if let Some(label) = &self.label {
            builder = builder.default_label(label);
        }

        if let Some(timeout) = self.timeout {
            builder = builder.timeout(timeout);
        }

        if let Some(token) = &self.bearer_token {
            builder = builder.bearer_auth(token);
        } else if let Some(username) = &self.username {
            builder = builder.basic_auth(username, self.password.clone().unwrap_or_default());
        }

        builder.build()
    }

    /// Builds an [`EnvironmentRequest`] with the application, profiles and label.
    ///
    /// It does not fail for a `BootstrapConfig` that was created successfully, because
    /// those values were already checked.
    pub fn environment_request(&self) -> Result<EnvironmentRequest> {
        let mut request = EnvironmentRequest::new(&self.application, self.profiles.clone())?;
        if let Some(label) = &self.label {
            request = request.label(label.clone());
        }
        Ok(request)
    }

    /// Builds a client and fetches the raw [`Environment`], with its property sources
    /// unmerged.
    ///
    /// This is [`build_client`](Self::build_client) and
    /// [`environment_request`](Self::environment_request) followed by
    /// [`SpringConfigClient::fetch_environment`], so every call builds a new client. The
    /// server is not asked to resolve `${...}` placeholders, and this crate does not
    /// resolve them either.
    ///
    /// # Errors
    ///
    /// Returns the errors of `build_client`. Over HTTP, a failed request returns
    /// [`Error::Transport`] or [`Error::HttpStatus`], and a body that is not an
    /// `Environment` in JSON returns [`Error::Utf8`] or [`Error::Json`]. Over gRPC, a failed
    /// call returns `Error::GrpcStatus`; an unreachable server shows up there with code
    /// `Unavailable`.
    pub async fn load_environment(&self) -> Result<Environment> {
        let client = self.build_client()?;
        let request = self.environment_request()?;
        client.fetch_environment(&request).await
    }

    /// Fetches the configuration and deserializes it into `T`.
    ///
    /// This is [`load_environment`](Self::load_environment) followed by
    /// [`Environment::deserialize`], which merges the property sources and turns strings
    /// such as `"8080"` or `"true"` into numbers and booleans before binding. Placeholders
    /// are not resolved.
    ///
    /// # Errors
    ///
    /// Returns the errors of `load_environment`, and [`Error::Bind`] when the values do not
    /// fit `T`. That includes a `String` field whose value was turned into a number or
    /// boolean.
    pub async fn load_typed<T>(&self) -> Result<T>
    where
        T: DeserializeOwned,
    {
        let client = self.build_client()?;
        let request = self.environment_request()?;
        client.fetch_typed(&request).await
    }

    fn validate(mut self) -> Result<Self> {
        self.server_url = self.server_url.trim().to_string();
        self.application = self.application.trim().to_string();
        self.profiles = self
            .profiles
            .into_iter()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect();
        self.label = self
            .label
            .as_ref()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        if self.server_url.is_empty() {
            return Err(Error::MissingEnvironmentVariable {
                name: Self::SERVER_URL_ENV,
            });
        }

        if self.application.is_empty() {
            return Err(Error::MissingEnvironmentVariable {
                name: Self::APPLICATION_ENV,
            });
        }

        if self.profiles.is_empty() {
            return Err(Error::InvalidBootstrapConfiguration(
                "at least one profile must be provided".to_string(),
            ));
        }

        if self.bearer_token.is_some() && (self.username.is_some() || self.password.is_some()) {
            return Err(Error::InvalidBootstrapConfiguration(
                "basic authentication and bearer authentication are mutually exclusive".to_string(),
            ));
        }

        Ok(self)
    }
}

fn required_env(name: &'static str) -> Result<String> {
    optional_env(name).ok_or(Error::MissingEnvironmentVariable { name })
}

fn optional_env(name: &'static str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn split_profiles(value: String) -> Vec<String> {
    value
        .split(',')
        .map(|profile| profile.trim().to_string())
        .filter(|profile| !profile.is_empty())
        .collect()
}

fn parse_timeout_seconds(value: String) -> Result<Duration> {
    let seconds = value
        .parse::<u64>()
        .map_err(|_| Error::InvalidEnvironmentVariable {
            name: BootstrapConfig::TIMEOUT_SECONDS_ENV,
            reason: "expected an unsigned integer",
            value: value.clone(),
        })?;

    Ok(Duration::from_secs(seconds))
}

fn parse_transport(value: String) -> Result<Transport> {
    match value.trim().to_ascii_lowercase().as_str() {
        "http" => Ok(Transport::Http),
        #[cfg(feature = "grpc")]
        "grpc" => Ok(Transport::Grpc),
        #[cfg(not(feature = "grpc"))]
        "grpc" => Err(Error::InvalidEnvironmentVariable {
            name: BootstrapConfig::TRANSPORT_ENV,
            reason: "the grpc transport needs the `grpc` cargo feature of scconfig-rs",
            value,
        }),
        _ => Err(Error::InvalidEnvironmentVariable {
            name: BootstrapConfig::TRANSPORT_ENV,
            reason: "expected http or grpc",
            value,
        }),
    }
}

fn parse_env_bool(value: String) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Ok(true),
        "0" | "false" | "no" => Ok(false),
        _ => Err(Error::InvalidEnvironmentVariable {
            name: BootstrapConfig::INSECURE_TLS_ENV,
            reason: "expected true, false, yes, no, 1, or 0",
            value,
        }),
    }
}
