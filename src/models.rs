//! Opt-in loopback discovery against OpenAI-compatible `GET /v1/models`.
//! Never runs at startup and never contacts external endpoints.
use crate::{
    Error, Result,
    error::require,
    settings::{Destination, Endpoint},
};
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

const MAX_BODY: usize = 65536;

/// Query the configured local loopback provider for available model IDs.
pub async fn list_models(endpoint: &Endpoint) -> Result<Vec<String>> {
    let Destination::Local(port) = &endpoint.destination else {
        return Err(Error::Destination(
            "model discovery requires a local loopback provider",
        ));
    };
    let mut stream = timeout(
        Duration::from_secs(2),
        TcpStream::connect((Ipv4Addr::LOCALHOST, *port)),
    )
    .await
    .map_err(|_| Error::Deadline)?
    .map_err(Error::Unavailable)?;
    let request = format!(
        "GET /v1/models HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    timeout(Duration::from_secs(2), stream.write_all(request.as_bytes()))
        .await
        .map_err(|_| Error::Deadline)??;
    timeout(Duration::from_secs(2), parse(stream))
        .await
        .map_err(|_| Error::Deadline)?
}

async fn parse(input: impl AsyncRead + Unpin) -> Result<Vec<String>> {
    let mut reader = BufReader::new(input.take(MAX_BODY as u64));
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        require!(protocol, headers.len() < 16384, "oversized HTTP headers");
        headers.push(reader.read_u8().await?);
    }
    let header_text = std::str::from_utf8(&headers).map_err(|e| Error::protocol(e.to_string()))?;
    let status = header_text
        .lines()
        .next()
        .and_then(|s| s.split_whitespace().nth(1))
        .ok_or_else(|| Error::protocol("invalid response"))?;
    if status != "200" {
        return Err(Error::Status {
            status: status
                .parse()
                .map_err(|_| Error::protocol("invalid HTTP status"))?,
            problem: None,
        });
    }
    let mut chunked = false;
    let mut length = None;
    for line in header_text.lines().skip(1) {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("transfer-encoding") {
                require!(
                    protocol,
                    value.trim().eq_ignore_ascii_case("chunked"),
                    "unsupported transfer encoding"
                );
                chunked = true;
            } else if name.eq_ignore_ascii_case("content-length") {
                length = Some(
                    value
                        .trim()
                        .parse::<usize>()
                        .map_err(|e| Error::protocol(e.to_string()))?,
                );
            }
        }
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            let mut size_line = String::new();
            (&mut reader).take(128).read_line(&mut size_line).await?;
            require!(
                protocol,
                size_line.ends_with("\r\n"),
                "invalid chunk header"
            );
            let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or(""), 16)
                .map_err(|e| Error::protocol(e.to_string()))?;
            if size == 0 {
                break;
            }
            require!(
                protocol,
                body.len() + size <= MAX_BODY,
                "oversized model list"
            );
            let start = body.len();
            body.resize(start + size, 0);
            reader.read_exact(&mut body[start..]).await?;
            require!(
                protocol,
                reader.read_u16().await? == 0x0d0a,
                "bad chunk terminator"
            );
        }
    } else if let Some(len) = length {
        require!(protocol, len <= MAX_BODY, "oversized model list");
        body.resize(len, 0);
        reader.read_exact(&mut body).await?;
    } else {
        reader.take(MAX_BODY as u64).read_to_end(&mut body).await?;
    }
    let json: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| Error::protocol(e.to_string()))?;
    let list = json["data"]
        .as_array()
        .ok_or_else(|| Error::protocol("provider did not return a model list"))?;
    let mut models: Vec<String> = list
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .filter(|id| crate::settings::is_valid_model(id))
        .map(ToOwned::to_owned)
        .collect();
    models.sort();
    models.dedup();
    models.truncate(64);
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn parses_loopback_model_discovery_responses() {
        let payload = r#"{"data":[{"id":"gemma4:12b"},{"id":"qwen3:8b"},{"id":"bad\u001bname"},{"id":"gemma4:12b"}]}"#;
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{payload}",
            payload.len()
        );
        let models = parse(raw.as_bytes()).await.unwrap();
        assert_eq!(models, ["gemma4:12b", "qwen3:8b"]);

        let chunked = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{payload}\r\n0\r\n\r\n",
            payload.len()
        );
        let models = parse(chunked.as_bytes()).await.unwrap();
        assert_eq!(models, ["gemma4:12b", "qwen3:8b"]);
    }
}
