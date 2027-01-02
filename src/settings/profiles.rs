//! Session edits change only validated entries. Saving publishes a new private
//! file and cannot replace an existing path.
use super::{Destination, Endpoint, Profile};
use crate::{Error, Result, error::require};
use serde_json::{Value, json};
use std::{io::Write, path::Path};

pub(super) fn validate(name: &str) -> Result<()> {
    require!(
        config,
        !name.is_empty()
            && name.len() <= 48
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "invalid provider name"
    );
    Ok(())
}

/// Which configured endpoint an edit applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// The active primary endpoint.
    Primary,
    /// The optional loopback evidence worker.
    Worker,
}

/// One endpoint setting that can be edited as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointField {
    /// Model identifier.
    Model,
    /// Base URL. Changing it clears the key variable.
    Url,
    /// Environment variable that holds the key, or empty for none.
    KeyEnv,
    /// Maximum serialized request size.
    ContextBytes,
    /// Model context capacity.
    ContextTokens,
    /// Output allowance.
    OutputTokens,
    /// Reasoning effort, or empty for the server default.
    ReasoningEffort,
    /// Request deadline in seconds.
    TimeoutSeconds,
}

impl EndpointField {
    /// Name of this setting in a profile file.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Url => "url",
            Self::KeyEnv => "key_env",
            Self::ContextBytes => "context_bytes",
            Self::ContextTokens => "context_tokens",
            Self::OutputTokens => "output_tokens",
            Self::ReasoningEffort => "reasoning_effort",
            Self::TimeoutSeconds => "timeout_seconds",
        }
    }
}

impl Endpoint {
    fn export(&self) -> Value {
        let mut v = json!({"url":self.destination.url(),"model":self.model,
            "context_bytes":self.budget.max_bytes,"context_tokens":self.budget.context_tokens,
            "output_tokens":self.budget.output_tokens,"timeout_seconds":self.deadline.as_secs()});
        if self.diagnostics {
            v["diagnostics"] = json!(true);
        }
        if let Some(config) = self.operations.export() {
            v["operations"] = config;
        }
        if let Some(effort) = self.budget.reasoning_effort {
            v["reasoning_effort"] = json!(effort.as_str());
        }
        if let Destination::Https {
            key_env: Some(key), ..
        } = &self.destination
        {
            v["key_env"] = json!(key);
        }
        v
    }
}

impl Profile {
    /// The active endpoint. Its model is empty until one is chosen.
    pub fn primary(&self) -> &Endpoint {
        &self.primary
    }

    /// The loopback evidence worker, if configured.
    pub fn worker(&self) -> Option<&Endpoint> {
        self.worker.as_ref()
    }

    /// Name of the active endpoint.
    pub fn active(&self) -> &str {
        &self.active
    }

    /// Whether an external endpoint may become active in this session.
    pub fn allows_external(&self) -> bool {
        self.allow_external
    }

    /// Every configured primary endpoint by name, active first. Listing them
    /// never contacts a provider.
    pub fn endpoints(&self) -> impl Iterator<Item = (&str, &Endpoint)> {
        std::iter::once((&self.active, &self.primary))
            .chain(&self.others)
            .map(|(name, endpoint)| (name.as_str(), endpoint))
    }

    fn permit(&self, endpoint: &Endpoint) -> Result<()> {
        if endpoint.is_external() && !self.allow_external {
            return Err(Error::ExternalLocked);
        }
        Ok(())
    }

    /// Add an inactive endpoint. An external one can be added without
    /// permission but not activated.
    pub fn add(&mut self, name: &str, url: &str, model: &str, key_env: Option<&str>) -> Result<()> {
        validate(name)?;
        require!(config, self.others.len() < 31, "at most 32 providers");
        require!(
            config,
            self.endpoints().all(|(n, _)| n != name),
            "provider already exists"
        );
        let endpoint = Endpoint::parse(
            &json!({"url":url,"model":model,"key_env":key_env}),
            false,
            self.default_output,
        )?;
        self.others.insert(name.to_owned(), endpoint);
        Ok(())
    }

    /// Make a configured endpoint active.
    pub fn activate(&mut self, name: &str) -> Result<()> {
        if name == self.active {
            return Ok(());
        }
        let unknown = || Error::config("unknown provider");
        self.permit(self.others.get(name).ok_or_else(unknown)?)?;
        let next = self.others.remove(name).ok_or_else(unknown)?;
        let old = std::mem::replace(&mut self.primary, next);
        self.others
            .insert(std::mem::replace(&mut self.active, name.to_owned()), old);
        Ok(())
    }

    /// Remove an inactive endpoint.
    pub fn remove(&mut self, name: &str) -> Result<()> {
        require!(config, name != self.active, "switch providers first");
        self.others
            .remove(name)
            .map(|_| ())
            .ok_or_else(|| Error::config("unknown provider"))
    }

    /// Choose the model of the active endpoint.
    pub fn set_model(&mut self, model: &str) -> Result<()> {
        require!(config, super::is_valid_model(model), "invalid model name");
        self.primary.model = model.to_owned();
        Ok(())
    }

