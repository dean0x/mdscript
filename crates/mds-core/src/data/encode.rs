//! Placement encoders and value-to-text of network data requests, and the request body.
//!
//! [`expand`] is the one path from a template and its reference values to request text,
//! for every value source. The place of each reference comes from the literal template
//! text, never from the expanded text, and each value is inserted once and never scanned
//! again. [`request_body`] is the one path from a body template to body bytes: a mapping
//! body goes through the JSON serializer once, so no text builds JSON and no text is
//! parsed again.

use std::borrow::Cow;
use std::io;

use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};

use super::decl::{BodyNode, BodyTemplate};
use super::refs::{pieces, Piece};
use crate::error::{data_location, MdsError};
use crate::evaluator::budget::{MemBudget, Part};
use crate::limits::{MAX_HEADER_VALUE_BYTES, MAX_REQUEST_BODY_BYTES, MAX_URL_BYTES};
use crate::value::Value;

/// The largest integer up to which an `f64` holds every integer exactly: 2^53.
pub(crate) const MAX_EXACT_INTEGER_U64: u64 = 1 << 53;
pub(crate) const MAX_EXACT_INTEGER: f64 = MAX_EXACT_INTEGER_U64 as f64;

/// Where a reference value goes in a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    /// One URL path segment, before the first literal `?`.
    PathSegment,
    /// A query key or value, after the first literal `?`.
    Query,
    HeaderValue,
    /// Text of a body leaf with text around its references, or with more than one.
    BodyText,
}

impl Placement {
    fn noun(self) -> &'static str {
        match self {
            Placement::PathSegment => "a URL path segment",
            Placement::Query => "a URL query",
            Placement::HeaderValue => "a header value",
            Placement::BodyText => "text in a request body",
        }
    }
}

/// The request text that a template fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Url,
    Header,
    /// Body text, with room for at most this many more bytes of the body.
    Body(usize),
}

/// The declaration site of a template, for messages.
#[derive(Clone, Copy)]
pub(crate) struct FieldLabel<'a> {
    /// Project-relative label of the declaring module.
    pub(crate) module: &'a str,
    pub(crate) entry: &'a str,
    /// The request field: `url` or a header name.
    pub(crate) field: &'a str,
}

/// Why an encoder refused a value. The reason is fixed text and never holds the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EncodeRefusal {
    EmptySegment,
    DotSegment,
    HeaderByte,
}

impl EncodeRefusal {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            EncodeRefusal::EmptySegment => {
                "a reference cannot fill a URL path segment with empty text"
            }
            EncodeRefusal::DotSegment => {
                "a reference cannot fill a URL path segment with `.` or `..`"
            }
            EncodeRefusal::HeaderByte => {
                "a header value can contain only visible ASCII characters and spaces"
            }
        }
    }
}

/// The text of a reference value: a string as it is, `true` or `false`, or an integer
/// with no fraction and an absolute value of at most 2^53. Every other value fails with
/// `mds::type_error`.
#[must_use = "a value can have a type that the request does not take"]
pub(crate) fn scalar_text<'v>(
    value: &'v Value,
    placement: Placement,
    label: FieldLabel<'_>,
) -> Result<Cow<'v, str>, MdsError> {
    let got = match value {
        Value::String(text) => return Ok(Cow::Borrowed(text)),
        Value::Boolean(true) => return Ok(Cow::Borrowed("true")),
        Value::Boolean(false) => return Ok(Cow::Borrowed("false")),
        Value::Number(number) if is_exact_integer(*number) => {
            // An exact integer of at most 2^53 converts to `i64` with no loss.
            return Ok(Cow::Owned((*number as i64).to_string()));
        }
        Value::Number(_) => "a number that is not such an integer",
        Value::Null => "null",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    };
    Err(MdsError::data_type_error(
        label.module,
        label.entry,
        label.field,
        &format!(
            "{} takes a string, a boolean or an exact integer up to 2^53, not {got}",
            placement.noun()
        ),
    ))
}

fn is_exact_integer(number: f64) -> bool {
    number.is_finite() && number.fract() == 0.0 && number.abs() <= MAX_EXACT_INTEGER
}

/// Encode a value for one URL path segment. Every byte outside the RFC 3986 unreserved
/// set is percent-encoded, so a value can not add a segment. Empty text, `.` and `..`
/// are refused.
#[must_use = "a path segment value can be refused"]
pub(crate) fn encode_path_segment(text: &str) -> Result<String, EncodeRefusal> {
    match text {
        "" => Err(EncodeRefusal::EmptySegment),
        "." | ".." => Err(EncodeRefusal::DotSegment),
        _ => Ok(percent_encode(text)),
    }
}

/// Encode a value for a query key or value: the byte rule of [`encode_path_segment`], so
/// `&`, `=`, `+` and `#` can not add or cut parameters.
#[must_use]
pub(crate) fn encode_query(text: &str) -> String {
    percent_encode(text)
}

