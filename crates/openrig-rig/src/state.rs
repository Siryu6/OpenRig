//! Plugin states carried by a rig (`preset.chain.states`): what an LV2
//! plugin keeps besides its controls, as Turtle written by lilv. A state
//! may refer to files; in a rig they must sit under [`STATE_ROOT`], which
//! a reader maps to its own data directory, with a safe relative path.

use crate::path::is_safe_relative_path;

/// Where the data directory stands in the file URIs of a state
pub const STATE_ROOT: &str = "/openrig-data/";

const FILE_PREFIX: &str = "file://";

/// Why a state cannot travel in a rig
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StateError {
    /// A file URI outside [`STATE_ROOT`], or whose path is not a safe
    /// relative one
    #[error("refers to a file outside the data folder: {0}")]
    UnsafeFile(String),
    /// A relative IRI or one with escapes: what it resolves to cannot be
    /// told without a full Turtle reader
    #[error("has an IRI this reader cannot check: {0}")]
    UncheckedIri(String),
    /// A literal typed as a path (`^^atom:Path`): a path a reader cannot
    /// map to its data folder
    #[error("has a path written as text")]
    PathLiteral,
    /// A string or IRI not closed
    #[error("is not well-formed Turtle")]
    Malformed,
}

/// The files a state refers to, as paths relative to the data directory
/// (`models/Amp/a.nam`), in the order found; an error when one could not
/// be found again on another pedalboard, or could leave the data folder.
///
/// ```
/// use openrig_rig::state_files;
/// let ttl = "<urn:s> <urn:p:model> <file:///openrig-data/models/My%20Amp.nam> .";
/// assert_eq!(state_files(ttl).unwrap(), ["models/My Amp.nam"]);
/// assert!(state_files("<urn:s> <urn:p> <file:///etc/passwd> .").is_err());
/// ```
pub fn state_files(state: &str) -> Result<Vec<String>, StateError> {
    let mut files = Vec::new();
    for token in tokens(state)? {
        match token {
            Token::Iri(iri) => {
                if let Some(path) = file_path(iri)? {
                    files.push(path);
                }
            }
            Token::Datatype(datatype) => {
                let name = datatype.trim_end_matches('>');
                if name.ends_with(":Path") || name.ends_with("#Path") {
                    return Err(StateError::PathLiteral);
                }
            }
        }
    }
    Ok(files)
}

/// The path under [`STATE_ROOT`] of a file IRI; None for another scheme
fn file_path(iri: &str) -> Result<Option<String>, StateError> {
    if iri.contains('\\') {
        return Err(StateError::UncheckedIri(iri.into()));
    }
    let scheme_end = iri.find(':');
    let first_delimiter = iri.find(['/', '?', '#']);
    let has_scheme = match (scheme_end, first_delimiter) {
        (Some(colon), Some(delimiter)) => colon < delimiter && colon > 0,
        (Some(colon), None) => colon > 0,
        _ => false,
    };
    if !has_scheme {
        return Err(StateError::UncheckedIri(iri.into()));
    }
    let is_file = iri
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"));
    if !is_file {
        return Ok(None);
    }
    let unsafe_file = || StateError::UnsafeFile(iri.into());
    let path = iri.strip_prefix(FILE_PREFIX).ok_or_else(unsafe_file)?;
    let path = percent_decode(path).ok_or_else(unsafe_file)?;
    let rel = path.strip_prefix(STATE_ROOT).ok_or_else(unsafe_file)?;
    if !is_safe_relative_path(rel) {
        return Err(unsafe_file());
    }
    Ok(Some(rel.to_string()))
}

/// `%xx` escapes decoded; None when one is broken or the result is not
/// UTF-8
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

