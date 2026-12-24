//! The uploaded file of POST /api/apis/import, read as Go's ParseMultipartForm and FormFile read it
//! (mime/multipart): a form counts only when its closing boundary arrived.

use axum::body::Body;
use futures::StreamExt;

/// The largest spec file an import takes.
pub const MAX_IMPORT_FILE: usize = 10 << 20;

/// The largest multipart body an import reads: the file, plus 1 MB for what the form adds.
const MAX_IMPORT_BODY: usize = MAX_IMPORT_FILE + (1 << 20);

/// Why there is no file.
#[derive(Debug, PartialEq)]
pub enum UploadError {
    TooLarge,
    CutShort,
    /// The server's read limit ended the body (requara-serve).
    TooSlow,
    NotAForm,
    NoFile,
}

enum FormError {
    /// The data ends before the closing boundary.
    Incomplete,
    Malformed,
}

/// The first file sent in the field "file".
pub async fn read_upload(content_type: &str, body: Body) -> Result<Vec<u8>, UploadError> {
    let mut data = Vec::new();
    let mut ended = UploadError::NotAForm;
    let mut chunks = body.into_data_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                ended = if crate::http::body::is_too_slow(&e) {
                    UploadError::TooSlow
                } else {
                    UploadError::CutShort
                };
                tracing::warn!(err = %e, "request body not read");
                break;
            }
        };
        let room = MAX_IMPORT_BODY - data.len();
        data.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if chunk.len() > room {
            ended = UploadError::TooLarge;
            break;
        }
    }
    let boundary = match params(content_type) {
        (kind, p) if kind == "multipart/form-data" => find(&p, "boundary"),
        _ => None,
    };
    let boundary = boundary
        .filter(|b| !b.is_empty())
        .ok_or(UploadError::NotAForm)?;
    // What follows the closing boundary is never read, so it can't be too large or cut short.
    match file_in(&data, &boundary) {
        Ok(Some(f)) if f.len() > MAX_IMPORT_FILE => Err(UploadError::TooLarge),
        Ok(Some(f)) => Ok(f.to_vec()),
        Ok(None) => Err(UploadError::NoFile),
        Err(FormError::Incomplete) => Err(ended),
        Err(FormError::Malformed) => Err(UploadError::NotAForm),
    }
}

/// The whole form, parsed: its first file in the field "file".
fn file_in<'a>(data: &'a [u8], boundary: &str) -> Result<Option<&'a [u8]>, FormError> {
    let dash = format!("--{boundary}").into_bytes();
    let mut nl: &[u8] = b"\r\n";
    let mut at = 0;
    let mut file = None;
    let mut parts = 0;
    let mut expect_part = false;
    loop {
        let line = line_at(data, at);
        at += line.len();
        if let Some(rest) = line.strip_prefix(dash.as_slice()) {
            if let Some(rest) = rest.strip_prefix(b"--") {
                let rest = skip_blanks(rest);
                if rest.is_empty() || rest == nl {
                    return Ok(file);
                }
            }
            let rest = skip_blanks(rest);
            if parts == 0 && rest == b"\n" {
                nl = b"\n";
            }
            if rest == nl {
                parts += 1;
                expect_part = false;
                let (is_file, body_at) = part_headers(data, at)?;
                let (body, next) = part_body(data, body_at, &dash, nl)?;
                if is_file && file.is_none() {
                    file = Some(body);
                }
                at = next;
                continue;
            }
        }
        if !line.ends_with(b"\n") {
            return Err(FormError::Incomplete);
        }
        if expect_part {
            return Err(FormError::Malformed);
        }
        if parts == 0 {
            continue; // the preamble
        }
        if line != nl {
            return Err(FormError::Malformed);
        }
        expect_part = true;
    }
}

/// The line from at, with its line end when it has one.
fn line_at(data: &[u8], at: usize) -> &[u8] {
    let rest = &data[at..];
    match rest.iter().position(|b| *b == b'\n') {
        Some(i) => &rest[..=i],
        None => rest,
    }
}

fn skip_blanks(b: &[u8]) -> &[u8] {
    let n = b.iter().take_while(|c| matches!(c, b' ' | b'\t')).count();
    &b[n..]
}

/// Reads a part's headers: whether it is a file in the field "file", and where its body starts.
fn part_headers(data: &[u8], mut at: usize) -> Result<(bool, usize), FormError> {
    let mut is_file = false;
    let mut seen = false;
    loop {
        let line = line_at(data, at);
        if !line.ends_with(b"\n") {
            return Err(FormError::Incomplete);
        }
        at += line.len();
        let text = String::from_utf8_lossy(line);
        let text = text.trim_end_matches(['\r', '\n']);
        if text.is_empty() {
            return Ok((is_file, at));
        }
        let (name, value) = text.split_once(':').ok_or(FormError::Malformed)?;
        if name.eq_ignore_ascii_case("content-disposition") && !seen {
            seen = true;
            let (kind, p) = params(value);
            is_file = kind == "form-data"
                && find(&p, "name").as_deref() == Some("file")
                && find(&p, "filename").is_some_and(|f| !f.is_empty());
        }
    }
}

