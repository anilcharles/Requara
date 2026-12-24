//! What a YAML document will hold in memory, found without building it. serde_yaml_ng keeps every
//! node of a document before a caller sees any, at a few hundred bytes for a node written in two,
//! and copies what an alias points at. So the text of an untrusted document is measured first,
//! event by event, with the same parser.

use std::collections::HashMap;
use std::ffi::CStr;
use std::mem::MaybeUninit;

/// The nodes of a document and the bytes of their text, with each alias counted as a copy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Size {
    pub nodes: u64,
    pub text: u64,
}

impl Size {
    pub fn add(&mut self, other: Size) {
        self.nodes = self.nodes.saturating_add(other.nodes);
        self.text = self.text.saturating_add(other.text);
    }

    fn since(self, start: Size) -> Size {
        Size {
            nodes: self.nodes - start.nodes,
            text: self.text - start.text,
        }
    }
}

/// Why measure gave up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Too many nodes.
    Values,
    /// Too much text.
    Text,
    /// An alias inside the node it points at.
    Endless,
}

/// The size of the document in text, or Refused as soon as it passes max. Text that isn't YAML
/// is measured up to the mistake: serde_yaml_ng, which stops there too, words the error.
pub fn measure(text: &str, max: Size) -> Result<Size, Refused> {
    let mut parser = Parser::new(text);
    let mut size = Size::default();
    // Each anchor's node, by the order in which they start; None while it is still open.
    let mut anchored: Vec<Option<Size>> = Vec::new();
    let mut anchors: HashMap<Vec<u8>, usize> = HashMap::new();
    let mut open: Vec<(Option<usize>, Size)> = Vec::new();
    while let Some(event) = parser.next() {
        let start = size;
        let mut anchor = |name: Option<Vec<u8>>| {
            name.map(|n| {
                anchored.push(None);
                anchors.insert(n, anchored.len() - 1);
                anchored.len() - 1
            })
        };
        let closed = match event {
            Event::Scalar(name, len) => {
                size.add(Size {
                    nodes: 1,
                    text: len,
                });
                Some((anchor(name), start))
            }
            Event::Open(name) => {
                size.add(Size { nodes: 1, text: 0 });
                open.push((anchor(name), start));
                None
            }
            Event::Close => open.pop(),
            Event::Alias(name) => {
                let Some(&id) = anchors.get(&name) else {
                    break; // an unknown anchor is a mistake in the text
                };
                size.add(anchored[id].ok_or(Refused::Endless)?);
                None
            }
            Event::Other => None,
        };
        if let Some((Some(id), start)) = closed {
            anchored[id] = Some(size.since(start));
        }
        if size.nodes > max.nodes {
            return Err(Refused::Values);
        }
        if size.text > max.text {
            return Err(Refused::Text);
        }
    }
    Ok(size)
}

/// The parts of a libyaml event that measure needs. The names are anchors.
enum Event {
    Scalar(Option<Vec<u8>>, u64),
    Open(Option<Vec<u8>>),
    Close,
    Alias(Vec<u8>),
    Other,
}

