//! Session edits change only validated entries. Saving publishes a new private
//! file in the current Brush directory and cannot replace an existing path.
use super::{Destination, Endpoint, Profile};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{io::Write, path::Path};

pub(super) fn validate(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 48
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "invalid provider name"
    );
    Ok(())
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
    fn all(&self) -> impl Iterator<Item = (&String, &Endpoint)> {
        std::iter::once((&self.active, &self.primary)).chain(&self.others)
    }

    /// Iterate all configured provider names in this profile.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.all().map(|(name, _)| name.as_str())
    }

    /// Format a multi-line human summary of configured providers.
    pub fn list(&self) -> String {
        let mut lines = vec!["Providers · * active · /help configure".to_owned()];
        for (name, endpoint) in self.all() {
            let marker = if name == &self.active { "*" } else { " " };
            let model = if endpoint.model.is_empty() {
                "no model"
            } else {
                &endpoint.model
            };
            let policy = if !endpoint.external() {
                "local"
            } else if self.allow_cloud {
                "CLOUD · explicit text only"
            } else {
                "locked · needs --allow-cloud"
            };
            lines.push(format!(
                "{marker} {name}  {model}  {}  {policy}",
                endpoint.destination.url()
            ));
        }
        lines.join("\n")
    }

    /// Atomically save the profile to a new `0600` JSON file without clobbering.
    pub fn save(&self, path: &Path) -> Result<()> {
        ensure!(!self.primary.model.is_empty(), "select a model first");
        let mut config = json!({"default":self.active,"providers":{}});
        for (name, endpoint) in self.all() {
            // The initial unconfigured loopback slot has no model to restore.
            if !endpoint.model.is_empty() {
                config["providers"][name] = endpoint.export();
            }
        }
        if let Some(worker) = &self.worker {
            config["evidence_worker"] = worker.export()
        }
        let body = serde_json::to_vec_pretty(&config)?;
        ensure!(body.len() <= 65536, "configuration too large");
        let mut f =
            tempfile::NamedTempFile::new_in(path.parent().context("expected a file path")?)?;
        f.write_all(&body)?;
        f.as_file().sync_all()?;
        f.persist_noclobber(path)
            .map_err(|e| e.error)
            .context("save requires a new writable path")?;
        Ok(())
    }

    /// Apply a `/configure` session subcommand (`list`, `add`, `use`, `remove`, `save`).
    pub fn update(&mut self, args: &str, cwd: &Path) -> Result<String> {
        if let Some(file) = args.strip_prefix("save ") {
            ensure!(!file.trim().is_empty(), "provide a new file path");
            self.save(&cwd.join(file.trim()))?;
            return Ok("Saved private profile · use --config FILE on launch".into());
        }
        match args.split_whitespace().collect::<Vec<_>>().as_slice() {
            [] | ["list"] => (),
            ["add", name, url, model, rest @ ..] if rest.len() <= 1 => {
                validate(name)?;
                ensure!(self.others.len() < 31, "at most 32 providers");
                ensure!(
                    self.all().all(|(n, _)| n != name),
                    "provider already exists"
                );
                let endpoint = Endpoint::parse(
                    &json!({"url":url,"model":model,"key_env":rest.first()}),
                    false,
                    self.default_output,
                )?;
                self.others.insert((*name).to_owned(), endpoint);
            }
            ["use", name] if *name == self.active => (),
            ["use", name] => {
                let next = self.others.get(*name).context("unknown provider")?;
                ensure!(
                    self.allow_cloud || !next.external(),
                    "external provider requires --allow-cloud at launch"
                );
                let next = self.others.remove(*name).context("unknown provider")?;
                let old = std::mem::replace(&mut self.primary, next);
                self.others
                    .insert(std::mem::replace(&mut self.active, (*name).to_owned()), old);
            }
            ["remove", name] => {
                ensure!(*name != self.active, "switch providers first");
                self.others.remove(*name).context("unknown provider")?;
            }
            _ => bail!("see /help configure · use key environment names only"),
        }
        Ok(self.list())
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
    p.update("add ext https://remote.example/v1 example WEFT_KEY", cwd)
        .unwrap();
    assert!(p.update("use ext", cwd).is_err());
    assert!(!p.primary.external());
    p.update("save test", cwd).unwrap();
    assert!(p.update("save test", cwd).is_err());
    let path = cwd.join("test");
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let mut p = Profile::load(Some(&path), true).unwrap();
    assert_eq!(p.primary.budget.output_tokens, 300);
    assert_eq!(p.worker.as_ref().unwrap().model, "small");
    p.update("use ext", cwd).unwrap();
    assert!(p.primary.external());
    p.update("save other", cwd).unwrap();
    assert!(Profile::load(Some(&cwd.join("other")), false).is_err());
    p.update("use home", cwd).unwrap();
    assert_eq!(p.primary.model, "local");
}