/// A part's body, and where the line end before the next boundary starts.
fn part_body<'a>(
    data: &'a [u8],
    start: usize,
    dash: &[u8],
    nl: &[u8],
) -> Result<(&'a [u8], usize), FormError> {
    let ends = |at: usize| {
        let after = &data[at..];
        matches!(after.first(), Some(b' ' | b'\t' | b'\r' | b'\n')) || after.starts_with(b"--")
    };
    if data[start..].starts_with(dash) && ends(start + dash.len()) {
        return Ok((&[], start));
    }
    let mark = [nl, dash].concat();
    let mut from = start;
    // Every mark starts with the line end's last byte at a "\n", so only those are looked at.
    while let Some(i) = data[from..].iter().position(|b| *b == b'\n') {
        let lf = from + i;
        let at = (lf + 1).saturating_sub(nl.len());
        if at >= start && data[at..].starts_with(&mark) && ends(at + mark.len()) {
            return Ok((&data[start..at], at));
        }
        from = lf + 1;
    }
    Err(FormError::Incomplete)
}

fn find(params: &[(String, String)], name: &str) -> Option<String> {
    params
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
}

/// A header value as mime.ParseMediaType splits it: the type in lower case, then its parameters.
/// A value that does not parse gives no type.
fn params(value: &str) -> (String, Vec<(String, String)>) {
    let (kind, mut rest) = value.split_once(';').unwrap_or((value, ""));
    let mut out = Vec::new();
    loop {
        rest = rest.trim_start_matches([' ', '\t', ';']);
        if rest.trim().is_empty() {
            return (kind.trim().to_lowercase(), out);
        }
        let Some((name, after)) = rest.split_once('=') else {
            return (String::new(), out);
        };
        let name = name.trim().to_lowercase();
        let after = after.trim_start();
        let Some(quoted) = after.strip_prefix('"') else {
            let end = after.find([';', ' ', '\t']).unwrap_or(after.len());
            out.push((name, after[..end].to_string()));
            rest = &after[end..];
            continue;
        };
        let mut text = String::new();
        let mut chars = quoted.char_indices().peekable();
        let mut end = None;
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    end = Some(i + 1);
                    break;
                }
                '\\' if chars
                    .peek()
                    .is_some_and(|(_, n)| "()<>@,;:\\\"/[]?=".contains(*n)) =>
                {
                    text.extend(chars.next().map(|(_, n)| n));
                }
                c => text.push(c),
            }
        }
        let Some(end) = end else {
            return (String::new(), out);
        };
        out.push((name, text));
        rest = &quoted[end..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CT: &str = "multipart/form-data; boundary=XX";

    async fn read(ct: &str, body: &str) -> Result<String, UploadError> {
        read_upload(ct, Body::from(body.to_string()))
            .await
            .map(|b| String::from_utf8(b).unwrap())
    }

    fn part(name: &str, body: &str) -> String {
        format!("--XX\r\nContent-Disposition: form-data; {name}\r\n\r\n{body}\r\n")
    }

    #[tokio::test]
    async fn the_first_file_is_read_and_its_lines_are_kept() {
        let form = "preamble\r\n".to_string()
            + &part(r#"name="note""#, "x")
            + &part(
                r#"name="file"; filename="a;\"b.yaml""#,
                "a\r\n--X\r\n--XXY\r\nb",
            )
            + &part(r#"name="file"; filename="second""#, "no")
            + "--XX--\r\nafter";
        assert_eq!(read(CT, &form).await.unwrap(), "a\r\n--X\r\n--XXY\r\nb");
        assert_eq!(
            read(
                r#"multipart/form-data; boundary="XX""#,
                &form.replace("\r\n", "\n")
            )
            .await
            .unwrap(),
            "a\n--X\n--XXY\nb"
        );
        let empty = "--XX\r\nContent-Disposition: form-data; name=file; filename=a\r\n\r\n--XX--";
        assert_eq!(read(CT, empty).await.unwrap(), "");
    }

    #[tokio::test]
    async fn what_is_not_a_form_with_a_file_is_refused() {
        let file = part(r#"name="file"; filename="a""#, "x");
        for (ct, body, want) in [
            (CT, file.clone(), UploadError::NotAForm),
            (CT, String::new(), UploadError::NotAForm),
            (
                CT,
                "--XX\r\nbad header\r\n\r\n--XX--".into(),
                UploadError::NotAForm,
            ),
            (
                "multipart/mixed; boundary=XX",
                format!("{file}--XX--"),
                UploadError::NotAForm,
            ),
            (
                "multipart/form-data",
                format!("{file}--XX--"),
                UploadError::NotAForm,
            ),
            (CT, "--XX--".into(), UploadError::NoFile),
            (
                CT,
                part(r#"name="file""#, "x") + "--XX--",
                UploadError::NoFile,
            ),
            (
                CT,
                part(r#"name="other"; filename="a""#, "x") + "--XX--",
                UploadError::NoFile,
            ),
        ] {
            assert_eq!(read(ct, &body).await, Err(want), "{ct} {body}");
        }
    }
}
