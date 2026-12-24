//! Reads a data file as Go's encoding/csv does, with its messages.

/// Every record of the file. Empty lines are skipped; every record must have as many fields as
/// the first.
pub fn read(raw: &str) -> Result<Vec<Vec<String>>, String> {
    // Go reads \r\n as \n, and drops a \r that ends the file.
    let text = raw.replace("\r\n", "\n");
    let text = text.strip_suffix('\r').unwrap_or(&text);
    let mut lines = text.split_inclusive('\n').enumerate();
    let mut records: Vec<Vec<String>> = vec![];
    while let Some((n, line)) = lines.next() {
        if line == "\n" {
            continue;
        }
        let start = n + 1;
        let (mut at, mut line) = (start, line);
        let mut record = vec![];
        let mut pos = 0;
        loop {
            let rest = &line[pos..];
            if !rest.starts_with('"') {
                let body = rest.strip_suffix('\n').unwrap_or(rest);
                let end = body.find(',').unwrap_or(body.len());
                if let Some(q) = body[..end].find('"') {
                    let why = "bare \" in non-quoted-field";
                    return Err(parse_error(start, at, pos + q + 1, why));
                }
                record.push(body[..end].to_string());
                if end == body.len() {
                    break;
                }
                pos += end + 1;
                continue;
            }
            pos += 1;
            let mut field = String::new();
            let more = loop {
                let rest = &line[pos..];
                let Some(q) = rest.find('"') else {
                    field.push_str(rest);
                    let Some((n, next)) = lines.next() else {
                        let col = line.len() + 1;
                        let why = "extraneous or missing \" in quoted-field";
                        return Err(parse_error(start, at, col, why));
                    };
                    (at, line, pos) = (n + 1, next, 0);
                    continue;
                };
                field.push_str(&rest[..q]);
                pos += q + 1;
                match line[pos..].chars().next() {
                    Some('"') => {
                        field.push('"');
                        pos += 1;
                    }
                    Some(',') => {
                        pos += 1;
                        break true;
                    }
                    None | Some('\n') => break false,
                    Some(_) => {
                        let why = "extraneous or missing \" in quoted-field";
                        return Err(parse_error(start, at, pos, why));
                    }
                }
            };
            record.push(field);
            if !more {
                break;
            }
        }
        if records.first().is_some_and(|r| r.len() != record.len()) {
            return Err(format!("record on line {start}: wrong number of fields"));
        }
        records.push(record);
    }
    Ok(records)
}

fn parse_error(start: usize, line: usize, column: usize, why: &str) -> String {
    let record = if start == line {
        String::new()
    } else {
        format!("record on line {start}; ")
    };
    format!("{record}parse error on line {line}, column {column}: {why}")
}
