use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{
    Error, Result, ScalarCoercion,
    binding::{coerce_json_value, deserialize_json_value, nested_value_from_string_map},
    properties,
};

/// The kind of content in a [`ConfigDocument`] or [`ConfigResource`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentFormat {
    /// JSON content (`.json`).
    Json,
    /// YAML content (`.yaml` or `.yml`).
    Yaml,
    /// TOML content (`.toml`).
    Toml,
    /// Java properties content (`.properties` or `.props`).
    Properties,
    /// Text that was not recognized as one of the formats above.
    Text,
    /// Bytes that are not valid UTF-8.
    Binary,
}

impl DocumentFormat {
    /// Returns a short name for messages, such as `"JSON"` or `"Java properties"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Yaml => "YAML",
            Self::Toml => "TOML",
            Self::Properties => "Java properties",
            Self::Text => "text",
            Self::Binary => "binary",
        }
    }

    pub(crate) fn from_path(path: &str) -> Option<Self> {
        let (_, extension) = path.rsplit_once('.')?;
        match extension.to_ascii_lowercase().as_str() {
            "json" => Some(Self::Json),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "properties" | "props" => Some(Self::Properties),
            _ => None,
        }
    }

    pub(crate) fn from_content_type(content_type: &str) -> Option<Self> {
        let content_type = content_type.to_ascii_lowercase();
        if content_type.contains("json") {
            Some(Self::Json)
        } else if content_type.contains("yaml") || content_type.contains("yml") {
            Some(Self::Yaml)
        } else if content_type.contains("toml") {
            Some(Self::Toml)
        } else if content_type.contains("properties") {
            Some(Self::Properties)
        } else if content_type.contains("octet-stream") {
            Some(Self::Binary)
        } else if content_type.starts_with("text/") {
            Some(Self::Text)
        } else {
            None
        }
    }
}

/// A parsed configuration file or rendered environment.
///
/// JSON, YAML and TOML are held as a `serde_json::Value`, Java properties as flat
/// key-value pairs, and anything else as text or bytes.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigDocument {
    /// Parsed JSON.
    Json(Value),
    /// Parsed YAML, held as a JSON value.
    Yaml(Value),
    /// Parsed TOML, held as a JSON value. Dates and times do not become strings: each
    /// becomes an object with a single `$__toml_private_datetime` string field.
    Toml(Value),
    /// Parsed Java properties.
    Properties(PropertiesDocument),
    /// UTF-8 text with no built-in structure.
    Text(String),
    /// Bytes that are not valid UTF-8.
    Binary(Vec<u8>),
}

impl ConfigDocument {
    /// Returns the document format.
    pub fn format(&self) -> DocumentFormat {
        match self {
            Self::Json(_) => DocumentFormat::Json,
            Self::Yaml(_) => DocumentFormat::Yaml,
            Self::Toml(_) => DocumentFormat::Toml,
            Self::Properties(_) => DocumentFormat::Properties,
            Self::Text(_) => DocumentFormat::Text,
            Self::Binary(_) => DocumentFormat::Binary,
        }
    }

    /// Converts the document into a nested JSON value and keeps strings as strings.
    ///
    /// Same as [`to_value_with_coercion`](Self::to_value_with_coercion) with
    /// [`ScalarCoercion::None`].
    pub fn to_value(&self) -> Result<Value> {
        self.to_value_with_coercion(ScalarCoercion::None)
    }

    /// Converts the document into a nested JSON value, applying `coercion` to strings.
    ///
    /// Java properties are nested at `.` and `[n]` (see
    /// [`PropertiesDocument::to_value_with_coercion`]); JSON, YAML and TOML keep the
    /// structure they were parsed with. Returns [`Error::UnsupportedBindingFormat`] for
    /// `Text` and `Binary` documents.
    pub fn to_value_with_coercion(&self, coercion: ScalarCoercion) -> Result<Value> {
        match self {
            Self::Json(value) | Self::Yaml(value) | Self::Toml(value) => {
                Ok(coerce_json_value(value.clone(), coercion))
            }
            Self::Properties(document) => Ok(document.to_value_with_coercion(coercion)),
            Self::Text(_) => Err(Error::UnsupportedBindingFormat { format: "text" }),
            Self::Binary(_) => Err(Error::UnsupportedBindingFormat { format: "binary" }),
        }
    }