    /// Atomically save the profile to a new `0600` JSON file without clobbering.
    pub fn save(&self, path: &Path) -> Result<()> {
        require!(
            config,
            !self.primary.model.is_empty(),
            "select a model first"
        );
        let mut config = json!({"default":self.active,"providers":{}});
        for (name, endpoint) in self.endpoints() {
            // The initial unconfigured loopback slot has no model to restore.
            if !endpoint.model.is_empty() {
                config["providers"][name] = endpoint.export();
            }
        }
        if let Some(worker) = &self.worker {
            config["evidence_worker"] = worker.export()
        }
        let body = serde_json::to_vec_pretty(&config).map_err(|e| Error::config(e.to_string()))?;
        require!(config, body.len() <= 65536, "configuration too large");
        let mut f = tempfile::NamedTempFile::new_in(
            path.parent()
                .ok_or_else(|| Error::config("expected a file path"))?,
        )?;
        f.write_all(&body)?;
        f.as_file().sync_all()?;
        f.persist_noclobber(path).map_err(|e| Error::File {
            message: "save requires a new writable path",
            source: e.error,
        })?;
        Ok(())
    }
}

#[test]
fn locked_until_launch_grant_and_private_round_trip() {
    use std::os::unix::fs::PermissionsExt;
    let mut p = Profile::parse(
        &json!({"default":"home","providers":{
        "home":{"url":"http://127.0.0.1:1234/v1","model":"local"}},
        "evidence_worker":{"url":"http://127.0.0.1:1235/v1","model":"small"},
        "limits":{"generation_tokens":300}}),
        false,
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    p.add(
        "ext",
        "https://remote.example/v1",
        "example",
        Some("EXAMPLE_KEY"),
    )
    .unwrap();
    assert!(matches!(p.activate("ext"), Err(Error::ExternalLocked)));
    assert!(!p.primary.is_external());
    let path = cwd.join("test");
    p.save(&path).unwrap();
    assert!(p.save(&path).is_err());
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let mut p = Profile::load(&path, true).unwrap();
    assert_eq!(p.primary.budget.output_tokens, 300);
    assert_eq!(p.worker.as_ref().unwrap().model, "small");
    p.activate("ext").unwrap();
    assert!(p.primary.is_external());
    p.save(&cwd.join("other")).unwrap();
    assert!(Profile::load(&cwd.join("other"), false).is_err());
    p.activate("home").unwrap();
    assert_eq!(p.primary.model, "local");
}

impl Profile {
    /// Edit one setting as text, with the same validation as a loaded profile.
    /// Only a fully valid endpoint replaces the current one.
    pub fn set_field(&mut self, slot: Slot, field: EndpointField, text: &str) -> Result<()> {
        let worker = slot == Slot::Worker;
        if field == EndpointField::Model && !worker {
            return self.set_model(text);
        }
        let current = if worker {
            self.worker
                .as_ref()
                .ok_or_else(|| Error::config("Add a worker first"))?
        } else {
            &self.primary
        };
        let key = field.key();
        let mut value = current.export();
        // Authorization belongs to a particular worker, never a replacement.
        if worker
            && matches!(field, EndpointField::Model | EndpointField::Url)
            && value[key] != text
        {
            value["diagnostics"] = json!(false);
        }
        value[key] = match field {
            EndpointField::KeyEnv if text.is_empty() => Value::Null,
            EndpointField::Model
            | EndpointField::Url
            | EndpointField::KeyEnv
            | EndpointField::ReasoningEffort => json!(text),
            EndpointField::ContextBytes
            | EndpointField::ContextTokens
            | EndpointField::OutputTokens
            | EndpointField::TimeoutSeconds => json!(
                text.parse::<u64>()
                    .map_err(|_| Error::config("expected a positive integer"))?
            ),
        };
        if field == EndpointField::ReasoningEffort && text.is_empty() {
            value
                .as_object_mut()
                .ok_or_else(|| Error::config("expected endpoint"))?
                .remove(key);
        }
        if field == EndpointField::Url {
            value["key_env"] = Value::Null;
        }
        let endpoint = Endpoint::parse(&value, worker, self.default_output)?;
        self.permit(&endpoint)?;
        require!(
            config,
            endpoint.budget.input_limit() > 0,
            "reserve space for input and framing"
        );
        if worker {
            self.worker = Some(endpoint)
        } else {
            self.primary = endpoint
        }
        Ok(())
    }

    /// Configure or replace the loopback evidence worker.
    pub fn set_worker(&mut self, url: &str, model: &str) -> Result<()> {
        self.worker = Some(Endpoint::parse(
            &json!({"url":url,"model":model}),
            true,
            self.default_output,
        )?);
        Ok(())
    }

    /// Disable the evidence worker.
    pub fn clear_worker(&mut self) {
        self.worker = None;
    }
}

#[test]
fn form_rejects_invalid_limits_and_never_moves_keys_between_destinations() {
    let mut p = Profile::default();
    p.set_field(Slot::Primary, EndpointField::Model, "sample")
        .unwrap();
    let budget = p.primary.budget.max_bytes;
    assert!(
        p.set_field(Slot::Primary, EndpointField::ContextBytes, "0")
            .is_err()
    );
    assert_eq!(p.primary.budget.max_bytes, budget);
    assert!(
        p.set_field(Slot::Primary, EndpointField::Url, "https://one.invalid/v1")
            .is_err()
    );
    assert!(!p.primary.is_external());
    p.allow_external = true;
    p.set_field(Slot::Primary, EndpointField::Url, "https://one.invalid/v1")
        .unwrap();
    p.set_field(Slot::Primary, EndpointField::KeyEnv, "EXAMPLE_KEY")
        .unwrap();
    p.set_field(Slot::Primary, EndpointField::Url, "https://two.invalid/v1")
        .unwrap();
    assert!(matches!(
        p.primary.destination,
        Destination::Https { key_env: None, .. }
    ));
    p.set_worker("http://127.0.0.1:11371/v1", "candidate")
        .unwrap();
    assert!(
        p.set_field(Slot::Worker, EndpointField::Url, "https://one.invalid/v1")
            .is_err()
    );
    assert!(!p.worker.as_ref().unwrap().is_external());
}