enum Token<'a> {
    /// What is between `<` and `>`
    Iri(&'a str),
    /// What follows `^^`, up to the next space or punctuation
    Datatype(&'a str),
}

/// The IRIs and literal datatypes of a Turtle text, strings and comments
/// skipped
fn tokens(text: &str) -> Result<Vec<Token<'_>>, StateError> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'"' | b'\'' => i = skip_string(bytes, i)?,
            b'#' => {
                while bytes.get(i).is_some_and(|&c| c != b'\n') {
                    i += 1;
                }
            }
            b'<' => {
                let end = bytes
                    .get(i + 1..)
                    .and_then(|rest| rest.iter().position(|&c| c == b'>'))
                    .ok_or(StateError::Malformed)?;
                let iri = text.get(i + 1..i + 1 + end).ok_or(StateError::Malformed)?;
                out.push(Token::Iri(iri));
                i += end + 2;
            }
            b'^' if bytes.get(i + 1) == Some(&b'^') => {
                let start = i + 2;
                let mut end = start;
                if bytes.get(end) == Some(&b'<') {
                    while bytes.get(end).is_some_and(|&c| c != b'>') {
                        end += 1;
                    }
                    end += 1;
                } else {
                    while bytes
                        .get(end)
                        .is_some_and(|&c| !c.is_ascii_whitespace() && !b";,)]".contains(&c))
                    {
                        end += 1;
                    }
                    // A final dot ends the statement
                    if end > start && bytes.get(end - 1) == Some(&b'.') {
                        end -= 1;
                    }
                }
                let datatype = text
                    .get(start..end.min(text.len()))
                    .ok_or(StateError::Malformed)?;
                out.push(Token::Datatype(datatype));
                // The IRI form is read again as an IRI, to be checked too
                i = if datatype.starts_with('<') {
                    start
                } else {
                    end
                };
            }
            _ => i += 1,
        }
    }
    Ok(out)
}

/// Index just after the string starting at `start` (short or long form,
/// with backslash escapes)
fn skip_string(bytes: &[u8], start: usize) -> Result<usize, StateError> {
    let quote = *bytes.get(start).ok_or(StateError::Malformed)?;
    let long = bytes.get(start + 1) == Some(&quote) && bytes.get(start + 2) == Some(&quote);
    let mut i = start + if long { 3 } else { 1 };
    loop {
        match bytes.get(i) {
            None => return Err(StateError::Malformed),
            Some(b'\\') => i += 2,
            Some(&c) if c == quote => {
                if !long {
                    return Ok(i + 1);
                }
                if bytes.get(i + 1) == Some(&quote) && bytes.get(i + 2) == Some(&quote) {
                    return Ok(i + 3);
                }
                i += 1;
            }
            Some(b'\n') if !long => return Err(StateError::Malformed),
            Some(_) => i += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As lilv writes it
    const STATE: &str = r#"@prefix atom: <http://lv2plug.in/ns/ext/atom#> .
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix state: <http://lv2plug.in/ns/ext/state#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

<urn:openrig:state>
	a <http://lv2plug.in/ns/ext/presets#Preset> ;
	lv2:appliesTo <http://two-play.com/plugins/toob-ml> ;
	state:state [
		<http://two-play.com/plugins/toob-ml#modelFile> <file:///openrig-data/models/Amps/Plexi%20%5B1%5D.nam> ;
		<urn:x:text> "a <file:///etc/passwd> in a string, \" escaped" ;
		<urn:x:long> """multi
line <not an iri>""" ;
		<urn:x:n> "3"^^xsd:int
	] .
"#;

    #[test]
    fn reads_the_files_of_a_lilv_state() {
        assert_eq!(state_files(STATE).unwrap(), ["models/Amps/Plexi [1].nam"]);
        assert_eq!(state_files("").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn refuses_what_could_leave_the_data_folder() {
        let with = |object: &str| format!("<urn:s> <urn:p> {object} .");
        for object in [
            "<file:///etc/passwd>",
            "<file:///openrig-data/../etc/passwd>",
            "<file:///openrig-data/models/%2e%2e/%2e%2e/x>",
            "<file:///openrig-data/>",
            "<file://host/openrig-data/a>",
            "<FILE:///home/me/a.wav>",
            "<file:///openrig-data/a%zz>",
        ] {
            assert!(
                matches!(state_files(&with(object)), Err(StateError::UnsafeFile(_))),
                "{object}"
            );
        }
        // Relative IRIs resolve against a base this reader does not follow
        for object in ["<passwd>", "<../x>", r"<file:///openrig-data/a\x2e>"] {
            assert!(
                matches!(state_files(&with(object)), Err(StateError::UncheckedIri(_))),
                "{object}"
            );
        }
        for object in [
            r#""/etc/passwd"^^atom:Path"#,
            r#""a.wav"^^<http://lv2plug.in/ns/ext/atom#Path>"#,
            r#""a.wav"^^a:Path."#,
        ] {
            assert_eq!(
                state_files(&with(object)),
                Err(StateError::PathLiteral),
                "{object}"
            );
        }
        assert_eq!(
            state_files("<urn:s> <urn:p> \"open"),
            Err(StateError::Malformed)
        );
        assert_eq!(state_files("<urn:s"), Err(StateError::Malformed));
    }
}
