//! pprof: a protocol buffer, usually gzipped. The fields are read by hand from
//! <https://github.com/google/pprof/blob/main/proto/profile.proto>; a decoder
//! for the few of them that matter is shorter than the code a library generates.

use crate::profile::{Builder, Format, Frame, Head, Profile, Unit, ROOT};
use anyhow::{bail, ensure, Context, Result};
use std::collections::HashMap;

/// The value of one field.
#[derive(Clone, Copy)]
enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    /// Four or eight bytes. No field that is read here is written so.
    Fixed,
}

impl<'a> Value<'a> {
    fn number(self) -> Result<u64> {
        match self {
            Value::Number(n) => Ok(n),
            _ => bail!(BROKEN),
        }
    }

    fn bytes(self) -> Result<&'a [u8]> {
        match self {
            Value::Bytes(b) => Ok(b),
            _ => bail!(BROKEN),
        }
    }

    /// A repeated number: one, or several packed into one field.
    fn numbers(self, into: &mut Vec<u64>) -> Result<()> {
        match self {
            Value::Number(n) => into.push(n),
            Value::Bytes(mut rest) => {
                while !rest.is_empty() {
                    into.push(varint(&mut rest)?);
                }
            }
            Value::Fixed => bail!(BROKEN),
        }
        Ok(())
    }
}

const BROKEN: &str = "The pprof file is cut off or damaged.";

fn varint(rest: &mut &[u8]) -> Result<u64> {
    let mut value = 0u64;
    for (i, byte) in rest.iter().enumerate().take(10) {
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            *rest = &rest[i + 1..];
            return Ok(value);
        }
    }
    bail!(BROKEN)
}

fn take<'a>(rest: &mut &'a [u8], length: u64) -> Result<&'a [u8]> {
    let length = usize::try_from(length)
        .ok()
        .filter(|n| *n <= rest.len())
        .context(BROKEN)?;
    let (taken, after) = rest.split_at(length);
    *rest = after;
    Ok(taken)
}

/// The next field of a message: its number and value. `None` at the end.
fn field<'a>(rest: &mut &'a [u8]) -> Result<Option<(u64, Value<'a>)>> {
    if rest.is_empty() {
        return Ok(None);
    }
    let key = varint(rest)?;
    let value = match key & 7 {
        0 => Value::Number(varint(rest)?),
        1 => take(rest, 8).map(|_| Value::Fixed)?,
        2 => {
            let length = varint(rest)?;
            Value::Bytes(take(rest, length)?)
        }
        5 => take(rest, 4).map(|_| Value::Fixed)?,
        _ => bail!(BROKEN),
    };
    Ok(Some((key >> 3, value)))
}

/// True when the bytes begin as a message with the fields of a profile, also
/// when it is cut off. Writers differ in the order of the fields.
pub(super) fn looks_like(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    for count in 0.. {
        let (number, value) = match field(&mut rest) {
            Ok(Some(field)) => field,
            // A few right fields in a row are no accident.
            Ok(None) | Err(_) => return count > 2,
        };
        let expected = match number {
            1..=6 | 11 => matches!(value, Value::Bytes(_)),
            7..=10 | 12 | 14 | 15 => matches!(value, Value::Number(_)),
            13 => !matches!(value, Value::Fixed),
            _ => false,
        };
        if !expected {
            return false;
        }
    }
    false
}

#[derive(Default)]
struct Location {
    address: u64,
    /// Function and line, the innermost inlined call first.
    lines: Vec<(u64, i64)>,
}

#[derive(Default)]
struct Function {
    name: i64,
    system_name: i64,
    file: i64,
    start: i64,
}

/// `ValueType`: indexes of the type and the unit in the list of strings.
fn value_type(mut message: &[u8]) -> Result<(i64, i64)> {
    let (mut kind, mut unit) = (0, 0);
    while let Some((number, value)) = field(&mut message)? {
        match number {
            1 => kind = value.number()? as i64,
            2 => unit = value.number()? as i64,
            _ => bail!(BROKEN),
        }
    }
    Ok((kind, unit))
}

