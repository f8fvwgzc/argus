//! What the head of a model file (GGUF) says of the model: what it is, how long a conversation
//! it was trained for, and how much memory it takes. The weights behind it are not read.

use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// More than this is no head of a model: the file is damaged, or something else.
const KEYS_MAX: u64 = 100_000;
const TEXT_MAX: u64 = 16 * 1024 * 1024;
const LIST_MAX: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Head {
    /// What its makers call the kind of model, such as `qwen3` or `llama`.
    pub family: String,
    pub name: Option<String>,
    /// Tokens of the longest conversation it was trained for.
    pub trained: Option<u32>,
    /// Bytes of memory that each token of a conversation takes.
    pub per_token: u64,
    /// It is made of several smaller ones, of which a few work at a time.
    pub experts: bool,
    /// It can think before it answers, and can be told not to.
    pub thinks: bool,
    /// How its numbers are stored: the number that GGUF has for it.
    pub quality: Option<u64>,
    /// Bytes of the file, which is what its weights take in memory.
    pub bytes: u64,
    /// It is no GGUF file, but the form that its makers publish (safetensors).
    pub full: bool,
    pub shape: Option<Shape>,
    /// The way it splits text into words, by the name that GGUF has for it.
    pub splits: Option<String>,
}

/// How its attention is built. A program needs code for each shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shape {
    pub heads: u64,
    /// So many heads share what is kept of a token.
    pub group: u64,
    /// The numbers in each head.
    pub size: u64,
}

impl Shape {
    /// `None` when the numbers are no shape of a model.
    pub(crate) fn of(heads: u64, kept: u64, size: u64) -> Option<Shape> {
        let group = heads.checked_div(kept).filter(|group| *group > 0 && size > 0)?;
        Some(Shape { heads, group, size })
    }
}

enum Value {
    Number(u64),
    Text(String),
    Other,
}

pub(crate) fn read(path: &Path) -> Result<Head> {
    let file = File::open(path).with_context(|| format!("{} cannot be read", path.display()))?;
    let bytes = file.metadata()?.len();
    head(&mut BufReader::with_capacity(256 * 1024, file), bytes)
        .with_context(|| format!("{} is not a model file that Argus can read", path.display()))
}

fn head(from: &mut impl BufRead, bytes: u64) -> Result<Head> {
    let mut magic = [0; 4];
    from.read_exact(&mut magic)?;
    if &magic != b"GGUF" {
        bail!("it does not begin as a GGUF file does");
    }
    let version = u32::from_le_bytes(array(from)?);
    if !(2..=3).contains(&version) {
        bail!("it has version {version} of the GGUF format, and only 2 and 3 are known");
    }
    let _tensors = u64::from_le_bytes(array(from)?);
    let count = u64::from_le_bytes(array(from)?);
    if count > KEYS_MAX {
        bail!("its head is damaged");
    }
    let mut keys = HashMap::new();
    for _ in 0..count {
        let key = text(from)?;
        let kind = u32::from_le_bytes(array(from)?);
        // The words of the model, by far the longest part, are passed over in it.
        keys.insert(key, value(from, kind)?);
    }
    let words = |key: &str| match keys.get(key) {
        Some(Value::Text(text)) => Some(text.clone()),
        _ => None,
    };
    let family = words("general.architecture").context("it does not say which kind of model it is")?;
    let number = |key: &str| match keys.get(&format!("{family}.{key}")) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    };
    let heads = number("attention.head_count").unwrap_or(0);
    let kept = number("attention.head_count_kv").unwrap_or(heads);
    let size = number("attention.key_length")
        .or_else(|| number("embedding_length")?.checked_div(heads))
        .unwrap_or(0);
    let layers = number("block_count").unwrap_or(0);
    // Two values for each layer and head, of two bytes for each number in them.
    let per_token = [layers, 2, kept, size, 2].into_iter().fold(1, u64::saturating_mul);
    Ok(Head {
        name: words("general.name").filter(|name| !name.trim().is_empty()),
        trained: number("context_length")
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0),
        per_token,
        experts: number("expert_count").is_some_and(|n| n > 0),
        thinks: words("tokenizer.chat_template").is_some_and(|t| t.contains("enable_thinking")),
        quality: match keys.get("general.file_type") {
            Some(Value::Number(n)) => Some(*n),
            _ => None,
        },
        bytes,
        full: false,
        shape: Shape::of(heads, kept, size),
        splits: words("tokenizer.ggml.pre"),
        family,
    })
}