/// Check header text: bytes 0x20 to 0x7E only. Other text is refused, never encoded.
#[must_use = "header text can be refused"]
pub(crate) fn check_header_value(text: &str) -> Result<(), EncodeRefusal> {
    if text.bytes().all(|byte| matches!(byte, 0x20..=0x7e)) {
        Ok(())
    } else {
        Err(EncodeRefusal::HeaderByte)
    }
}

fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(hex_digit(byte >> 4));
            out.push(hex_digit(byte & 0x0f));
        }
    }
    out
}

/// The upper-case hex digit of a value from 0 to 15.
fn hex_digit(nibble: u8) -> char {
    char::from(if nibble < 10 {
        b'0' + nibble
    } else {
        b'A' + (nibble - 10)
    })
}

/// Expand `template` for `target` in one pass over its original text. `lookup` gives the
/// value of each reference path, whatever its source. A URL that would grow past
/// `MAX_URL_BYTES`, or a header value past `MAX_HEADER_VALUE_BYTES`, fails with
/// `mds::resource_limit` before the append.
#[must_use = "expansion can fail"]
pub(crate) fn expand<'v>(
    template: &str,
    target: Target,
    label: FieldLabel<'_>,
    lookup: &mut dyn FnMut(&str) -> Result<&'v Value, MdsError>,
) -> Result<String, MdsError> {
    let mut writer = Writer::new(target);
    for piece in pieces(template) {
        let piece = piece.map_err(|reason| label.data_error(reason))?;
        let written = match piece {
            Piece::Literal(text) => writer.literal(text),
            Piece::Reference(path) => {
                let text = scalar_text(lookup(path)?, writer.placement, label)?;
                writer.value(&text)
            }
        };
        written.map_err(|fault| label.fault(fault))?;
    }
    Ok(writer.finish())
}

impl FieldLabel<'_> {
    fn data_error(self, reason: &str) -> MdsError {
        MdsError::data(
            self.module,
            Some(self.entry),
            Some(self.field),
            reason,
            None,
        )
    }

    fn fault(self, fault: Fault) -> MdsError {
        match fault {
            Fault::Refused(refusal) => self.data_error(refusal.reason()),
            Fault::UrlTooLong => self.limit("URL", MAX_URL_BYTES),
            Fault::HeaderTooLong => self.limit("header value", MAX_HEADER_VALUE_BYTES),
            Fault::BodyTooLong => self.body_limit(),
        }
    }

    fn body_limit(self) -> MdsError {
        self.limit("request body", MAX_REQUEST_BODY_BYTES)
    }

    pub(crate) fn limit(self, what: &str, max: usize) -> MdsError {
        MdsError::resource_limit(format!(
            "{}: {what} exceeds the maximum length of {max} bytes",
            data_location(self.module, Some(self.entry), Some(self.field))
        ))
    }
}

enum Fault {
    Refused(EncodeRefusal),
    UrlTooLong,
    HeaderTooLong,
    BodyTooLong,
}

impl From<EncodeRefusal> for Fault {
    fn from(refusal: EncodeRefusal) -> Self {
        Fault::Refused(refusal)
    }
}

struct Writer {
    out: String,
    /// The placement of the next reference.
    placement: Placement,
    /// The most bytes that `out` can hold.
    max: usize,
}

impl Writer {
    fn new(target: Target) -> Self {
        let (placement, max) = match target {
            Target::Url => (Placement::PathSegment, MAX_URL_BYTES),
            Target::Header => (Placement::HeaderValue, MAX_HEADER_VALUE_BYTES),
            Target::Body(room) => (Placement::BodyText, room),
        };
        Self {
            out: String::new(),
            placement,
            max,
        }
    }

    /// Write literal template text. `\{{` writes `{{`. In a URL, the first literal `?`
    /// starts the query.
    fn literal(&mut self, text: &str) -> Result<(), Fault> {
        let text = if text.contains("\\{{") {
            Cow::Owned(text.replace("\\{{", "{{"))
        } else {
            Cow::Borrowed(text)
        };
        match self.placement {
            Placement::HeaderValue => check_header_value(&text)?,
            Placement::PathSegment if text.contains('?') => self.placement = Placement::Query,
            Placement::PathSegment | Placement::Query | Placement::BodyText => {}
        }
        self.push(&text)
    }

    /// Write the text of one reference value with the encoder of its placement.
    fn value(&mut self, text: &str) -> Result<(), Fault> {
        match self.placement {
            Placement::PathSegment => {
                // Encoding never makes text shorter: check the raw length before the work.
                self.room_for(text.len())?;
                self.push(&encode_path_segment(text)?)
            }
            Placement::Query => {
                self.room_for(text.len())?;
                self.push(&encode_query(text))
            }
            Placement::HeaderValue => {
                check_header_value(text)?;
                self.push(text)
            }
            // The serializer escapes body text, so it goes in as it is.
            Placement::BodyText => self.push(text),
        }
    }

