//! Zero-dependency W3C WebAuthn JSON and base64url helpers shared across
//! Android, Apple, and Web passkey backends.

use crate::passkeys::{PasskeyAssertionResponse, PasskeyError, PasskeyRegistrationResponse};

/// Parsed subset of W3C `PublicKeyCredentialCreationOptionsJSON` required by
/// native authenticators (such as Apple AuthenticationServices and WebAuthn).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedRegistrationOptions {
    /// Relying party domain identifier (e.g. `"telegram.org"`).
    pub rp_id: String,
    /// Decoded challenge bytes.
    pub challenge: Vec<u8>,
    /// Decoded user identifier bytes.
    pub user_id: Vec<u8>,
    /// Account name displayed in the platform passkey sheet.
    pub user_name: String,
    /// Optional human-readable display name.
    pub user_display_name: Option<String>,
    /// Decoded credential IDs that should be excluded from creation.
    pub exclude_credential_ids: Vec<Vec<u8>>,
}

/// Parsed subset of W3C `PublicKeyCredentialRequestOptionsJSON` required by
/// native authenticators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedAssertionOptions {
    /// Relying party domain identifier (e.g. `"telegram.org"`).
    pub rp_id: String,
    /// Decoded challenge bytes.
    pub challenge: Vec<u8>,
    /// Optional list of allowed credential IDs.
    pub allow_credential_ids: Vec<Vec<u8>>,
}

/// Encodes `bytes` using unpadded URL-safe Base64 (RFC 4648 §5).
pub fn base64url_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        }
    }
    out
}

/// Decodes unpadded or padded URL-safe or standard Base64 text into raw bytes.
pub fn base64url_decode(input: &str) -> Result<Vec<u8>, PasskeyError> {
    let trimmed = input.trim().trim_end_matches('=');
    let mut values = Vec::with_capacity(trimmed.len());
    for byte in trimmed.bytes() {
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => {
                return Err(PasskeyError::InvalidOptions(
                    "invalid base64url character".to_owned(),
                ));
            }
        };
        values.push(val);
    }
    if values.len() % 4 == 1 {
        return Err(PasskeyError::InvalidOptions(
            "invalid base64url length".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity((values.len() * 3) / 4);
    for chunk in values.chunks(4) {
        let v0 = u32::from(chunk[0]);
        let v1 = u32::from(chunk[1]);
        out.push(((v0 << 2) | (v1 >> 4)) as u8);
        if let Some(&v2) = chunk.get(2) {
            let v2 = u32::from(v2);
            out.push((((v1 & 0x0F) << 4) | (v2 >> 2)) as u8);
            if let Some(&v3) = chunk.get(3) {
                out.push((((v2 & 0x03) << 6) | u32::from(v3)) as u8);
            }
        }
    }
    Ok(out)
}

pub(crate) fn validate_options_json(options_json: &str) -> Result<(), PasskeyError> {
    let value = parse_json(options_json)?;
    if !matches!(value, JsonValue::Object(_)) {
        return Err(PasskeyError::InvalidOptions(
            "options must be a JSON object".to_owned(),
        ));
    }
    Ok(())
}

/// Parses W3C `PublicKeyCredentialCreationOptionsJSON` (either top-level or
/// wrapped inside a `{"publicKey": { ... }}` envelope).
pub fn parse_registration_options(
    options_json: &str,
) -> Result<ParsedRegistrationOptions, PasskeyError> {
    let root = parse_json(options_json)?;
    let pk = root.field("publicKey").unwrap_or(&root);
    let rp_id = pk
        .field("rp")
        .and_then(|rp| rp.field("id"))
        .and_then(JsonValue::as_str)
        .or_else(|| pk.field("rpId").and_then(JsonValue::as_str))
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| PasskeyError::InvalidOptions("missing rp.id".to_owned()))?
        .to_owned();
    let challenge_b64 = pk
        .field("challenge")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| PasskeyError::InvalidOptions("missing challenge".to_owned()))?;
    let challenge = base64url_decode(challenge_b64)?;
    let user = pk
        .field("user")
        .ok_or_else(|| PasskeyError::InvalidOptions("missing user object".to_owned()))?;
    let user_id_b64 = user
        .field("id")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| PasskeyError::InvalidOptions("missing user.id".to_owned()))?;
    let user_id = base64url_decode(user_id_b64)?;
    let user_name = user
        .field("name")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| user.field("displayName").and_then(JsonValue::as_str))
        .unwrap_or("Account")
        .to_owned();
    let user_display_name = user
        .field("displayName")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let exclude_credential_ids = extract_credential_id_list(pk.field("excludeCredentials"));
    Ok(ParsedRegistrationOptions {
        rp_id,
        challenge,
        user_id,
        user_name,
        user_display_name,
        exclude_credential_ids,
    })
}

