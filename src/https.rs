//! The only external transport. The absolute curl binary handles TLS and
//! system CA validation. Keep both the bearer token and JSON off argv, disk
//! and the child's environment. No shell, startup files, proxy or redirects.
use crate::{
    Error, Result,
    error::require,
    transport::{Chunk, response},
};
use serde_json::{Value, json};
use std::process::Stdio;
use tokio::{io::AsyncWriteExt, process::Command};

/// A second check at egress makes new fields opt-in. In particular an
/// adaptation, a worker packet and a nonempty observation must fail closed.
fn explicit_text(body: &[u8]) -> Result<()> {
    const MESSAGES: Error = Error::EgressBlocked("unexpected external messages");
    let v: Value = serde_json::from_slice(body).map_err(|_| MESSAGES)?;
    let messages = v["messages"].as_array().ok_or(MESSAGES)?;
    let exact = v
        .as_object()
        .is_some_and(|o| match o.get("reasoning_effort") {
            None => o.len() == 4,
            Some(level) => {
                o.len() == 5
                    && level
                        .as_str()
                        .and_then(bd_context::request::ReasoningEffort::parse)
                        .is_some()
            }
        })
        && v["model"].is_string()
        && v["max_tokens"].is_u64()
        && v["stream"] == true
        && messages.len() == 2
        && messages[0]["role"] == "system"
        && messages[1]["role"] == "user"
        && messages
            .iter()
            .all(|m| m.as_object().is_some_and(|o| o.len() == 2) && m["content"].is_string());
    if !exact {
        return Err(MESSAGES);
    }
    let data: Value = messages[1]["content"]
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or(MESSAGES)?;
    if !data["request"].is_string()
        || data != json!({"observations":[],"receipts":[],"request":data["request"]})
    {
        return Err(Error::EgressBlocked(
            "local context blocked for external provider",
        ));
    }
    Ok(())
}

fn config(body: &[u8], key: Option<&str>) -> Result<String> {
    let mut input = String::new();
    if let Some(token) = key {
        require!(
            config,
            !token.is_empty()
                && token.len() <= 8192
                && token
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\')),
            "invalid bearer credential"
        );
        input.push_str(&format!("header = \"Authorization: Bearer {token}\"\n"));
    }
    // A compact JSON object always begins with '{', never curl's '@file'.
    // Escape it a second time for the quoted curl config string.
    require!(
        config,
        body.first() == Some(&b'{'),
        "expected a JSON object"
    );
    input.push_str("data-binary = ");
    input.push_str(
        &std::str::from_utf8(body)
            .ok()
            .and_then(|text| serde_json::to_string(text).ok())
            .ok_or_else(|| Error::config("expected a JSON object"))?,
    );
    input.push('\n');
    Ok(input)
}

fn command(base: &str) -> Command {
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.env_clear()
        .args([
            "-q",
            "--proto",
            "=https",
            "--noproxy",
            "*",
            "--silent",
            "--no-buffer",
            "--http1.1",
            "--include",
            "--raw",
            "--globoff",
            "--connect-timeout",
            "5",
            "--header",
            "Content-Type: application/json",
            "--header",
            "Accept: text/event-stream",
            "--header",
            "Expect:",
            "--config",
            "-",
            "--url",
        ])
        .arg(format!("{base}/chat/completions"));
    cmd
}

async fn exchange(mut cmd: Command, input: &str, publish: impl FnMut(Chunk<'_>)) -> Result<String> {
    let mut child = cmd
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|source| Error::File {
            message: "HTTPS provider requires /usr/bin/curl",
            source,
        })?;
    let mut pipe = child
        .stdin
        .take()
        .ok_or_else(|| Error::protocol("provider input pipe"))?;
    pipe.write_all(input.as_bytes()).await?;
    drop(pipe);
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| Error::protocol("provider output pipe"))?;
    // The same byte limits, HTTP checks, SSE completion and cancellation
    // rules apply to both transports. Dropping the future stops the helper.
    response(stdout, false, publish)
        .await
        .map_err(|error| Error::External(Box::new(error)))
}