    fn finish(self) -> String {
        self.out
    }

    fn push(&mut self, text: &str) -> Result<(), Fault> {
        self.room_for(text.len())?;
        self.out.push_str(text);
        Ok(())
    }

    /// A URL holds at most `MAX_URL_BYTES`, a header value `MAX_HEADER_VALUE_BYTES`, and
    /// body text the room that the body has left.
    fn room_for(&self, bytes: usize) -> Result<(), Fault> {
        let fault = match self.placement {
            Placement::HeaderValue => Fault::HeaderTooLong,
            Placement::PathSegment | Placement::Query => Fault::UrlTooLong,
            Placement::BodyText => Fault::BodyTooLong,
        };
        if self.out.len().saturating_add(bytes) > self.max {
            Err(fault)
        } else {
            Ok(())
        }
    }
}

/// The bytes of a request body, at most `MAX_REQUEST_BODY_BYTES`.
///
/// A string body gives its literal text, with `\{{` as `{{`. A mapping body gives the
/// JSON text of one value tree, with each map in declaration order. A leaf that is
/// exactly one reference takes the value with its type: a string is a JSON string, an
/// exact integer up to 2^53 a JSON integer, another finite number a JSON number in
/// decimal notation, and a boolean and null keep their type. An array, an object or a
/// number that is not finite fails with `mds::type_error`. A leaf with other text becomes
/// one JSON string through the text rule of [`scalar_text`], with no percent-encoding:
/// the serializer escapes each character.
///
/// The serializer writes the tree once into a buffer that refuses the byte past the cap,
/// so the cap binds during the write and no buffer grows past it. Text past the room of
/// the body fails before it is kept, because its JSON text is at least as long.
#[must_use = "a body can be refused"]
pub(crate) fn request_body<'a>(
    body: &'a BodyTemplate,
    label: FieldLabel<'_>,
    mem: &mut MemBudget,
    lookup: &mut dyn FnMut(&str) -> Result<&'a Value, MdsError>,
) -> Result<Vec<u8>, MdsError> {
    match body {
        BodyTemplate::Text(text) => {
            // The writer can grow its buffer to twice the text, and `\{{` only shortens it.
            mem.charge(Part::Temp, text.len().checked_mul(2))?;
            let target = Target::Body(MAX_REQUEST_BODY_BYTES);
            let text = expand(text, target, label, &mut |_| {
                Err(label.data_error("a string body cannot contain references"))
            })?;
            Ok(text.into_bytes())
        }
        BodyTemplate::Json(tree) => json_body(tree, label, mem, lookup),
    }
}

fn json_body<'a>(
    tree: &'a BodyNode,
    label: FieldLabel<'_>,
    mem: &mut MemBudget,
    lookup: &mut dyn FnMut(&str) -> Result<&'a Value, MdsError>,
) -> Result<Vec<u8>, MdsError> {
    // Leaf text holds at most the cap and can grow its buffers to twice that; the output
    // holds at most the cap.
    mem.charge(Part::Temp, MAX_REQUEST_BODY_BYTES.checked_mul(3))?;
    let mut leaves = Leaves {
        label,
        lookup,
        room: MAX_REQUEST_BODY_BYTES,
    };
    let json = leaves.node(tree, mem)?;
    let mut out = CappedBuffer::default();
    let written = json.serialize(&mut serde_json::Serializer::with_formatter(
        &mut out,
        BodyFormatter,
    ));
    match written {
        Ok(()) => Ok(out.bytes),
        Err(_) if out.full => Err(label.body_limit()),
        Err(_) => Err(MdsError::internal()),
    }
}

/// One JSON value of a body, with the text of its template and of its values borrowed.
enum Json<'a> {
    Map(Vec<(&'a str, Json<'a>)>),
    List(Vec<Json<'a>>),
    Text(Cow<'a, str>),
    Integer(i64),
    /// A finite number that is not an exact integer up to 2^53.
    Float(f64),
    Bool(bool),
    Null,
}

impl Json<'_> {
    fn number(number: f64) -> Self {
        if is_exact_integer(number) {
            // An exact integer of at most 2^53 converts to `i64` with no loss.
            Json::Integer(number as i64)
        } else {
            Json::Float(number)
        }
    }
}

impl Serialize for Json<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Json::Map(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
            Json::List(items) => {
                let mut list = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    list.serialize_element(item)?;
                }
                list.end()
            }
            Json::Text(text) => serializer.serialize_str(text),
            Json::Integer(number) => serializer.serialize_i64(*number),
            Json::Float(number) => serializer.serialize_f64(*number),
            Json::Bool(flag) => serializer.serialize_bool(*flag),
            Json::Null => serializer.serialize_unit(),
        }
    }
}

