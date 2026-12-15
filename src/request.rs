use crate::{Error, Result};

/// Output format for [`fetch_environment_as_text`] and [`fetch_environment_document`].
///
/// Over HTTP the variant picks the file suffix in Spring's alternative-format URL, such
/// as `/{application}-{profile}.yml`. Over gRPC the contract receives it from
/// `RenderedEnvironmentCall::format`, where `Yml` and `Yaml` both mean YAML.
///
/// [`fetch_environment_as_text`]: crate::SpringConfigClient::fetch_environment_as_text
/// [`fetch_environment_document`]: crate::SpringConfigClient::fetch_environment_document
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentFormat {
    /// YAML. Over HTTP the file suffix is `.yml`.
    Yml,
    /// YAML. Over HTTP the file suffix is `.yaml`.
    Yaml,
    /// Java properties. Over HTTP the file suffix is `.properties`.
    Properties,
}

impl EnvironmentFormat {
    pub(crate) fn suffix(self) -> &'static str {
        match self {
            Self::Yml => ".yml",
            Self::Yaml => ".yaml",
            Self::Properties => ".properties",
        }
    }
}

/// Selects the environment to fetch: an application, its profiles and an optional label.
///
/// [`fetch_environment`] and [`fetch_typed`] take it on its own;
/// [`fetch_environment_as_text`] and [`fetch_environment_document`] take it with an
/// [`EnvironmentFormat`].
///
/// [`fetch_environment`]: crate::SpringConfigClient::fetch_environment
/// [`fetch_typed`]: crate::SpringConfigClient::fetch_typed
/// [`fetch_environment_as_text`]: crate::SpringConfigClient::fetch_environment_as_text
/// [`fetch_environment_document`]: crate::SpringConfigClient::fetch_environment_document
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentRequest {
    application: String,
    profiles: Vec<String>,
    label: Option<String>,
    resolve_placeholders: Option<bool>,
}

impl EnvironmentRequest {
    /// Creates a request for `application` with the given profiles.
    ///
    /// The name and profiles are trimmed, and blank profiles are dropped. Returns
    /// [`Error::EmptyApplication`] if the name is blank, or [`Error::EmptyProfiles`] if no
    /// profile is left.
    pub fn new<A, I, P>(application: A, profiles: I) -> Result<Self>
    where
        A: Into<String>,
        I: IntoIterator<Item = P>,
        P: Into<String>,
    {
        let application = sanitize_required(application.into(), Error::EmptyApplication)?;
        let profiles = sanitize_profiles(profiles)?;

        Ok(Self {
            application,
            profiles,
            label: None,
            resolve_placeholders: None,
        })
    }

    /// Sets the label (a branch, tag or commit) for this request.
    ///
    /// It takes precedence over the client's
    /// [`default_label`](crate::SpringConfigClientBuilder::default_label); a blank value
    /// clears this request's label, so the default label applies again. Over HTTP a `/` is
    /// sent as `(_)`, as Spring expects, and over gRPC a `(_)` is sent as `/`, so
    /// `release/1.0` and `release(_)1.0` name the same label on both.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        let label = label.into().trim().to_string();
        self.label = if label.is_empty() { None } else { Some(label) };
        self
    }

    /// Sets whether the server resolves `${...}` placeholders in rendered YAML and
    /// properties.
    ///
    /// Only [`fetch_environment_as_text`] and [`fetch_environment_document`] use it.
    /// [`fetch_environment`] and [`fetch_typed`] never ask for resolution, and Spring's
    /// JSON endpoint does not resolve either.
    ///
    /// Over HTTP this sends `resolvePlaceholders=true` or `false`. If it is never called,
    /// no parameter is sent and the server default applies (Spring resolves by default).
    /// Over gRPC the contract receives the choice from
    /// `RenderedEnvironmentCall::resolve_placeholders`, as `None` if this is never called.
    ///
    /// [`fetch_environment`]: crate::SpringConfigClient::fetch_environment
    /// [`fetch_typed`]: crate::SpringConfigClient::fetch_typed
    /// [`fetch_environment_as_text`]: crate::SpringConfigClient::fetch_environment_as_text
    /// [`fetch_environment_document`]: crate::SpringConfigClient::fetch_environment_document
    pub fn resolve_placeholders(mut self, enabled: bool) -> Self {
        self.resolve_placeholders = Some(enabled);
        self
    }

    /// Returns the application name.
    pub fn application(&self) -> &str {
        &self.application
    }

    /// Returns the active profiles in request order.
    pub fn profiles(&self) -> &[String] {
        &self.profiles
    }

    /// Returns the label set on this request, if any. The client's default label is not
    /// included.
    pub fn label_ref(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// Returns `true` only if [`resolve_placeholders(true)`](Self::resolve_placeholders)
    /// was called.
    ///
    /// `false` also covers the case where it was never called. Then the HTTP client sends
    /// no parameter and the server decides (Spring resolves by default); over gRPC the
    /// contract gets `None` from `RenderedEnvironmentCall::resolve_placeholders` and
    /// decides itself.
    pub fn resolve_placeholders_enabled(&self) -> bool {
        self.resolve_placeholders.unwrap_or(false)
    }

    /// Returns the caller's placeholder choice, or `None` if `resolve_placeholders` was
    /// never called. HTTP then sends no parameter; a gRPC contract receives the `None`.
    pub(crate) fn resolve_placeholders_choice(&self) -> Option<bool> {
        self.resolve_placeholders
    }

    pub(crate) fn joined_profiles(&self) -> String {
        self.profiles.join(",")
    }
}