/// libyaml's parser over a text it borrows.
struct Parser<'a> {
    // Boxed: libyaml keeps pointers into its own parser.
    sys: Box<MaybeUninit<unsafe_libyaml::yaml_parser_t>>,
    done: bool,
    text: std::marker::PhantomData<&'a str>,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        let mut parser = Box::new(MaybeUninit::uninit());
        let p = parser.as_mut_ptr();
        // SAFETY: p is initialized before anything else uses it, and the text outlives the
        // parser by the lifetime 'a.
        unsafe {
            // It fails only when memory runs out, which aborts.
            assert!(unsafe_libyaml::yaml_parser_initialize(p).ok, "yaml parser");
            unsafe_libyaml::yaml_parser_set_encoding(p, unsafe_libyaml::YAML_UTF8_ENCODING);
            unsafe_libyaml::yaml_parser_set_input_string(p, text.as_ptr(), text.len() as u64);
        }
        Parser {
            sys: parser,
            done: false,
            text: std::marker::PhantomData,
        }
    }

    /// The next event, or None at the end of the text or at a mistake in it.
    fn next(&mut self) -> Option<Event> {
        if self.done {
            return None;
        }
        let mut event = MaybeUninit::<unsafe_libyaml::yaml_event_t>::uninit();
        // SAFETY: the parser is initialized; the event is read only after libyaml filled it in,
        // by the fields of its own type, and freed once.
        unsafe {
            if unsafe_libyaml::yaml_parser_parse(self.sys.as_mut_ptr(), event.as_mut_ptr()).fail {
                self.done = true;
                return None;
            }
            let e = event.assume_init_mut();
            let name = |at: *const u8| {
                (!at.is_null()).then(|| CStr::from_ptr(at.cast()).to_bytes().to_vec())
            };
            let out = match e.type_ {
                unsafe_libyaml::YAML_SCALAR_EVENT => {
                    Event::Scalar(name(e.data.scalar.anchor), e.data.scalar.length)
                }
                unsafe_libyaml::YAML_SEQUENCE_START_EVENT => {
                    Event::Open(name(e.data.sequence_start.anchor))
                }
                unsafe_libyaml::YAML_MAPPING_START_EVENT => {
                    Event::Open(name(e.data.mapping_start.anchor))
                }
                unsafe_libyaml::YAML_SEQUENCE_END_EVENT
                | unsafe_libyaml::YAML_MAPPING_END_EVENT => Event::Close,
                unsafe_libyaml::YAML_ALIAS_EVENT => {
                    Event::Alias(name(e.data.alias.anchor).unwrap_or_default())
                }
                unsafe_libyaml::YAML_STREAM_END_EVENT => {
                    self.done = true;
                    Event::Other
                }
                _ => Event::Other,
            };
            unsafe_libyaml::yaml_event_delete(e);
            Some(out)
        }
    }
}

impl Drop for Parser<'_> {
    fn drop(&mut self) {
        // SAFETY: new initialized it, and nothing uses it after this.
        unsafe { unsafe_libyaml::yaml_parser_delete(self.sys.as_mut_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: Size = Size {
        nodes: 1000,
        text: 1000,
    };

    fn size(nodes: u64, text: u64) -> Result<Size, Refused> {
        Ok(Size { nodes, text })
    }

    #[test]
    fn counts_nodes_and_text() {
        assert_eq!(measure("", MAX), size(0, 0));
        // The mapping, two keys, a scalar, a sequence and its two items.
        assert_eq!(measure("a: xyz\nb: [1, 22]\n", MAX), size(7, 8));
        // Commas and brackets inside a text are not nodes.
        assert_eq!(measure("a: |\n  [1,2,3]\n", MAX), size(3, 9));
    }

    #[test]
    fn an_alias_counts_as_a_copy() {
        assert_eq!(measure("[&a xyz, *a, *a]", MAX), size(4, 9));
        assert_eq!(measure("[&a [x, y], *a]", MAX), size(7, 4));
        let mut text = String::from("a0: &a0 x\n");
        for i in 1..100 {
            text += &format!("a{i}: &a{i} [*a{0}, *a{0}]\n", i - 1);
        }
        assert_eq!(measure(&text, MAX), Err(Refused::Values));
        assert_eq!(measure("&a [*a]", MAX), Err(Refused::Endless));
        assert_eq!(measure("[&a x, &a [*a]]", MAX), Err(Refused::Endless));
    }

    #[test]
    fn stops_past_either_limit() {
        assert_eq!(measure(&"- x\n".repeat(999), MAX), size(1000, 999));
        assert_eq!(measure(&"- x\n".repeat(1000), MAX), Err(Refused::Values));
        assert_eq!(measure(&"x".repeat(1001), MAX), Err(Refused::Text));
    }

    #[test]
    fn a_mistake_ends_the_count() {
        assert_eq!(measure("[a, b", MAX), size(3, 2));
        assert_eq!(measure("[a, *none]", MAX), size(2, 1));
    }
}
