//! Minimal standalone use of bd-provider.
use bd_provider::settings::Profile;

fn main() -> anyhow::Result<()> {
    let config = br#"{
        "default": "local",
        "providers": {"local": {"model": "demo", "url": "http://127.0.0.1:11434/v1"}}
    }"#;
    let profile = Profile::from_json(config, false)?;
    println!("{}", profile.primary.model);
    Ok(())
}