/// Selects a file to fetch: an application, its profiles, an optional label and a path.
///
/// [`fetch_resource`], [`fetch_resource_document`] and [`fetch_resource_typed`] take it.
/// Over HTTP the file comes from `GET /{application}/{profile}/{label}/{path}`, or from
/// `GET /{application}/{profile}/{path}?useDefaultLabel=true` when there is no label; over
/// gRPC from the contract's `fetch_file`.
///
/// [`fetch_resource`]: crate::SpringConfigClient::fetch_resource
/// [`fetch_resource_document`]: crate::SpringConfigClient::fetch_resource_document
/// [`fetch_resource_typed`]: crate::SpringConfigClient::fetch_resource_typed
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceRequest {
    application: String,
    profiles: Vec<String>,
    label: Option<String>,
    path: String,
}

impl ResourceRequest {
    /// Creates a request for the file at `path`.
    ///
    /// The name and profiles are trimmed, and blank profiles are dropped. In `path`,
    /// backslashes become `/`, slashes at either end are removed, and then surrounding
    /// whitespace is trimmed. Returns [`Error::EmptyApplication`], [`Error::EmptyProfiles`],
    /// or [`Error::EmptyResourcePath`] if the name, every profile, or the path is blank.
    pub fn new<A, I, P, R>(application: A, profiles: I, path: R) -> Result<Self>
    where
        A: Into<String>,
        I: IntoIterator<Item = P>,
        P: Into<String>,
        R: Into<String>,
    {
        let application = sanitize_required(application.into(), Error::EmptyApplication)?;
        let profiles = sanitize_profiles(profiles)?;
        let path = sanitize_required(
            normalize_resource_path(path.into()),
            Error::EmptyResourcePath,
        )?;

        Ok(Self {
            application,
            profiles,
            label: None,
            path,
        })
    }

    /// Sets the label (a branch, tag or commit) for this request.
    ///
    /// It takes precedence over the client's
    /// [`default_label`](crate::SpringConfigClientBuilder::default_label); a blank value
    /// clears this request's label, so the default label applies again. Over HTTP a `/` is
    /// sent as `(_)`, as Spring expects, and over gRPC a `(_)` is sent as `/`. When neither
    /// this label nor a default label is set, the HTTP request adds `?useDefaultLabel=true`.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        let label = label.into().trim().to_string();
        self.label = if label.is_empty() { None } else { Some(label) };
        self
    }

    /// Returns the application name.
    pub fn application(&self) -> &str {
        &self.application
    }

    /// Returns the active profiles in request order.
    pub fn profiles(&self) -> &[String] {
        &self.profiles
    }

    /// Returns the label set on this request, if any. The client's default label is not
    /// included.
    pub fn label_ref(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// Returns the file path, normalized as described in [`new`](Self::new).
    pub fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn joined_profiles(&self) -> String {
        self.profiles.join(",")
    }

    pub(crate) fn path_segments(&self) -> Vec<String> {
        self.path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    }
}

fn sanitize_profiles<I, P>(profiles: I) -> Result<Vec<String>>
where
    I: IntoIterator<Item = P>,
    P: Into<String>,
{
    let sanitized: Vec<String> = profiles
        .into_iter()
        .map(Into::into)
        .map(|profile| profile.trim().to_string())
        .filter(|profile| !profile.is_empty())
        .collect();

    if sanitized.is_empty() {
        Err(Error::EmptyProfiles)
    } else {
        Ok(sanitized)
    }
}

fn sanitize_required(value: String, error: Error) -> Result<String> {
    let value = value.trim().to_string();
    if value.is_empty() {
        Err(error)
    } else {
        Ok(value)
    }
}

fn normalize_resource_path(path: String) -> String {
    path.replace('\\', "/").trim_matches('/').to_string()
}
