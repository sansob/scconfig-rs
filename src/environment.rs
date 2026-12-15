use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Result, ScalarCoercion,
    binding::{coerce_json_value, deserialize_json_value, nested_value_from_flat_map},
};

/// The configuration for one application, profile set and label, as ordered property
/// sources.
///
/// Over HTTP this is Spring's JSON from `GET /{application}/{profile}[/{label}]`. Over gRPC
/// the contract builds it from its reply, normally with `EnvironmentCall::environment`,
/// which fills `name`, `profiles` and `label` from the request the way Spring echoes them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Environment {
    /// Application name as the server reports it. Over gRPC, when the contract builds the
    /// result with `EnvironmentCall::environment`, it is the application from the request.
    pub name: String,
    /// Profiles as the server reports them. With `EnvironmentCall::environment` over gRPC,
    /// the requested profiles as one comma-joined entry, such as `["dev,aws"]`, as in
    /// Spring's JSON.
    #[serde(default)]
    pub profiles: Vec<String>,
    /// Label (a branch, tag or commit) as the server reports it. With
    /// `EnvironmentCall::environment` over gRPC, the request's label or else the client's
    /// default label, and `None` when neither is set.
    #[serde(default)]
    pub label: Option<String>,
    /// Backend version, such as a git commit id, when the server sends one. With
    /// `EnvironmentCall::environment` over gRPC, an empty version becomes `None`.
    #[serde(default)]
    pub version: Option<String>,
    /// Backend state, when the server sends one. With `EnvironmentCall::environment` over
    /// gRPC it is always `Some`, and an empty string when the server sets no state.
    #[serde(default)]
    pub state: Option<String>,
    /// Ordered property sources. Earlier entries have higher precedence.
    #[serde(rename = "propertySources", default)]
    pub property_sources: Vec<PropertySource>,
}

impl Environment {
    /// Merges the property sources into one flat map.
    ///
    /// When a key appears in more than one source, the earliest source wins, because the
    /// server lists the highest-precedence source first. Keys are compared exactly as
    /// written; Spring's relaxed binding is not applied.
    pub fn effective_properties(&self) -> BTreeMap<String, Value> {
        let mut merged = BTreeMap::new();

        for source in self.property_sources.iter().rev() {
            for (key, value) in &source.source {
                merged.insert(key.clone(), value.clone());
            }
        }

        merged
    }

    /// Merges the property sources into a nested JSON value and keeps strings as strings.
    ///
    /// Same as [`to_value_with_coercion`](Self::to_value_with_coercion) with
    /// [`ScalarCoercion::None`].
    pub fn to_value(&self) -> Value {
        self.to_value_with_coercion(ScalarCoercion::None)
    }

    /// Merges the property sources into a nested JSON value, applying `coercion` to strings.
    ///
    /// Keys are split at `.` and `[n]`: `server.port` becomes `{"server": {"port": ...}}`,
    /// and `hosts[1]` becomes the second element of a `hosts` array, with `null` filling
    /// any gap. When keys clash, such as `a` and `a.b`, the key that sorts later wins, so
    /// the value of `a` is dropped.
    pub fn to_value_with_coercion(&self, coercion: ScalarCoercion) -> Value {
        nested_value_from_flat_map(self.effective_properties(), coercion)
    }

    /// Deserializes the merged configuration into `T` with [`ScalarCoercion::Smart`].
    ///
    /// Returns [`Error::Bind`](crate::Error::Bind) if the values do not fit `T`.
    pub fn deserialize<T>(&self) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.deserialize_with_coercion(ScalarCoercion::Smart)
    }

    /// Deserializes the merged configuration into `T`, applying `coercion` to strings first.
    ///
    /// Returns [`Error::Bind`](crate::Error::Bind) if the values do not fit `T`.
    pub fn deserialize_with_coercion<T>(&self, coercion: ScalarCoercion) -> Result<T>
    where
        T: DeserializeOwned,
    {
        deserialize_json_value(
            coerce_json_value(self.to_value_with_coercion(ScalarCoercion::None), coercion),
            format!("environment `{}`", self.name),
        )
    }

    /// Deserializes the merged configuration into `T` with [`ScalarCoercion::None`], so
    /// strings stay strings.
    ///
    /// Returns [`Error::Bind`](crate::Error::Bind) if the values do not fit `T`.
    pub fn deserialize_strict<T>(&self) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.deserialize_with_coercion(ScalarCoercion::None)
    }
}

/// One property source in an [`Environment`], such as a single file from the config
/// repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertySource {
    /// Property source name as the server reports it.
    pub name: String,
    /// Properties of this source, keyed by flat names such as `server.port` or `hosts[0]`.
    ///
    /// Over HTTP the values are the JSON the server sent. Over gRPC the contract builds
    /// them from its reply, usually as JSON strings, numbers, booleans or `null`.
    #[serde(default)]
    pub source: BTreeMap<String, Value>,
}