    /// Deserializes the document into `T` with [`ScalarCoercion::Smart`].
    ///
    /// Returns [`Error::UnsupportedBindingFormat`] for `Text` and `Binary` documents, and
    /// [`Error::Bind`] if the values do not fit `T`.
    pub fn deserialize<T>(&self) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.deserialize_with_coercion(ScalarCoercion::Smart)
    }

    /// Deserializes the document into `T`, applying `coercion` to strings first.
    ///
    /// Fails like [`deserialize`](Self::deserialize).
    pub fn deserialize_with_coercion<T>(&self, coercion: ScalarCoercion) -> Result<T>
    where
        T: DeserializeOwned,
    {
        deserialize_json_value(
            self.to_value_with_coercion(coercion)?,
            format!("{} document", self.format().as_str()),
        )
    }

    /// Deserializes the document into `T` with [`ScalarCoercion::None`], so strings stay
    /// strings.
    ///
    /// Fails like [`deserialize`](Self::deserialize).
    pub fn deserialize_strict<T>(&self) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.deserialize_with_coercion(ScalarCoercion::None)
    }

    pub(crate) fn from_text(origin: &str, format: DocumentFormat, text: String) -> Result<Self> {
        match format {
            DocumentFormat::Json => serde_json::from_str::<Value>(&text)
                .map(Self::Json)
                .map_err(|source| Error::Json {
                    url: origin.to_string(),
                    source,
                }),
            DocumentFormat::Yaml => serde_yaml::from_str::<Value>(&text)
                .map(Self::Yaml)
                .map_err(|source| Error::Yaml {
                    url: origin.to_string(),
                    source,
                }),
            DocumentFormat::Toml => {
                let value = toml::from_str::<toml::Value>(&text).map_err(|source| Error::Toml {
                    url: origin.to_string(),
                    source,
                })?;

                Ok(Self::Toml(
                    serde_json::to_value(value).expect("serializing TOML value should succeed"),
                ))
            }
            DocumentFormat::Properties => {
                Ok(Self::Properties(PropertiesDocument::parse(origin, &text)?))
            }
            DocumentFormat::Text => Ok(Self::Text(text)),
            DocumentFormat::Binary => Ok(Self::Binary(text.into_bytes())),
        }
    }
}

/// A parsed Java properties document: flat string keys and values, sorted by key.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertiesDocument {
    entries: BTreeMap<String, String>,
}

impl PropertiesDocument {
    /// Parses Java properties text. `origin` names the source in error messages.
    ///
    /// Handles `#` and `!` comments, the `=`, `:` and whitespace separators, `\` line
    /// continuations, and escapes such as `\t` and `\uXXXX`. When a key appears twice,
    /// the last value wins. Returns [`Error::Properties`] for a malformed `\u` escape or one
    /// that names a UTF-16 surrogate, so surrogate pairs such as `\uD83D\uDE00`, which
    /// Java accepts, are rejected.
    pub fn parse(origin: &str, text: &str) -> Result<Self> {
        Ok(Self {
            entries: properties::parse(text, origin)?,
        })
    }

    /// Returns the entries, sorted by key.
    pub fn entries(&self) -> &BTreeMap<String, String> {
        &self.entries
    }

    /// Consumes the document and returns the entries.
    pub fn into_entries(self) -> BTreeMap<String, String> {
        self.entries
    }

    /// Nests the entries into a JSON value; every value stays a string.
    ///
    /// Same as [`to_value_with_coercion`](Self::to_value_with_coercion) with
    /// [`ScalarCoercion::None`].
    pub fn to_value(&self) -> Value {
        self.to_value_with_coercion(ScalarCoercion::None)
    }

    /// Nests the entries into a JSON value, applying `coercion` to the string values.
    ///
    /// Keys are split at `.` and `[n]`, the same way as
    /// [`Environment::to_value_with_coercion`](crate::Environment::to_value_with_coercion).
    pub fn to_value_with_coercion(&self, coercion: ScalarCoercion) -> Value {
        nested_value_from_string_map(
            self.entries
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
            coercion,
        )
    }