/// Parses W3C `PublicKeyCredentialRequestOptionsJSON` (either top-level or
/// wrapped inside a `{"publicKey": { ... }}` envelope).
pub fn parse_assertion_options(options_json: &str) -> Result<ParsedAssertionOptions, PasskeyError> {
    let root = parse_json(options_json)?;
    let pk = root.field("publicKey").unwrap_or(&root);
    let rp_id = pk
        .field("rpId")
        .and_then(JsonValue::as_str)
        .or_else(|| {
            pk.field("rp")
                .and_then(|rp| rp.field("id"))
                .and_then(JsonValue::as_str)
        })
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| PasskeyError::InvalidOptions("missing rpId".to_owned()))?
        .to_owned();
    let challenge_b64 = pk
        .field("challenge")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| PasskeyError::InvalidOptions("missing challenge".to_owned()))?;
    let challenge = base64url_decode(challenge_b64)?;
    let allow_credential_ids = extract_credential_id_list(pk.field("allowCredentials"));
    Ok(ParsedAssertionOptions {
        rp_id,
        challenge,
        allow_credential_ids,
    })
}

fn parse_common_response_fields<'a>(
    root: &'a JsonValue,
    kind: &str,
) -> Result<(String, Vec<u8>, &'a JsonValue, String), PasskeyError> {
    let id = root
        .field("id")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| PasskeyError::Failed(format!("{kind} response missing id")))?
        .to_owned();
    let raw_id_b64 = root
        .field("rawId")
        .and_then(JsonValue::as_str)
        .unwrap_or(&id);
    let raw_id = base64url_decode(raw_id_b64)?;
    let response = root
        .field("response")
        .ok_or_else(|| PasskeyError::Failed(format!("{kind} response missing response")))?;
    let client_data_bytes = decode_required_b64_field(response, "clientDataJSON", kind)?;
    let client_data_json = String::from_utf8(client_data_bytes)
        .map_err(|_| PasskeyError::Failed(format!("{kind} clientDataJSON is not valid UTF-8")))?;
    Ok((id, raw_id, response, client_data_json))
}

fn decode_required_b64_field(
    object: &JsonValue,
    field: &str,
    kind: &str,
) -> Result<Vec<u8>, PasskeyError> {
    let encoded = object
        .field(field)
        .and_then(JsonValue::as_str)
        .ok_or_else(|| PasskeyError::Failed(format!("{kind} response missing {field}")))?;
    base64url_decode(encoded)
}

/// Parses a W3C `RegistrationResponseJSON` payload (returned by Android
/// Credential Manager or JSON-serialized WebAuthn responses).
pub fn parse_registration_response_json(
    response_json: &str,
) -> Result<PasskeyRegistrationResponse, PasskeyError> {
    let root = parse_json(response_json)?;
    let (id, raw_id, response, client_data_json) =
        parse_common_response_fields(&root, "registration")?;
    let attestation_object =
        decode_required_b64_field(response, "attestationObject", "registration")?;
    Ok(PasskeyRegistrationResponse {
        id,
        raw_id,
        client_data_json,
        attestation_object,
    })
}

/// Parses a W3C `AuthenticationResponseJSON` payload (returned by Android
/// Credential Manager or JSON-serialized WebAuthn responses).
pub fn parse_assertion_response_json(
    response_json: &str,
) -> Result<PasskeyAssertionResponse, PasskeyError> {
    let root = parse_json(response_json)?;
    let (id, raw_id, response, client_data_json) =
        parse_common_response_fields(&root, "assertion")?;
    let authenticator_data = decode_required_b64_field(response, "authenticatorData", "assertion")?;
    let signature = decode_required_b64_field(response, "signature", "assertion")?;
    let user_handle = match response.field("userHandle").and_then(JsonValue::as_str) {
        Some(encoded) if !encoded.is_empty() => base64url_decode(encoded)?,
        _ => Vec::new(),
    };
    Ok(PasskeyAssertionResponse {
        id,
        raw_id,
        client_data_json,
        authenticator_data,
        signature,
        user_handle,
    })
}

fn extract_credential_id_list(value: Option<&JsonValue>) -> Vec<Vec<u8>> {
    let Some(JsonValue::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| item.field("id").and_then(JsonValue::as_str))
        .filter_map(|id| base64url_decode(id).ok())
        .filter(|bytes| !bytes.is_empty())
        .collect()
}

// Minimal recursive-descent JSON parser for WebAuthn payloads so
// `cranpose-services` stays zero-dependency on CranOS and Web builds.
enum JsonValue {
    Null,
    Bool,
    Number,
    String(String),
    Array(Vec<Self>),
    Object(Vec<(String, Self)>),
}

