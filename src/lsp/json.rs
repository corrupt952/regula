use serde::Serialize;
use serde_json::Value;
use std::io::{BufRead, Write};

pub(crate) const MAX_BODY: usize = 64 * 1024 * 1024;

pub(crate) enum Incoming {
    Message(Value),
    Invalid(String),
    TooLarge(String),
    End,
}

pub(crate) fn read_message(reader: &mut impl BufRead) -> Result<Incoming, String> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if read == 0 {
            return Ok(Incoming::End);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case("Content-Length")
        {
            content_length = Some(value.trim().parse::<usize>().map_err(|e| format!("bad Content-Length: {e}"))?);
        }
    }
    let Some(len) = content_length else {
        return Err("missing Content-Length header".to_string());
    };
    if len > MAX_BODY {
        let mut rest = std::io::Read::take(&mut *reader, len as u64);
        let skipped = std::io::copy(&mut rest, &mut std::io::sink()).map_err(|e| e.to_string())?;
        if skipped < len as u64 {
            return Err("input ended inside a message body".to_string());
        }
        return Ok(Incoming::TooLarge(format!("a message of {len} bytes is over the limit of {MAX_BODY} bytes")));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok(match serde_json::from_slice(&body) {
        Ok(value) => Incoming::Message(value),
        Err(error) => Incoming::Invalid(format!("invalid JSON-RPC body: {error}")),
    })
}

pub(crate) fn write_message(writer: &mut impl Write, value: &impl Serialize) -> Result<(), String> {
    let body = serde_json::to_vec(value).map_err(|e| format!("failed to serialize JSON-RPC body: {e}"))?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len()).map_err(|e| e.to_string())?;
    writer.write_all(&body).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::{Incoming, read_message, write_message};
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn lsp_framing_round_trip() {
        let msg = json!({"jsonrpc": "2.0", "id": 7, "params": {"emoji": "😀"}});
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).expect("write");
        let mut cursor = Cursor::new(buf);
        assert!(matches!(read_message(&mut cursor), Ok(Incoming::Message(read)) if read == msg));
        assert!(matches!(read_message(&mut cursor), Ok(Incoming::End)));
    }

    #[test]
    fn lsp_framing_stays_in_step_after_a_bad_body() {
        let mut cursor = Cursor::new(b"Content-Length: 5\r\n\r\n{abc}Content-Length: 2\r\n\r\n{}".to_vec());
        assert!(matches!(read_message(&mut cursor), Ok(Incoming::Invalid(_))));
        assert!(matches!(read_message(&mut cursor), Ok(Incoming::Message(value)) if value == json!({})));
    }

    #[test]
    fn lsp_framing_does_not_allocate_a_huge_content_length() {
        let mut cursor = Cursor::new(b"Content-Length: 18446744073709551615\r\n\r\n{}".to_vec());
        assert!(read_message(&mut cursor).is_err());
    }
}