/// The walk from a body tree to its JSON value. The tree depth is bounded by
/// `MAX_VALUE_DEPTH` at declaration.
struct Leaves<'l, 'a, 'f> {
    label: FieldLabel<'l>,
    lookup: &'f mut dyn FnMut(&str) -> Result<&'a Value, MdsError>,
    /// The text bytes that the body can still take.
    room: usize,
}

impl<'a> Leaves<'_, 'a, '_> {
    fn node(&mut self, node: &'a BodyNode, mem: &mut MemBudget) -> Result<Json<'a>, MdsError> {
        // Each slot, and the first buffer of the text that it can hold.
        let slot = 2 * size_of::<(&str, Json<'_>)>();
        Ok(match node {
            BodyNode::Map(entries) => {
                mem.charge(Part::Temp, entries.len().checked_mul(slot))?;
                let mut kept = Vec::with_capacity(entries.len());
                for (key, value) in entries {
                    self.take(key.len())?;
                    kept.push((key.as_str(), self.node(value, mem)?));
                }
                Json::Map(kept)
            }
            BodyNode::List(items) => {
                mem.charge(Part::Temp, items.len().checked_mul(slot))?;
                let mut kept = Vec::with_capacity(items.len());
                for item in items {
                    kept.push(self.node(item, mem)?);
                }
                Json::List(kept)
            }
            BodyNode::Text(text) => self.text(text)?,
            BodyNode::Number(number) => Json::number(*number),
            BodyNode::Bool(flag) => Json::Bool(*flag),
            BodyNode::Null => Json::Null,
        })
    }

    fn text(&mut self, text: &'a str) -> Result<Json<'a>, MdsError> {
        let mut parts = pieces(text);
        if let (Some(Ok(Piece::Reference(path))), None) = (parts.next(), parts.next()) {
            return self.whole(path);
        }
        if !text.contains("{{") {
            self.take(text.len())?;
            return Ok(Json::Text(Cow::Borrowed(text)));
        }
        let text = expand(text, Target::Body(self.room), self.label, &mut *self.lookup)?;
        self.take(text.len())?;
        Ok(Json::Text(Cow::Owned(text)))
    }

    /// The value of a leaf that is exactly one reference, with its type.
    fn whole(&mut self, path: &str) -> Result<Json<'a>, MdsError> {
        let got = match (self.lookup)(path)? {
            Value::String(text) => {
                self.take(text.len())?;
                return Ok(Json::Text(Cow::Borrowed(text.as_str())));
            }
            Value::Number(number) if number.is_finite() => return Ok(Json::number(*number)),
            Value::Boolean(flag) => return Ok(Json::Bool(*flag)),
            Value::Null => return Ok(Json::Null),
            Value::Number(_) => "a number that is not finite",
            Value::Array(_) => "an array",
            Value::Object(_) => "an object",
        };
        let label = self.label;
        Err(MdsError::data_type_error(
            label.module,
            label.entry,
            label.field,
            &format!("a body value takes a string, a finite number, a boolean or null, not {got}"),
        ))
    }

    /// Count `bytes` of text against the room of the body.
    fn take(&mut self, bytes: usize) -> Result<(), MdsError> {
        match self.room.checked_sub(bytes) {
            Some(left) => {
                self.room = left;
                Ok(())
            }
            None => Err(self.label.body_limit()),
        }
    }
}

/// The output of the body serializer. It refuses the write that would pass
/// `MAX_REQUEST_BODY_BYTES`, so its buffer never grows past the cap.
#[derive(Default)]
struct CappedBuffer {
    bytes: Vec<u8>,
    /// A write was refused at the cap.
    full: bool,
}

impl io::Write for CappedBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let Some(len) = self
            .bytes
            .len()
            .checked_add(buf.len())
            .filter(|len| *len <= MAX_REQUEST_BODY_BYTES)
        else {
            self.full = true;
            return Err(io::ErrorKind::Other.into());
        };
        if len > self.bytes.capacity() {
            let grown = self
                .bytes
                .capacity()
                .saturating_mul(2)
                .max(len)
                .min(MAX_REQUEST_BODY_BYTES);
            self.bytes
                .reserve_exact(grown.saturating_sub(self.bytes.len()));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The compact JSON form. A number that is not an exact integer is written with the
/// decimal text rule of `Value`, with no exponent, so the body needs no second number
/// formatter in the build. A number that is not finite is refused.
struct BodyFormatter;

impl serde_json::ser::Formatter for BodyFormatter {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        if value.is_finite() {
            write!(writer, "{value}")
        } else {
            Err(io::ErrorKind::InvalidData.into())
        }
    }
}