impl JsonValue {
    fn field(&self, key: &str) -> Option<&Self> {
        let Self::Object(entries) = self else {
            return None;
        };
        entries.iter().find_map(|(k, v)| (k == key).then_some(v))
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

fn parse_json(input: &str) -> Result<JsonValue, PasskeyError> {
    let mut parser = JsonParser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(PasskeyError::InvalidOptions(
            "trailing tokens in JSON".to_owned(),
        ));
    }
    Ok(val)
}

impl JsonParser<'_> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, PasskeyError> {
        if depth > 64 {
            return Err(PasskeyError::InvalidOptions(
                "JSON nesting depth exceeded".to_owned(),
            ));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(depth + 1),
            Some(b'[') => self.parse_array(depth + 1),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') => self.expect_literal(b"true", JsonValue::Bool),
            Some(b'f') => self.expect_literal(b"false", JsonValue::Bool),
            Some(b'n') => self.expect_literal(b"null", JsonValue::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            _ => Err(PasskeyError::InvalidOptions(
                "unexpected JSON token".to_owned(),
            )),
        }
    }

    fn expect_literal(
        &mut self,
        expected: &[u8],
        value: JsonValue,
    ) -> Result<JsonValue, PasskeyError> {
        if self.bytes.get(self.pos..self.pos + expected.len()) == Some(expected) {
            self.pos += expected.len();
            Ok(value)
        } else {
            Err(PasskeyError::InvalidOptions(
                "invalid JSON literal".to_owned(),
            ))
        }
    }

    fn parse_number(&mut self) -> Result<JsonValue, PasskeyError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if self.pos == start {
            return Err(PasskeyError::InvalidOptions(
                "invalid JSON number".to_owned(),
            ));
        }
        Ok(JsonValue::Number)
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, PasskeyError> {
        self.pos += 1;
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(PasskeyError::InvalidOptions(
                    "expected ':' in JSON object".to_owned(),
                ));
            }
            self.pos += 1;
            let value = self.parse_value(depth)?;
            entries.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(entries));
                }
                _ => {
                    return Err(PasskeyError::InvalidOptions(
                        "expected ',' or '}' in JSON object".to_owned(),
                    ));
                }
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, PasskeyError> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => {
                    return Err(PasskeyError::InvalidOptions(
                        "expected ',' or ']' in JSON array".to_owned(),
                    ));
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, PasskeyError> {
        if self.peek() != Some(b'"') {
            return Err(PasskeyError::InvalidOptions(
                "expected JSON string".to_owned(),
            ));
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => self.parse_escape(&mut out)?,
                0x00..=0x1F => {
                    return Err(PasskeyError::InvalidOptions(
                        "control character in JSON string".to_owned(),
                    ));
                }
                _ => {
                    let start = self.pos - 1;
                    let rest = std::str::from_utf8(&self.bytes[start..]).map_err(|_| {
                        PasskeyError::InvalidOptions("invalid UTF-8 in JSON string".to_owned())
                    })?;
                    let ch = rest.chars().next().ok_or_else(|| {
                        PasskeyError::InvalidOptions("truncated UTF-8".to_owned())
                    })?;
                    out.push(ch);
                    self.pos = start + ch.len_utf8();
                }
            }
        }
        Err(PasskeyError::InvalidOptions(
            "unterminated JSON string".to_owned(),
        ))
    }

    fn parse_escape(&mut self, out: &mut String) -> Result<(), PasskeyError> {
        let Some(&esc) = self.bytes.get(self.pos) else {
            return Err(PasskeyError::InvalidOptions(
                "truncated JSON escape".to_owned(),
            ));
        };
        self.pos += 1;
        match esc {
            b'"' => out.push('"'),
            b'\\' => out.push('\\'),
            b'/' => out.push('/'),
            b'b' => out.push('\u{0008}'),
            b'f' => out.push('\u{000C}'),
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b't' => out.push('\t'),
            b'u' => {
                let code = self.parse_hex4()?;
                let ch = if (0xD800..=0xDBFF).contains(&code) {
                    if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                        return Err(PasskeyError::InvalidOptions(
                            "unpaired UTF-16 surrogate".to_owned(),
                        ));
                    }
                    self.pos += 2;
                    let low = self.parse_hex4()?;
                    if !(0xDC00..=0xDFFF).contains(&low) {
                        return Err(PasskeyError::InvalidOptions(
                            "invalid UTF-16 low surrogate".to_owned(),
                        ));
                    }
                    let cp =
                        0x1_0000 + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                    char::from_u32(cp).ok_or_else(|| {
                        PasskeyError::InvalidOptions("invalid unicode scalar".to_owned())
                    })?
                } else {
                    char::from_u32(u32::from(code)).ok_or_else(|| {
                        PasskeyError::InvalidOptions("invalid unicode scalar".to_owned())
                    })?
                };
                out.push(ch);
            }
            _ => {
                return Err(PasskeyError::InvalidOptions(
                    "invalid JSON escape sequence".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn parse_hex4(&mut self) -> Result<u16, PasskeyError> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| PasskeyError::InvalidOptions("truncated unicode escape".to_owned()))?;
        self.pos += 4;
        let text = std::str::from_utf8(slice)
            .map_err(|_| PasskeyError::InvalidOptions("invalid unicode escape".to_owned()))?;
        u16::from_str_radix(text, 16)
            .map_err(|_| PasskeyError::InvalidOptions("invalid unicode hex".to_owned()))
    }
}
