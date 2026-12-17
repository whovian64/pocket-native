//! NASC, the server a 3DS asks to log in, for the friends server or a game's
//! own, and that answers with that server's address and a token for it.
//! Plain HTTP only for now; the address is ZAKURO_NASC, like
//! http://127.0.0.1:8080/ac.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    pub returncd: u32,
    pub locator: Option<(String, u16)>,
    pub token: String,
    pub datetime: String,
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789.-";

/// base64 as NASC has it, with . - * where the usual has + / =.
pub fn encode(data: &[u8]) -> String {
    let mut text = String::new();
    for chunk in data.chunks(3) {
        let bits = chunk.iter().enumerate().fold(0u32, |bits, (index, &byte)| bits | (byte as u32) << (16 - index * 8));
        for index in 0..4 {
            text.push(if index <= chunk.len() { ALPHABET[(bits >> (18 - index * 6)) as usize & 63] as char } else { '*' });
        }
    }
    text
}

pub fn decode(text: &str) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for byte in text.bytes().filter(|&byte| byte != b'*' && byte != b'=') {
        let value = match byte {
            b'+' => 62,
            b'/' => 63,
            _ => ALPHABET.iter().position(|&known| known == byte)? as u32,
        };
        bits = bits << 6 | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            data.push((bits >> count) as u8);
        }
    }
    Some(data)
}

/// the form a console sends, its values encoded.
pub fn form(fields: &[(&str, Vec<u8>)]) -> String {
    fields.iter().map(|(name, value)| format!("{name}={}", encode(value))).collect::<Vec<_>>().join("&")
}

/// the fields of an answer, decoded.
pub fn answer(body: &str) -> Answer {
    let mut answer = Answer::default();
    for (name, value) in body.trim().split('&').filter_map(|field| field.split_once('=')) {
        let value = String::from_utf8_lossy(&decode(value).unwrap_or_default()).into_owned();
        match name {
            "returncd" => answer.returncd = value.trim().parse().unwrap_or(0),
            "locator" => answer.locator = value.rsplit_once(':').and_then(|(host, port)| Some((host.to_owned(), port.parse().ok()?))),
            "token" => answer.token = value,
            "datetime" => answer.datetime = value,
            _ => {}
        }
    }
    answer
}

/// posts the fields to the server at url and reads its answer.
pub fn login(url: &str, fields: &[(&str, Vec<u8>)]) -> Result<Answer, String> {
    let rest = url.strip_prefix("http://").ok_or_else(|| format!("{url}: only http:// for now"))?;
    let (host, path) = rest.split_once('/').map_or((rest, "/"), |(host, path)| (host, path));
    let with_port = if host.contains(':') { host.to_owned() } else { format!("{host}:80") };
    let address = with_port.to_socket_addrs().map_err(|error| error.to_string())?.next().ok_or("no address")?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).map_err(|error| error.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|error| error.to_string())?;
    let body = form(fields);
    let request = format!(
        "POST /{} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: CTR FPD/000B\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        path.trim_start_matches('/'),
        body.len()
    );
    stream.write_all(request.as_bytes()).map_err(|error| error.to_string())?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).map_err(|error| error.to_string())?;
    let reply = String::from_utf8_lossy(&reply);
    let (head, body) = reply.split_once("\r\n\r\n").ok_or("no answer")?;
    let status: u32 = head.split_whitespace().nth(1).and_then(|status| status.parse().ok()).unwrap_or(0);
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    Ok(answer(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_back() {
        for text in ["", "L", "LO", "LOG", "LOGIN", "127.0.0.1:60000"] {
            assert_eq!(decode(&encode(text.as_bytes())).unwrap(), text.as_bytes());
        }
        assert_eq!(encode(b"001"), "MDAx");
        assert_eq!(encode(b"0"), "MA**");
        let read = answer("locator=MTI3LjAuMC4xOjYwMDAw&retry=MA**&returncd=MDAx&token=dG9rZW4*&datetime=MjAyNjEyMTcxMjAwMDA*");
        assert_eq!(read.returncd, 1);
        assert_eq!(read.locator, Some(("127.0.0.1".into(), 60000)));
        assert_eq!(read.token, "token");
    }
}