fn array<const N: usize>(from: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    from.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn text(from: &mut impl BufRead) -> Result<String> {
    let length = u64::from_le_bytes(array(from)?);
    if length > TEXT_MAX {
        bail!("its head is damaged");
    }
    let mut bytes = vec![0; length as usize];
    from.read_exact(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn value(from: &mut impl BufRead, kind: u32) -> Result<Value> {
    Ok(match kind {
        0 => Value::Number(array::<1>(from)?[0].into()),
        2 => Value::Number(u16::from_le_bytes(array(from)?).into()),
        4 => Value::Number(u32::from_le_bytes(array(from)?).into()),
        10 => Value::Number(u64::from_le_bytes(array(from)?)),
        8 => Value::Text(text(from)?),
        9 => {
            let kind = u32::from_le_bytes(array(from)?);
            let length = u64::from_le_bytes(array(from)?);
            if length > LIST_MAX {
                bail!("its head is damaged");
            }
            match width(kind) {
                Some(width) => skip(from, length * width)?,
                None if kind == 8 => {
                    for _ in 0..length {
                        let length = u64::from_le_bytes(array(from)?);
                        skip(from, length)?;
                    }
                }
                None => bail!("its head holds a list of a kind that is not known"),
            }
            Value::Other
        }
        kind => {
            let width = width(kind).context("its head holds a value of a kind that is not known")?;
            skip(from, width)?;
            Value::Other
        }
    })
}

/// Bytes of a value of the kind `kind`, where all are of one length.
fn width(kind: u32) -> Option<u64> {
    match kind {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

fn skip(from: &mut impl BufRead, mut bytes: u64) -> Result<()> {
    while bytes > 0 {
        let there = from.fill_buf()?.len();
        if there == 0 {
            bail!("it ends in the middle of its head");
        }
        let step = bytes.min(there as u64);
        from.consume(step as usize);
        bytes -= step;
    }
    Ok(())
}

/// Bytes of memory that this computer has.
pub(crate) fn memory() -> u64 {
    // SAFETY: sysconf takes a number and touches no memory of this process.
    let (pages, size) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
    u64::try_from(pages).unwrap_or(0) * u64::try_from(size).unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    enum Put<'a> {
        Number(u32),
        Text(&'a str),
        Words(&'a [&'a str]),
        Float(f32),
    }

    fn file(keys: &[(&str, Put)]) -> Vec<u8> {
        let text = |out: &mut Vec<u8>, text: &str| {
            out.extend((text.len() as u64).to_le_bytes());
            out.extend(text.as_bytes());
        };
        let mut out = b"GGUF".to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend(0u64.to_le_bytes());
        out.extend((keys.len() as u64).to_le_bytes());
        for (key, value) in keys {
            text(&mut out, key);
            match value {
                Put::Number(n) => out.extend([4u32.to_le_bytes(), n.to_le_bytes()].concat()),
                Put::Float(n) => out.extend([6u32.to_le_bytes(), n.to_le_bytes()].concat()),
                Put::Text(words) => {
                    out.extend(8u32.to_le_bytes());
                    text(&mut out, words);
                }
                Put::Words(words) => {
                    out.extend([9u32.to_le_bytes(), 8u32.to_le_bytes()].concat());
                    out.extend((words.len() as u64).to_le_bytes());
                    words.iter().for_each(|word| text(&mut out, word));
                }
            }
        }
        out
    }

    /// A model file as small as one can be, for the tests of this crate.
    pub(crate) fn small(family: &str, name: &str) -> Vec<u8> {
        with_heads(family, name, 32)
    }

    /// The same with so many heads, of which eight are kept.
    pub(crate) fn with_heads(family: &str, name: &str, heads: u32) -> Vec<u8> {
        let key = |key: &str| format!("{family}.{key}");
        file(&[
            ("general.architecture", Put::Text(family)),
            ("general.name", Put::Text(name)),
            (&key("context_length"), Put::Number(40_960)),
            (&key("block_count"), Put::Number(36)),
            (&key("embedding_length"), Put::Number(2560)),
            (&key("rope.freq_base"), Put::Float(1e6)),
            (&key("attention.head_count"), Put::Number(heads)),
            (&key("attention.head_count_kv"), Put::Number(8)),
            (&key("attention.key_length"), Put::Number(128)),
            ("tokenizer.ggml.pre", Put::Text("qwen2")),
            ("tokenizer.ggml.tokens", Put::Words(&["a", "", "the"])),
            ("tokenizer.chat_template", Put::Text("{% if enable_thinking %}")),
        ])
    }

    #[test]
    fn a_head_says_what_the_model_is() {
        let bytes = small("qwen3", "Qwen3 4B");
        let head = head(&mut &bytes[..], 2_497_280_256).unwrap();
        assert_eq!(
            (head.family.as_str(), head.name.as_deref()),
            ("qwen3", Some("Qwen3 4B"))
        );
        assert_eq!((head.trained, head.per_token), (Some(40_960), 147_456));
        assert!(head.thinks && !head.experts);
        assert_eq!(head.shape, Shape::of(32, 8, 128));
        assert_eq!((head.shape.unwrap().group, head.splits.as_deref()), (4, Some("qwen2")));
        assert_eq!(
            (Shape::of(32, 0, 128), Shape::of(4, 8, 128), Shape::of(0, 0, 0)),
            (None, None, None)
        );
    }

    #[test]
    fn what_is_no_model_is_said_so() {
        let why = |bytes: &[u8]| head(&mut &bytes[..], 0).unwrap_err().to_string();
        assert!(why(b"PK\x03\x04 a zip archive").contains("does not begin as a GGUF"));
        assert!(why(b"GGUF\x01\0\0\0").contains("version 1"));
        let whole = small("llama", "x");
        for end in [5, 30, 90, whole.len() - 3] {
            assert!(head(&mut &whole[..end], 0).is_err(), "cut at {end}");
        }
        // A length that no memory holds does not take one.
        let mut long = b"GGUF\x03\0\0\0".to_vec();
        long.extend([0; 8]);
        long.extend(1u64.to_le_bytes());
        long.extend(u64::MAX.to_le_bytes());
        assert!(why(&long).contains("damaged"));
    }

    #[test]
    fn this_computer_has_memory() {
        assert!(memory() > 1 << 30);
    }
}