#[derive(Default)]
struct File<'a> {
    strings: Vec<&'a [u8]>,
    types: Vec<(i64, i64)>,
    samples: Vec<&'a [u8]>,
    locations: HashMap<u64, Location>,
    functions: HashMap<u64, Function>,
    /// File name of the first mapping: the program itself.
    program: Option<i64>,
    time: i64,
    period_type: Option<(i64, i64)>,
    period: i64,
    default_type: i64,
}

impl<'a> File<'a> {
    fn parse(mut bytes: &'a [u8]) -> Result<File<'a>> {
        let mut file = File::default();
        while let Some((number, value)) = field(&mut bytes)? {
            match number {
                1 => file.types.push(value_type(value.bytes()?)?),
                2 => file.samples.push(value.bytes()?),
                3 if file.program.is_none() => {
                    let mut message = value.bytes()?;
                    let mut name = 0;
                    while let Some((number, value)) = field(&mut message)? {
                        if number == 5 {
                            name = value.number()? as i64;
                        }
                    }
                    file.program = Some(name);
                }
                4 => {
                    let (id, location) = location(value.bytes()?)?;
                    file.locations.insert(id, location);
                }
                5 => {
                    let mut message = value.bytes()?;
                    let (mut id, mut function) = (0, Function::default());
                    while let Some((number, value)) = field(&mut message)? {
                        match number {
                            1 => id = value.number()?,
                            2 => function.name = value.number()? as i64,
                            3 => function.system_name = value.number()? as i64,
                            4 => function.file = value.number()? as i64,
                            5 => function.start = value.number()? as i64,
                            _ => {}
                        }
                    }
                    file.functions.insert(id, function);
                }
                6 => file.strings.push(value.bytes()?),
                9 => file.time = value.number()? as i64,
                11 => file.period_type = Some(value_type(value.bytes()?)?),
                12 => file.period = value.number()? as i64,
                14 => file.default_type = value.number()? as i64,
                _ => {}
            }
        }
        Ok(file)
    }

    fn text(&self, index: i64) -> Result<String> {
        let found = usize::try_from(index).ok().and_then(|i| self.strings.get(i));
        let Some(bytes) = found else {
            bail!(
                "The pprof file refers to text {index}, but holds only {}.",
                self.strings.len()
            )
        };
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    /// The frames of a location, outermost first.
    fn frames(&self, id: u64) -> Result<Vec<Frame>> {
        let Some(location) = self.locations.get(&id) else {
            bail!("The pprof file refers to location {id}, which it does not hold.")
        };
        if location.lines.is_empty() {
            return Ok(vec![Frame::named(format!("0x{:x}", location.address))]);
        }
        let mut frames = Vec::with_capacity(location.lines.len());
        for (function, line) in location.lines.iter().rev() {
            let Some(function) = self.functions.get(function) else {
                bail!("The pprof file refers to function {function}, which it does not hold.")
            };
            let mut name = self.text(function.name)?;
            if name.is_empty() {
                name = self.text(function.system_name)?;
            }
            if name.is_empty() {
                name = format!("0x{:x}", location.address);
            }
            frames.push(Frame {
                name,
                file: Some(self.text(function.file)?).filter(|f| !f.is_empty()),
                line: super::line(*line),
                start: super::line(function.start),
                ..Frame::default()
            });
        }
        Ok(frames)
    }
}

fn location(mut message: &[u8]) -> Result<(u64, Location)> {
    let (mut id, mut location) = (0, Location::default());
    while let Some((number, value)) = field(&mut message)? {
        match number {
            1 => id = value.number()?,
            3 => location.address = value.number()?,
            4 => {
                let mut message = value.bytes()?;
                let (mut function, mut line) = (0, 0);
                while let Some((number, value)) = field(&mut message)? {
                    match number {
                        1 => function = value.number()?,
                        2 => line = value.number()? as i64,
                        _ => {}
                    }
                }
                location.lines.push((function, line));
            }
            _ => {}
        }
    }
    Ok((id, location))
}

pub(super) fn read(bytes: &[u8]) -> Result<Profile> {
    let file = File::parse(bytes)?;
    ensure!(
        !file.types.is_empty() && !file.strings.is_empty(),
        "The pprof file does not say what it measured."
    );
    let mut types = Vec::with_capacity(file.types.len());
    for (kind, unit) in &file.types {
        types.push((file.text(*kind)?, file.text(*unit)?));
    }
    let preferred = file.text(file.default_type)?;
    let wanted = types
        .iter()
        .position(|(kind, _)| !preferred.is_empty() && *kind == preferred);
    // As `go tool pprof` does: the last type when the file prefers none.
    let chosen = wanted.unwrap_or(types.len() - 1);
    let (kind, unit_name) = &types[chosen];
    let is_samples = |(kind, unit): &(String, String)| matches!(kind.as_str(), "samples" | "sample") && unit == "count";
    let (unit, factor) = match unit_name.as_str() {
        "nanoseconds" | "ns" => (Unit::Nanoseconds, 1.0),
        "microseconds" | "us" => (Unit::Nanoseconds, 1e3),
        "milliseconds" | "ms" => (Unit::Nanoseconds, 1e6),
        "seconds" | "s" => (Unit::Nanoseconds, 1e9),
        "bytes" => (Unit::Bytes, 1.0),
        _ if is_samples(&types[chosen]) => (Unit::Samples, 1.0),
        _ => (Unit::Count, 1.0),
    };
    let counter = types.iter().position(is_samples);
    ensure!(
        file.functions.values().any(|f| f.name > 0 || f.system_name > 0) || file.samples.is_empty(),
        "The pprof file holds only addresses and no function names. Write it with names first: `go tool pprof -proto <program> <file>`."
    );

    let mut builder = Builder::new();
    let mut known: HashMap<u64, Vec<u32>> = HashMap::new();
    let (mut places, mut values) = (Vec::new(), Vec::new());
    let (mut counted, mut stacks, mut sum) = (0u64, 0u64, 0.0f64);
    for sample in &file.samples {
        places.clear();
        values.clear();
        let mut message = *sample;
        while let Some((number, value)) = field(&mut message)? {
            match number {
                1 => value.numbers(&mut places)?,
                2 => value.numbers(&mut values)?,
                _ => {}
            }
        }
        ensure!(
            values.len() == types.len(),
            "The pprof file has a sample with {} values but measured {} things.",
            values.len(),
            types.len()
        );
        let weight = values[chosen] as i64 as f64;
        if weight == 0.0 {
            continue;
        }
        let mut call = ROOT;
        // The file begins with the innermost call.
        for place in places.iter().rev() {
            if !known.contains_key(place) {
                let mut ids = Vec::new();
                for frame in file.frames(*place)? {
                    ids.push(builder.frame(frame)?);
                }
                known.insert(*place, ids);
            }
            for frame in &known[place] {
                call = builder.callee(call, *frame)?;
            }
        }
        builder.weigh(call, weight * factor)?;
        stacks += 1;
        sum += weight;
        counted = counted.saturating_add(counter.map_or(0, |c| values[c].min(i64::MAX as u64)));
    }

    let mut head = Head::new(Format::Pprof, unit);
    head.measure = kind.clone();
    let same_period = file.period > 0 && file.period_type == Some(file.types[chosen]);
    head.samples = match counter {
        Some(_) => counted,
        // One sample stands for one period of processor time; for memory it does not.
        None if same_period && unit == Unit::Nanoseconds => (sum / file.period as f64).round() as u64,
        None => stacks,
    };
    head.recorded_at = Some(file.time / 1_000_000).filter(|t| *t > 0);
    if let Some(program) = file.program {
        let program = file.text(program)?;
        head.recorded_on = program.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
    }
    builder.finish(head)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn number(out: &mut Vec<u8>, mut n: u64) {
        while n >= 0x80 {
            out.push(n as u8 | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
    }

    fn int(out: &mut Vec<u8>, field: u64, n: u64) {
        number(out, field << 3);
        number(out, n);
    }

    fn message(out: &mut Vec<u8>, field: u64, body: &[u8]) {
        number(out, field << 3 | 2);
        number(out, body.len() as u64);
        out.extend(body);
    }

    fn numbers(fields: &[(u64, u64)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (field, n) in fields {
            int(&mut out, *field, *n);
        }
        out
    }

    /// A small profile: main > total > (inlined) price, and main alone.
    pub(crate) fn small() -> Vec<u8> {
        let mut out = Vec::new();
        message(&mut out, 1, &numbers(&[(1, 1), (2, 2)]));
        message(&mut out, 1, &numbers(&[(1, 3), (2, 4)]));
        for (places, values) in [
            (&[2u64, 1][..], &[6u64, 60_000_000][..]),
            (&[1][..], &[4, 40_000_000][..]),
        ] {
            let mut sample = Vec::new();
            let mut packed = Vec::new();
            places.iter().for_each(|p| number(&mut packed, *p));
            message(&mut sample, 1, &packed);
            values.iter().for_each(|v| int(&mut sample, 2, *v));
            message(&mut out, 2, &sample);
        }
        message(&mut out, 3, &numbers(&[(1, 1), (5, 10)]));
        let mut place = numbers(&[(1, 1), (3, 0x1000)]);
        message(&mut place, 4, &numbers(&[(1, 1), (2, 12)]));
        message(&mut out, 4, &place);
        let mut place = numbers(&[(1, 2), (3, 0x2000)]);
        message(&mut place, 4, &numbers(&[(1, 3), (2, 33)]));
        message(&mut place, 4, &numbers(&[(1, 2), (2, 21)]));
        message(&mut out, 4, &place);
        for (id, name, start) in [(1, 5, 10), (2, 6, 20), (3, 7, 30)] {
            message(&mut out, 5, &numbers(&[(1, id), (2, name), (4, 8), (5, start)]));
        }
        for text in [
            "",
            "samples",
            "count",
            "cpu",
            "nanoseconds",
            "main.main",
            "main.(*Cart).Total",
            "main.price",
            "/srv/shop/main.go",
            "",
            "/srv/bin/shop",
        ] {
            message(&mut out, 6, text.as_bytes());
        }
        int(&mut out, 9, 1_796_000_000_123_456_789);
        message(&mut out, 11, &numbers(&[(1, 3), (2, 4)]));
        int(&mut out, 12, 10_000_000);
        out
    }

    #[test]
    fn inlined_calls_get_their_own_place() {
        let p = read(&small()).unwrap();
        let rows = p
            .nodes
            .iter()
            .map(|n| (n, &p.frames[n.frame as usize]))
            .map(|(n, f)| (f.name.as_str(), n.own / 1e6, n.total / 1e6, f.line, f.start));
        assert_eq!(
            rows.collect::<Vec<_>>(),
            [
                ("(all)", 0.0, 100.0, None, None),
                ("main.main", 40.0, 100.0, Some(12), Some(10)),
                ("main.(*Cart).Total", 0.0, 60.0, Some(21), Some(20)),
                ("main.price", 60.0, 60.0, Some(33), Some(30)),
            ]
        );
        assert_eq!((p.samples, p.measure.as_str(), p.unit), (10, "cpu", Unit::Nanoseconds));
        assert_eq!(
            (p.recorded_at, p.recorded_on.as_str()),
            (Some(1_796_000_000_123), "shop")
        );
        assert!(looks_like(&small()));
        assert!(!looks_like(b"\x0amain 12"));
    }

    #[test]
    fn the_preferred_type_is_used() {
        let mut file = small();
        int(&mut file, 14, 1);
        let p = read(&file).unwrap();
        assert_eq!(
            (p.unit, p.total(), p.measure.as_str()),
            (Unit::Samples, 10.0, "samples")
        );
    }

    #[test]
    fn wrong_files_say_what_is_wrong() {
        let extra = |field: u64, body: &[u8]| {
            let mut file = small();
            message(&mut file, field, body);
            read(&file).unwrap_err().to_string()
        };
        assert!(extra(2, &numbers(&[(1, 9), (2, 1), (2, 1)])).contains("location 9"));
        assert!(extra(2, &numbers(&[(1, 1), (2, 1)])).contains("1 values but measured 2"));
        assert!(extra(2, &numbers(&[(1, 1), (2, 1), (2, u64::MAX)])).contains("negative"));
        assert!(extra(1, &numbers(&[(1, 99), (2, 1)])).contains("text 99"));
        assert!(read(&small()[..small().len() - 3])
            .unwrap_err()
            .to_string()
            .contains("cut off"));
    }
}
