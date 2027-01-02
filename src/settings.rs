//! Named provider configuration. Authorization to select HTTPS comes only
//! from the host. A profile never grants itself network permissions.
mod destination;
mod operations;
mod profiles;
use crate::{Error, Result, error::require};
use bd_context::request::{Budget, ReasoningEffort};
pub use destination::Destination;
pub use operations::{Operation, OperationBudgets};
pub use profiles::{EndpointField, Slot};
use serde_json::Value;
use std::collections::BTreeMap;
use std::{io::Read, path::Path, time::Duration};

const MAX_OUTPUT: usize = 32768;

/// Configuration for one primary or worker model endpoint.
#[derive(Clone)]
pub struct Endpoint {
    /// Empty only for a primary awaiting an explicit session choice.
    pub model: String,
    /// Validated loopback or external HTTPS destination.
    pub destination: Destination,
    /// Context and output token/byte limits.
    pub budget: Budget,
    /// Optional per-operation caps for a loopback primary.
    pub operations: OperationBudgets,
    /// Explicit permission for this loopback worker to rank diagnostic notes.
    pub diagnostics: bool,
    /// End-to-end request deadline, enforced by the transport.
    pub deadline: Duration,
}

/// Session provider catalog with active endpoint, optional worker and external
/// permission.
///
/// Every change goes through a checked method. An external endpoint can become
/// primary only if the host allowed it when creating the profile, and a worker
/// is always on numeric loopback.
#[derive(Clone)]
pub struct Profile {
    primary: Endpoint,
    worker: Option<Endpoint>,
    active: String,
    others: BTreeMap<String, Endpoint>,
    allow_external: bool,
    default_output: usize,
}

/// Validate a non-empty, control-free model identifier of at most 128 bytes.
pub fn is_valid_model(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
}

impl Default for Profile {
    /// An unconfigured loopback profile on port 11434, without external permission.
    fn default() -> Self {
        Self::unconfigured(11434, false)
    }
}

fn setting(value: &Value, default: usize, min: usize, max: usize) -> Result<usize> {
    if value.is_null() {
        return Ok(default);
    }
    let number = usize::try_from(
        value
            .as_u64()
            .ok_or_else(|| Error::config("expected a positive number"))?,
    )
    .map_err(|e| Error::config(e.to_string()))?;
    require!(
        config,
        (min..=max).contains(&number),
        "setting outside {min}..{max}"
    );
    Ok(number)
}

impl Endpoint {
    fn unconfigured(port: u16) -> Self {
        Self {
            model: String::new(),
            destination: Destination::Local(port),
            budget: Budget::default(),
            operations: OperationBudgets::default(),
            diagnostics: false,
            deadline: Duration::from_secs(180),
        }
    }

    /// A numeric loopback endpoint with default limits.
    pub fn local(port: u16, model: &str) -> Result<Self> {
        require!(config, port != 0, "invalid port");
        require!(config, is_valid_model(model), "invalid model name");
        Ok(Self {
            model: model.to_owned(),
            ..Self::unconfigured(port)
        })
    }

    /// True when this endpoint targets an external HTTPS host.
    pub fn is_external(&self) -> bool {
        matches!(self.destination, Destination::Https { .. })
    }
    fn parse(value: &Value, worker: bool, default_output: usize) -> Result<Self> {
        let destination = Destination::parse(value, worker)?;
        let name = value["model"]
            .as_str()
            .ok_or_else(|| Error::config("model is required"))?;
        require!(config, is_valid_model(name), "invalid model");
        let budget = Budget {
            max_bytes: setting(
                &value["context_bytes"],
                if worker { 65536 } else { 16000 },
                1024,
                262144,
            )?,
            context_tokens: setting(
                &value["context_tokens"],
                if worker { 65536 } else { 32768 },
                1024,
                1048576,
            )?,
            output_tokens: setting(
                &value["output_tokens"],
                if worker { 1024 } else { default_output },
                64,
                MAX_OUTPUT,
            )?,
            reasoning_effort: value
                .get("reasoning_effort")
                .map(|v| {
                    v.as_str().and_then(ReasoningEffort::parse).ok_or_else(|| {
                        Error::config("reasoning_effort must be none, minimal, low, medium or high")
                    })
                })
                .transpose()?,
        };
        let seconds = setting(
            &value["timeout_seconds"],
            if worker { 120 } else { 180 },
            1,
            300,
        )?;
        let operations = if let Some(config) = value.get("operations") {
            require!(
                config,
                !worker && matches!(destination, Destination::Local(_)),
                "operation budgets require a loopback primary"
            );
            OperationBudgets::parse(config)?
        } else {
            OperationBudgets::default()
        };
        let diagnostics = match value.get("diagnostics") {
            None => false,
            Some(flag) => {
                require!(config, worker, "diagnostics belongs under evidence_worker");
                flag.as_bool()
                    .ok_or_else(|| Error::config("diagnostics must be boolean"))?
            }
        };
        Ok(Self {
            diagnostics,
            operations,
            model: name.into(),
            destination,
            budget,
            deadline: Duration::from_secs(seconds as u64),
        })
    }
}