impl Profile {
    /// Discovery is restricted to configured endpoints. Opening a picker
    /// must never probe a remote provider, list a user's models or infer.
    pub fn choices(&self) -> impl Iterator<Item = (&str, &Endpoint)> {
        self.all().map(|(name, endpoint)| (name.as_str(), endpoint))
    }
    /// Name of the currently active provider slot.
    pub fn active(&self) -> &str {
        &self.active
    }

    /// Reuse the launch parser for interactive changes. Replace only a
    /// fully valid endpoint. A field name comes from the host directory.
    pub fn set_field(&mut self, worker: bool, key: &str, text: &str) -> Result<()> {
        if key == "model" && !worker {
            ensure!(super::valid_model(text), "invalid model name");
            self.primary.model = text.to_owned();
            return Ok(());
        }
        let current = if worker {
            self.worker.as_ref().context("Add a worker first")?
        } else {
            &self.primary
        };
        let mut value = current.export();
        // Authorization belongs to a particular worker, never a replacement.
        if worker && matches!(key, "model" | "url") && value[key] != text {
            value["diagnostics"] = json!(false);
        }
        value[key] = match key {
            "url" | "key_env" if text.is_empty() && key == "key_env" => Value::Null,
            "model" | "url" | "key_env" | "reasoning_effort" => json!(text),
            "context_bytes" | "context_tokens" | "output_tokens" | "timeout_seconds" => {
                json!(text.parse::<u64>().context("expected a positive integer")?)
            }
            _ => bail!("unknown endpoint field"),
        };
        if key == "reasoning_effort" && text.is_empty() {
            value
                .as_object_mut()
                .context("expected endpoint")?
                .remove(key);
        }
        if key == "url" {
            value["key_env"] = Value::Null;
        }
        let endpoint = Endpoint::parse(&value, worker, self.default_output)?;
        ensure!(
            self.allow_cloud || !endpoint.external(),
            "external provider requires --allow-cloud at launch"
        );
        ensure!(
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

    /// Configure or replace the loopback evidence worker endpoint.
    pub fn add_worker(&mut self, url: &str, model: &str) -> Result<()> {
        self.worker = Some(Endpoint::parse(
            &json!({"url":url,"model":model}),
            true,
            self.default_output,
        )?);
        Ok(())
    }
}

#[test]
fn form_rejects_invalid_limits_and_never_moves_keys_between_destinations() {
    let mut p = Profile::default();
    p.set_field(false, "model", "sample").unwrap();
    let budget = p.primary.budget.max_bytes;
    assert!(p.set_field(false, "context_bytes", "0").is_err());
    assert_eq!(p.primary.budget.max_bytes, budget);
    assert!(p.set_field(false, "url", "https://one.invalid/v1").is_err());
    assert!(!p.primary.external());
    p.allow_cloud = true;
    p.set_field(false, "url", "https://one.invalid/v1").unwrap();
    p.set_field(false, "key_env", "EXAMPLE_KEY").unwrap();
    p.set_field(false, "url", "https://two.invalid/v1").unwrap();
    assert!(matches!(
        p.primary.destination,
        Destination::Https { key_env: None, .. }
    ));
    p.add_worker("http://127.0.0.1:11371/v1", "candidate")
        .unwrap();
    assert!(p.set_field(true, "url", "https://one.invalid/v1").is_err());
    assert!(!p.worker.as_ref().unwrap().external());
}
