//! `<file>.explore.toml`: the objects, actions, channels and bounds of one
//! exploration (rfc-bounded-exploration D1). What the operations do is in the
//! requirements.

use std::collections::BTreeMap;

use serde::Deserialize;

/// A value as the configuration writes it; an enum value is its name.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Literal {
    Bool(bool),
    Int(i64),
    Text(String),
    /// Fields of a nested struct.
    Fields(BTreeMap<String, Literal>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub model: Model,
    #[serde(default)]
    pub objects: BTreeMap<String, Object>,
    #[serde(default)]
    pub actions: BTreeMap<String, Action>,
    #[serde(default)]
    pub channels: BTreeMap<String, Channel>,
    /// `Type.field` → values it may take where no `ensure` decides.
    #[serde(default)]
    pub domains: BTreeMap<String, Vec<Literal>>,
    #[serde(default)]
    pub properties: Properties,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub intent_file: String,
    pub max_depth: usize,
    #[serde(default = "default_max_states")]
    pub max_states: usize,
}

fn default_max_states() -> usize {
    100_000
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Object {
    #[serde(rename = "type")]
    pub ty: String,
    pub init: BTreeMap<String, Literal>,
}

/// An operation someone may start at any time.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    /// How often it may happen.
    pub max: Option<usize>,
    /// Parameter → objects it may be; any of its type otherwise.
    #[serde(default)]
    pub objects: BTreeMap<String, Vec<String>>,
    /// Scalar parameter, or field of a struct parameter that is no object →
    /// values to try. Booleans and enums default to all.
    #[serde(default)]
    pub inputs: BTreeMap<String, Vec<Literal>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    /// Type of the messages.
    pub message: String,
    pub capacity: usize,
    /// Operation → its parameter that is the outgoing message.
    pub send: BTreeMap<String, String>,
    /// Operation run on delivery → its parameter that is the message.
    pub deliver: BTreeMap<String, String>,
    /// Which objects a message is for, over the parameters of the delivery.
    pub route: Option<String>,
    #[serde(default)]
    pub reorder: bool,
    #[serde(default)]
    pub duplicates: usize,
    #[serde(default)]
    pub drops: usize,
    #[serde(default)]
    pub disconnects: usize,
    #[serde(default)]
    pub in_flight: InFlight,
    /// Operations that must run once after a reconnect, for every object they
    /// apply to.
    #[serde(default)]
    pub on_reconnect: Vec<String>,
}

/// Messages under way when the connection breaks, and sent while it is down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InFlight {
    #[default]
    Keep,
    Lose,
}

/// Names of `safety` declarations.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Properties {
    #[serde(default)]
    pub always: Vec<String>,
    /// Hold whenever no message is waiting, every channel is connected and no
    /// operation is due after a reconnect.
    #[serde(default)]
    pub quiescent: Vec<String>,
}
