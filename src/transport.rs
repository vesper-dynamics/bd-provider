//! Direct HTTP on numeric loopback or explicitly selected HTTPS. Both paths
//! use the same bounded HTTP and SSE decoder. No fallback between providers.
use crate::{
    https,
    settings::{Destination, Endpoint},
    stream::{Stream, TurnOutput},
};
use anyhow::{Context, Result, bail, ensure};
use bd_context::context::{ExternalPacket, Packet};
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

const MAX_WIRE: u64 = 4 << 20;

/// Distinguish a provider output cap from a transport error or a request
/// that did not fit. A partial response can never become a proposal.
#[derive(Debug, thiserror::Error)]
pub enum OutputLimit {
    /// Model exhausted `output_tokens` while streaming reasoning before any answer text.
    #[error(
        "incomplete response · model hit output_tokens while thinking · raise output_tokens or lower reasoning_effort"
    )]
    Thinking,
    /// Model exhausted `output_tokens` while streaming answer text.
    #[error("incomplete response · model reached its output limit")]
    Answer,
}

/// Only content may reach the terminal or a proposal decoder. Reasoning
/// is an optional, separate field in compatible provider streams.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Chunk<'a> {
    /// Visible answer content fragment.
    Content(&'a str),
    /// Separate provider reasoning fragment.
    Reasoning(&'a str),
}

/// Send a cleaned local loopback packet expecting a text-only completion.
pub async fn chat(
    endpoint: &Endpoint,
    packet: &Packet,
    publish: impl FnMut(Chunk<'_>),
) -> Result<String> {
    let Destination::Local(port) = &endpoint.destination else {
        bail!("use chat_external for HTTPS providers");
    };
    Ok(local_turn(*port, &packet.body, false, publish).await?.text)
}

/// Send a sealed explicit-text-only packet to an external HTTPS provider.
pub async fn chat_external(
    endpoint: &Endpoint,
    packet: &ExternalPacket,
    publish: impl FnMut(Chunk<'_>),
) -> Result<String> {
    let Destination::Https { base, key_env, .. } = &endpoint.destination else {
        bail!("chat_external requires an HTTPS destination");
    };
    https::chat(base, key_env.as_deref(), packet.as_bytes(), publish).await
}

/// Send a cleaned local loopback packet permitting streamed OpenAI `tool_calls`.
pub async fn chat_tools(
    endpoint: &Endpoint,
    packet: &Packet,
    publish: impl FnMut(Chunk<'_>),
) -> Result<TurnOutput> {
    let Destination::Local(port) = &endpoint.destination else {
        bail!("tools require a local loopback provider");
    };
    local_turn(*port, &packet.body, true, publish).await
}

async fn local_turn(
    port: u16,
    body: &[u8],
    allow_tools: bool,
    publish: impl FnMut(Chunk<'_>),
) -> Result<TurnOutput> {
    #[cfg(feature = "test-hook")]
    if let Some((client, server)) = crate::hook::connect(port)? {
        let (answer, ()) =
            tokio::try_join!(exchange(client, port, body, allow_tools, publish), server)?;
        return Ok(answer);
    }
    let stream = timeout(
        Duration::from_secs(3),
        TcpStream::connect((Ipv4Addr::LOCALHOST, port)),
    )
    .await?
    .context("local provider unavailable")?;
    exchange(stream, port, body, allow_tools, publish).await
}

async fn exchange(
    mut stream: impl AsyncRead + tokio::io::AsyncWrite + Unpin,
    port: u16,
    body: &[u8],
    allow_tools: bool,
    publish: impl FnMut(Chunk<'_>),
) -> Result<TurnOutput> {
    let headers = format!(
        "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(headers.as_bytes()).await?;
    stream.write_all(body).await?;
    response_turn(stream, true, allow_tools, publish).await
}

pub(crate) async fn response(
    input: impl AsyncRead + Unpin,
    local: bool,
    publish: impl FnMut(Chunk<'_>),
) -> Result<String> {
    Ok(response_turn(input, local, false, publish).await?.text)
}

async fn response_turn(
    input: impl AsyncRead + Unpin,
    local: bool,
    allow_tools: bool,
    mut publish: impl FnMut(Chunk<'_>),
) -> Result<TurnOutput> {
    let mut reader = BufReader::new(input.take(MAX_WIRE));
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        ensure!(headers.len() < 16384, "oversized HTTP headers");
        headers.push(reader.read_u8().await?);
    }
    let headers = std::str::from_utf8(&headers)?;
    let status = headers
        .lines()
        .next()
        .and_then(|s| s.split_whitespace().nth(1))
        .context("invalid response")?;
    ensure!(
        status.len() == 3 && status.bytes().all(|b| b.is_ascii_digit()),
        "invalid HTTP status"
    );
    if status != "200" {
        ensure!(local, "provider HTTP status {status}");
        // A body can include request text or system details. Only emit
        // locally authored advice, never the body or its JSON fields.
        let mut bytes = Vec::new();
        let _read = timeout(
            Duration::from_millis(180),
            reader.take(512).read_to_end(&mut bytes),
        )
        .await;
        let snippet = bd_context::context::clean_text(&String::from_utf8_lossy(&bytes), Some(512))
            .0
            .to_ascii_lowercase();
        let hint = match status {
            "404" if snippet.contains("model") && snippet.contains("not found") => {
                "model not found · check /model NAME"
            }
            "400" | "422" if snippet.contains("reasoning_effort") => {
                "provider rejected reasoning_effort · check /configure"
            }
            "400" | "422" => "provider rejected request parameters · check /configure",
            "404" => "check endpoint and /model NAME",
            "429" | "503" => "provider busy or unavailable · try again later",
            _ => "check provider settings in /configure",
        };
        bail!("provider HTTP status {status} · {hint}")
    }
    let mut chunked = false;
    let mut length = None;
    for line in headers.lines().skip(1) {
        if let Some((name, v)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("transfer-encoding") {
                ensure!(
                    v.trim().eq_ignore_ascii_case("chunked"),
                    "unsupported transfer encoding"
                );
                chunked = true
            } else if name.eq_ignore_ascii_case("content-length") {
                ensure!(length.is_none(), "duplicate content length");
                length = Some(v.trim().parse::<usize>()?);
            }
        }
    }
    ensure!(!chunked || length.is_none(), "ambiguous HTTP body");
    let mut remaining = length.unwrap_or(MAX_WIRE as usize);
    let mut state = Stream::with_tools(allow_tools);
    let mut buf = [0; 8192];
    loop {
        if chunked {
            let mut line = String::new();
            (&mut reader).take(128).read_line(&mut line).await?;
            ensure!(line.ends_with("\r\n"), "invalid chunk header");
            remaining = usize::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16)?;
        }
        if remaining == 0 {
            break;
        }
        ensure!(remaining <= MAX_WIRE as usize, "oversized response");
        while remaining > 0 {
            let n = reader.read(&mut buf[..remaining.min(8192)]).await?;
            ensure!(n != 0, "provider stream interrupted");
            remaining -= n;
            if state.feed(&buf[..n], &mut publish)? {
                return Ok(state.into_output());
            }
        }
        if !chunked {
            break;
        }
        ensure!(reader.read_u16().await? == 0x0d0a, "bad chunk terminator");
    }
    bail!("provider closed without [DONE]")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn split_utf8_and_http_frames() {
        let message = "data: {\"choices\":[{\"delta\":{\"content\":\"café\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let mut raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for b in message.bytes() {
            raw.extend_from_slice(&[b'1', 13, 10, b, 13, 10]);
        }
        raw.extend_from_slice(b"0\r\n\r\n");
        let mut shown = String::new();
        let answer = response(raw.as_slice(), true, |chunk| {
            if let Chunk::Content(s) = chunk {
                shown.push_str(s)
            }
        })
        .await
        .unwrap();
        assert_eq!(answer, "café");
        assert_eq!(answer, shown);
    }

    #[tokio::test]
    async fn local_errors_are_bounded_and_never_echo_provider_text() {
        for (code, body, hint) in [
            ("404", "model \x1b[31mnot found", "check /model NAME"),
            (
                "400",
                "reasoning_\u{202e}effort unsupported",
                "rejected reasoning_effort",
            ),
            (
                "400",
                &*format!("{}reasoning_effort", "x".repeat(513)),
                "request parameters",
            ),
        ] {
            let data = format!("HTTP/1.1 {code} ERROR\r\n\r\nprivate {body}");
            for local in [true, false] {
                let err = response(data.as_bytes(), local, |_| panic!("published error"))
                    .await
                    .unwrap_err()
                    .to_string();
                assert_eq!(err.contains(hint), local);
                assert!(!err.contains("private") && !err.contains('\x1b'));
            }
        }
    }

    #[tokio::test]
    async fn incomplete_generations_cannot_stage() {
        for reason in ["length", "stop"] {
            let body = format!(
                "HTTP/1.1 200 OK\r\n\r\ndata: {{\"choices\":[{{\"delta\":{{\"content\":\"partial\"}},\"finish_reason\":\"{reason}\"}}]}}\n"
            );
            let error = response(body.as_bytes(), true, |_| {}).await.unwrap_err();
            assert_eq!(error.is::<OutputLimit>(), reason == "length");
        }
    }
}
