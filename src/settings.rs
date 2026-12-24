//! Named provider configuration. Authorization to select HTTPS comes only
//! from invocation flags. A profile never grants itself network permissions.
mod destination;
mod operations;
pub use operations::{Operation, OperationBudgets};
mod profiles;
use anyhow::{Context, Result, ensure};
use bd_context::context::{Budget, ReasoningEffort};
pub use destination::Destination;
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
    /// End-to-end request deadline.
    pub deadline: Duration,
}

/// Session provider catalog with active endpoint, optional worker and launch lock.
#[derive(Clone)]
pub struct Profile {
    /// Currently active primary model endpoint.
    pub primary: Endpoint,
    /// Optional loopback evidence selection worker.
    pub worker: Option<Endpoint>,
    active: String,
    others: BTreeMap<String, Endpoint>,
    allow_cloud: bool,
    default_output: usize,
}

/// Validate a non-empty, control-free model identifier of at most 128 bytes.
pub fn valid_model(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
}

/// Locate an optional user config under `$XDG_CONFIG_HOME/weft/` or
/// `$HOME/.config/weft/`. Returns `None` for symlinks, directories or missing files.
pub fn default_path(name: &str) -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
        })?;
    let path = base.join("weft").join(name);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    meta.file_type().is_file().then_some(path)
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            primary: Endpoint {
                model: String::new(),
                destination: Destination::Local(11434),
                budget: Budget::default(),
                operations: OperationBudgets::default(),
                diagnostics: false,
                deadline: Duration::from_secs(180),
            },
            worker: None,
            active: "local".into(),
            others: BTreeMap::new(),
            allow_cloud: false,
            default_output: Budget::default().output_tokens,
        }
    }
}

fn setting(value: &Value, default: usize, min: usize, max: usize) -> Result<usize> {
    if value.is_null() {
        return Ok(default);
    }
    let number = usize::try_from(value.as_u64().context("expected a positive number")?)?;
    ensure!(
        (min..=max).contains(&number),
        "setting outside {min}..{max}"
    );
    Ok(number)
}

impl Endpoint {
    /// True when this endpoint targets an external HTTPS host.
    pub fn external(&self) -> bool {
        matches!(self.destination, Destination::Https { .. })
    }
    fn parse(value: &Value, worker: bool, default_output: usize) -> Result<Self> {
        let destination = Destination::parse(value, worker)?;
        let name = value["model"].as_str().context("model is required")?;
        ensure!(valid_model(name), "invalid model");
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
                    v.as_str()
                        .and_then(ReasoningEffort::parse)
                        .context("reasoning_effort must be none, minimal, low, medium or high")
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
            ensure!(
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
                ensure!(worker, "diagnostics belongs under evidence_worker");
                flag.as_bool().context("diagnostics must be boolean")?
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
    .map_err(|_| anyhow::anyhow!("cannot open configuration file"))?;
    let file = std::fs::File::from(fd);
    ensure!(
        file.metadata()?.is_file(),
        "configuration must be a regular file"
    );
    Ok(file)
}

impl Profile {
    /// Load a JSON profile from disk, or fall back to `WEFT_MODEL`/`WEFT_PORT` defaults.
    pub fn load(path: Option<&Path>, allow_cloud: bool) -> Result<Self> {
        let Some(path) = path else {
            let mut profile = Self {
                allow_cloud,
                ..Self::default()
            };
            profile.primary.model = std::env::var("WEFT_MODEL")
                .ok()
                .filter(|name| valid_model(name))
                .unwrap_or_default();
            if let Some(port) = std::env::var("WEFT_PORT")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n| *n != 0)
            {
                profile.primary.destination = Destination::Local(port);
            }
            return Ok(profile);
        };
        let mut data = Vec::new();
        open_regular(path)?.take(65537).read_to_end(&mut data)?;
        Self::from_json(&data, allow_cloud)
    }

    /// Validate a caller-supplied profile without reading files, environment
    /// variables or contacting a model. The host owns the external access flag.
    pub fn from_json(data: &[u8], allow_cloud: bool) -> Result<Self> {
        ensure!(data.len() <= 65536, "configuration too large");
        let value: Value = serde_json::from_slice(data)?;
        Self::parse(&value, allow_cloud)
    }

    fn parse(value: &Value, allow_cloud: bool) -> Result<Self> {
        let name = value["default"]
            .as_str()
            .context("default provider required")?;
        let providers = value["providers"]
            .as_object()
            .context("providers object required")?;
        ensure!(providers.len() <= 32, "at most 32 providers");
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
        let mut primary = others.remove(name).context("unknown default provider")?;
        ensure!(
            allow_cloud || !primary.external(),
            "external default needs --allow-cloud"
        );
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
            allow_cloud,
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
    assert!(p.set_field(false, "reasoning_effort", "max").is_err());
    assert_eq!(
        p.primary.budget.reasoning_effort,
        Some(ReasoningEffort::Low)
    );
    p.set_field(false, "reasoning_effort", "").unwrap();
    assert!(p.primary.budget.reasoning_effort.is_none());
    value["limits"]["generation_tokens"] = json!(32768);
    assert!(Profile::parse(&value, false).is_ok());
    value["limits"]["generation_tokens"] = json!(32769);
    assert!(Profile::parse(&value, false).is_err());
}