pub(super) async fn chat(
    base: &str,
    key_env: Option<&str>,
    body: &[u8],
    publish: impl FnMut(Chunk<'_>),
) -> Result<String> {
    explicit_text(body)?;
    let key = key_env
        .map(|name| {
            std::env::var(name).map_err(|source| Error::MissingKey {
                name: name.to_owned(),
                source,
            })
        })
        .transpose()?;
    let input = config(body, key.as_deref())?;
    exchange(command(base), &input, publish).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use bd_context::request::Budget;
    #[test]
    fn local_context_and_header_injection_are_rejected() {
        let packet = |obs: &[Value]| {
            Budget::default()
                .build(&bd_context::request::Request {
                    model: "example",
                    system: "instructions",
                    question: "text",
                    task: None,
                    observations: obs,
                })
                .unwrap()
                .body
        };
        explicit_text(&packet(&[])).unwrap();
        let mut v: Value = serde_json::from_slice(&packet(&[])).unwrap();
        for valid in ["none", "minimal", "low", "medium", "high"] {
            v["reasoning_effort"] = json!(valid);
            explicit_text(&serde_json::to_vec(&v).unwrap()).unwrap();
        }
        for invalid in [json!(123), json!("max"), Value::Null, json!({"low":null})] {
            v["reasoning_effort"] = invalid;
            assert!(explicit_text(&serde_json::to_vec(&v).unwrap()).is_err());
        }
        v["reasoning_effort"] = json!("low");
        v["metadata"] = json!("private");
        assert!(explicit_text(&serde_json::to_vec(&v).unwrap()).is_err());
        v.as_object_mut().unwrap().remove("reasoning_effort");
        assert!(explicit_text(&serde_json::to_vec(&v).unwrap()).is_err());
        assert!(explicit_text(&packet(&[json!("private")])).is_err());
        for key in ["", "a\nurl = file", "key\"", "abc\\"] {
            assert!(config(&packet(&[]), Some(key)).is_err())
        }
        let cmd = command("https://remote.example/v1");
        assert_eq!(cmd.as_std().get_args().next().unwrap(), "-q");
        assert!(
            !cmd.as_std()
                .get_args()
                .any(|s| s.to_string_lossy().contains("Bearer"))
        );
    }

    #[tokio::test]
    async fn fake_child_checks_stdin_and_emits_a_complete_stream() {
        let body = Budget::default()
            .build(&bd_context::request::Request {
                model: "fixture",
                system: "instructions",
                question: "a\n\" \\ 🦀",
                task: None,
                observations: &[],
            })
            .unwrap()
            .body;
        let input = config(&body, Some("SYNTHETIC")).unwrap();
        let mut cmd = Command::new("/usr/bin/python3");
        cmd.env_clear().args(["-c",r#"import sys,json
header,payload=sys.stdin.read().splitlines()
assert header == 'header = "Authorization: Bearer SYNTHETIC"'
v=json.loads(json.loads(payload.removeprefix('data-binary = ')))
assert json.loads(v['messages'][1]['content'])['request']=='a\n" \\ 🦀'
print('HTTP/1.1 200 OK\r\n\r\ndata: {"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}\n\ndata: [DONE]\n')
"#]);
        assert_eq!(exchange(cmd, &input, |_| {}).await.unwrap(), "ok");
    }
}

/// Use a private CA only on this test command. The production binary has
/// neither a trust override nor an option to disable certificate validation.
#[tokio::test]
#[ignore = "needs a loopback listener, OpenSSL, curl and Python"]
async fn loopback_tls() -> Result<(), Box<dyn std::error::Error>> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let home = tempfile::tempdir()?;
    let mut peer = Command::new("/usr/bin/python3")
        .arg("-c")
        .arg(include_str!("../scripts/tls-fixture.py"))
        .env_clear()
        .current_dir(home.path())
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut port = String::new();
    BufReader::new(peer.stdout.take().unwrap())
        .read_line(&mut port)
        .await?;
    let mut cmd = command(&format!(
        "https://127.0.0.1:{}/api/v1",
        port.trim()
            .parse::<u16>()
            .map_err(|_| "TLS fixture did not report a valid loopback port")?
    ));
    cmd.arg("--cacert").arg(home.path().join("cert.pem"));
    let body = bd_context::request::Budget::default()
        .build(&bd_context::request::Request {
            model: "example",
            system: "instructions",
            question: "quote \" 🦀 \\ path\n@file",
            task: None,
            observations: &[],
        })
        .unwrap()
        .body;
    explicit_text(&body)?;
    let answer = exchange(cmd, &config(&body, Some("SYNTHETIC"))?, |_| {}).await?;
    assert_eq!(answer, "verified");
    assert!(peer.wait().await?.success());
    Ok(())
}