    /// Deserializes the entries into `T` with [`ScalarCoercion::Smart`].
    ///
    /// Returns [`Error::Bind`] if the values do not fit `T`.
    pub fn deserialize<T>(&self) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.deserialize_with_coercion(ScalarCoercion::Smart)
    }

    /// Deserializes the entries into `T`, applying `coercion` to the values first.
    ///
    /// Returns [`Error::Bind`] if the values do not fit `T`.
    pub fn deserialize_with_coercion<T>(&self, coercion: ScalarCoercion) -> Result<T>
    where
        T: DeserializeOwned,
    {
        deserialize_json_value(self.to_value_with_coercion(coercion), "properties document")
    }

    /// Deserializes the entries into `T` with [`ScalarCoercion::None`], so every value
    /// stays a string.
    ///
    /// Returns [`Error::Bind`] if the values do not fit `T`.
    pub fn deserialize_strict<T>(&self) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.deserialize_with_coercion(ScalarCoercion::None)
    }
}

/// A file fetched with [`fetch_resource`]: the raw bytes, the requested path and the
/// content type the server reported.
///
/// Over HTTP it comes from `GET /{application}/{profile}/{label}/{path}`, or from
/// `GET /{application}/{profile}/{path}?useDefaultLabel=true` when there is no label; over
/// gRPC from the contract's `fetch_file`.
///
/// [`fetch_resource`]: crate::SpringConfigClient::fetch_resource
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigResource {
    path: String,
    url: String,
    content_type: Option<String>,
    bytes: Vec<u8>,
}

impl ConfigResource {
    pub(crate) fn new(
        path: String,
        url: String,
        content_type: Option<String>,
        bytes: Vec<u8>,
    ) -> Self {
        Self {
            path,
            url,
            content_type,
            bytes,
        }
    }

    /// Returns the file path from the request.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns where the file was requested from, for logs and error messages.
    ///
    /// Over HTTP this is the request URL, including `?useDefaultLabel=true` when neither a
    /// request label nor a default label was set; it is not updated after redirects. Over
    /// gRPC it is a description of the call: endpoint, the contract's service and method,
    /// then the selector and path, such as
    /// `http://config:9090/example.config.v1.ConfigStore/ReadFile app/dev/main/server.conf`.
    /// That is not a URL you can open.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Returns the content type the server reported, if any.
    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    /// Returns the content as raw bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes the resource and returns the content as raw bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Returns the content as a UTF-8 string, or [`Error::Utf8`] if it is not valid UTF-8.
    pub fn text(&self) -> Result<String> {
        String::from_utf8(self.bytes.clone()).map_err(|source| Error::Utf8 {
            url: self.url.clone(),
            source,
        })
    }

    /// Guesses the format of the content.
    ///
    /// The path extension decides first: `.json`, `.yaml`, `.yml`, `.toml`, `.properties`,
    /// or `.props`, in any case. Next the content type: one that mentions JSON, YAML,
    /// TOML, or properties picks that format, and `text/*` gives `Text`. Otherwise the
    /// result is `Text` if the bytes are valid UTF-8 and `Binary` if they are not.
    pub fn format(&self) -> DocumentFormat {
        detect_format(&self.path, self.content_type(), &self.bytes)
    }

    /// Parses the content in the format that [`format`](Self::format) reports.
    ///
    /// `Binary` content is returned as is. Any other format must be valid UTF-8
    /// ([`Error::Utf8`]) and valid for that format ([`Error::Json`], [`Error::Yaml`],
    /// [`Error::Toml`], or [`Error::Properties`]). YAML with more than one document
    /// (separated by `---`) is not supported and returns [`Error::Yaml`].
    pub fn parse(&self) -> Result<ConfigDocument> {
        let format = self.format();
        match format {
            DocumentFormat::Binary => Ok(ConfigDocument::Binary(self.bytes.clone())),
            other => ConfigDocument::from_text(&self.url, other, self.text()?),
        }
    }

    /// Parses the content and deserializes it into `T` with [`ScalarCoercion::Smart`].
    ///
    /// Fails with any error from [`parse`](Self::parse), with
    /// [`Error::UnsupportedBindingFormat`] for text and binary files, and with
    /// [`Error::Bind`] if the values do not fit `T`.
    pub fn deserialize<T>(&self) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.parse()?.deserialize()
    }
}

fn detect_format(path: &str, content_type: Option<&str>, bytes: &[u8]) -> DocumentFormat {
    if let Some(format) = DocumentFormat::from_path(path) {
        return format;
    }

    if let Some(content_type) = content_type {
        if let Some(format) = DocumentFormat::from_content_type(content_type) {
            if format != DocumentFormat::Binary || String::from_utf8(bytes.to_vec()).is_err() {
                return format;
            }
        }
    }

    if String::from_utf8(bytes.to_vec()).is_ok() {
        DocumentFormat::Text
    } else {
        DocumentFormat::Binary
    }
}