fn open_regular(path: &Path) -> Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags, openat};
    let fd = openat(
        rustix::fs::CWD,
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| Error::config("cannot open configuration file"))?;
    let file = std::fs::File::from(fd);
    require!(
        config,
        file.metadata()?.is_file(),
        "configuration must be a regular file"
    );
    Ok(file)
}

impl Profile {
    fn unconfigured(port: u16, allow_external: bool) -> Self {
        Self {
            primary: Endpoint::unconfigured(port),
            worker: None,
            active: "local".into(),
            others: BTreeMap::new(),
            allow_external,
            default_output: Budget::default().output_tokens,
        }
    }

    /// One loopback provider without a model. Choose one with [`Profile::set_model`].
    pub fn local(port: u16, allow_external: bool) -> Result<Self> {
        require!(config, port != 0, "invalid port");
        Ok(Self::unconfigured(port, allow_external))
    }

    /// Load a JSON profile from a regular file of at most 64 KiB.
    pub fn load(path: &Path, allow_external: bool) -> Result<Self> {
        let mut data = Vec::new();
        open_regular(path)?.take(65537).read_to_end(&mut data)?;
        Self::from_json(&data, allow_external)
    }

    /// Validate a caller-supplied profile without reading files, environment
    /// variables or contacting a model. The host owns the external access flag.
    pub fn from_json(data: &[u8], allow_external: bool) -> Result<Self> {
        require!(config, data.len() <= 65536, "configuration too large");
        let value: Value =
            serde_json::from_slice(data).map_err(|e| Error::config(e.to_string()))?;
        Self::parse(&value, allow_external)
    }

    fn parse(value: &Value, allow_external: bool) -> Result<Self> {
        let name = value["default"]
            .as_str()
            .ok_or_else(|| Error::config("default provider required"))?;
        let providers = value["providers"]
            .as_object()
            .ok_or_else(|| Error::config("providers object required"))?;
        require!(config, providers.len() <= 32, "at most 32 providers");
        let default_output = setting(
            &value["limits"]["generation_tokens"],
            Budget::default().output_tokens,
            64,
            MAX_OUTPUT,
        )?;
        let mut others = BTreeMap::new();
        for (id, item) in providers {
            profiles::validate(id)?;
            others.insert(id.clone(), Endpoint::parse(item, false, default_output)?);
        }
        let mut primary = others
            .remove(name)
            .ok_or_else(|| Error::config("unknown default provider"))?;
        if !allow_external && primary.is_external() {
            return Err(Error::ExternalLocked);
        }
        primary.deadline = Duration::from_secs(setting(
            &value["timeout_seconds"],
            primary.deadline.as_secs() as usize,
            1,
            300,
        )? as u64);
        let worker = if value["evidence_worker"].is_null() {
            None
        } else {
            Some(Endpoint::parse(
                &value["evidence_worker"],
                true,
                default_output,
            )?)
        };
        Ok(Self {
            primary,
            worker,
            active: name.into(),
            others,
            default_output,
            allow_external,
        })
    }
}

#[test]
fn rejects_redirects_and_remote_endpoints() {
    use serde_json::json;
    let mut config = json!({"default":"test","providers":{"test":{"url":"http://127.0.0.1:11434/v1","model":"local"}}});
    assert_eq!(
        Profile::parse(&config, false)
            .unwrap()
            .primary
            .destination
            .port(),
        11434
    );
    for bad in [
        "https://example.org/v1",
        "http://127.0.0.1:80@host/v1",
        "http://127.0.0.1:1/extra/v1",
    ] {
        config["providers"]["test"]["url"] = json!(bad);
        assert!(Profile::parse(&config, false).is_err());
    }
}

#[test]
fn profile_limits_are_fallbacks_and_workers_have_independent_limits() {
    use serde_json::json;
    let mut value = json!({"default":"a","limits":{"generation_tokens":8000},"providers":{
        "a":{"url":"http://127.0.0.1:22/v1","model":"a","output_tokens":4096,"reasoning_effort":"low"},
        "b":{"url":"http://127.0.0.1:23/v1","model":"b"}},
        "evidence_worker":{"url":"http://127.0.0.1:24/v1","model":"c"}});
    let mut p = Profile::parse(&value, false).unwrap();
    assert_eq!(p.primary.budget.output_tokens, 4096);
    assert_eq!(p.others["b"].budget.output_tokens, 8000);
    assert_eq!(p.worker.as_ref().unwrap().budget.output_tokens, 1024);
    assert!(
        p.set_field(Slot::Primary, EndpointField::ReasoningEffort, "max")
            .is_err()
    );
    assert_eq!(
        p.primary.budget.reasoning_effort,
        Some(ReasoningEffort::Low)
    );
    p.set_field(Slot::Primary, EndpointField::ReasoningEffort, "")
        .unwrap();
    assert!(p.primary.budget.reasoning_effort.is_none());
    value["limits"]["generation_tokens"] = json!(32768);
    assert!(Profile::parse(&value, false).is_ok());
    value["limits"]["generation_tokens"] = json!(32769);
    assert!(Profile::parse(&value, false).is_err());
}
