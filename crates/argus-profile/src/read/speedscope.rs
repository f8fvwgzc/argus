//! speedscope's own file format: <https://www.speedscope.app/file-format-schema.json>.

use crate::profile::{check_weight, Builder, Format, Frame, Head, Profile, Unit, ROOT};
use anyhow::{anyhow, bail, ensure, Result};
use serde::Deserialize;

#[derive(Deserialize)]
struct File {
    shared: Shared,
    profiles: Vec<Recording>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    exporter: Option<String>,
    #[serde(default, rename = "activeProfileIndex")]
    active: Option<u32>,
}

#[derive(Deserialize)]
struct Shared {
    frames: Vec<Written>,
}

#[derive(Deserialize)]
struct Written {
    name: String,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    line: Option<f64>,
    #[serde(default)]
    col: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recording {
    r#type: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    start_value: f64,
    #[serde(default)]
    end_value: Option<f64>,
    #[serde(default)]
    samples: Vec<Vec<u32>>,
    #[serde(default)]
    weights: Vec<f64>,
    #[serde(default)]
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Event {
    r#type: String,
    at: f64,
    frame: u32,
}

pub(super) fn read(bytes: &[u8]) -> Result<Profile> {
    let file: File = super::json(bytes)?;
    let active = file.active.unwrap_or(0) as usize;
    let Some(chosen) = file.profiles.get(active).or(file.profiles.first()) else {
        bail!("The speedscope file holds no profile.")
    };
    let (unit, factor) = unit(&chosen.unit)?;
    let chosen_unit = chosen.unit.clone();

    // speedscope writes the first line of a function when it converts another
    // format; the profilers that write this format themselves give the line that ran.
    let first_lines = file.exporter.as_deref().is_some_and(|e| e.starts_with("speedscope"));
    let mut builder = Builder::new();
    let mut frames = Vec::with_capacity(file.shared.frames.len());
    for f in file.shared.frames {
        let line = f.line.and_then(|l| super::line(l as i64));
        let column = f.col.and_then(|c| u32::try_from(c as i64).ok());
        frames.push(builder.frame(Frame {
            name: f.name,
            file: f.file.filter(|f| !f.is_empty()),
            line: line.filter(|_| !first_lines),
            start: line.filter(|_| first_lines),
            column: column.filter(|_| first_lines && line.is_some()),
            library: None,
        })?);
    }

    let mut head = Head::new(Format::Speedscope, unit);
    head.title = [file.name, chosen.name.clone()]
        .into_iter()
        .flatten()
        .find(|t| !t.is_empty())
        .unwrap_or_default();
    let mut other_units = 0;
    for recording in &file.profiles {
        if recording.unit != chosen_unit {
            other_units += 1;
            continue;
        }
        match recording.r#type.as_str() {
            "sampled" => {
                let samples = sampled(recording, factor, &frames, &mut builder)?;
                // Equal stacks are often written once with their number as the weight.
                let samples = if unit == Unit::Samples {
                    samples.1 as u64
                } else {
                    samples.0
                };
                head.samples = head.samples.saturating_add(samples);
            }
            "evented" => {
                let stretches = evented(recording, factor, &frames, &mut builder)?;
                head.samples = head.samples.saturating_add(stretches);
                head.sampled = false;
            }
            other => bail!("The speedscope file holds a profile of the unknown type {other:?}."),
        }
    }
    if other_units > 0 {
        head.notes.push(format!(
            "{other_units} profiles of this file count in another unit and are left out."
        ));
    }
    builder.finish(head)
}

/// The unit, and what a weight is multiplied with.
fn unit(name: &str) -> Result<(Unit, f64)> {
    Ok(match name {
        "" | "none" => (Unit::Samples, 1.0),
        "nanoseconds" => (Unit::Nanoseconds, 1.0),
        "microseconds" => (Unit::Nanoseconds, 1e3),
        "milliseconds" => (Unit::Nanoseconds, 1e6),
        "seconds" => (Unit::Nanoseconds, 1e9),
        "bytes" => (Unit::Bytes, 1.0),
        other => bail!("The speedscope file counts in the unknown unit {other:?}."),
    })
}

fn frame_of(frames: &[u32], index: u32) -> Result<u32> {
    let found = frames.get(index as usize).copied();
    found.ok_or_else(|| {
        anyhow!(
            "The speedscope file refers to frame {index}, but lists only {}.",
            frames.len()
        )
    })
}

/// The number of samples with a weight, and the sum of the weights.
fn sampled(recording: &Recording, factor: f64, frames: &[u32], builder: &mut Builder) -> Result<(u64, f64)> {
    let (samples, weights) = (&recording.samples, &recording.weights);
    ensure!(
        samples.len() == weights.len(),
        "The speedscope file has {} samples but {} weights.",
        samples.len(),
        weights.len()
    );
    let (mut count, mut sum) = (0, 0.0);
    for (stack, weight) in samples.iter().zip(weights) {
        check_weight(*weight)?;
        if stack.is_empty() || *weight == 0.0 {
            continue;
        }
        let mut call = ROOT;
        for index in stack {
            call = builder.callee(call, frame_of(frames, *index)?)?;
        }
        builder.weigh(call, weight * factor)?;
        count += 1;
        sum += weight;
    }
    Ok((count, sum))
}

/// The number of stretches between two events in which something ran.
fn evented(recording: &Recording, factor: f64, frames: &[u32], builder: &mut Builder) -> Result<u64> {
    let mut open: Vec<(u32, u32)> = Vec::new();
    let mut last = recording.start_value;
    let mut count = 0;
    let mut pass = |open: &[(u32, u32)], at: f64, last: &mut f64, builder: &mut Builder| -> Result<()> {
        ensure!(
            at.is_finite() && at >= *last,
            "The events of the speedscope file do not follow each other in time."
        );
        if let Some((_, call)) = open.last() {
            if at > *last {
                builder.weigh(*call, (at - *last) * factor)?;
                count += 1;
            }
        }
        *last = at;
        Ok(())
    };
    for event in &recording.events {
        pass(&open, event.at, &mut last, builder)?;
        match event.r#type.as_str() {
            "O" => {
                let caller = open.last().map_or(ROOT, |(_, call)| *call);
                open.push((event.frame, builder.callee(caller, frame_of(frames, event.frame)?)?));
            }
            "C" => match open.pop() {
                Some((frame, _)) if frame == event.frame => {}
                _ => bail!(
                    "The speedscope file closes frame {}, which is not the last one it opened.",
                    event.frame
                ),
            },
            other => bail!("The speedscope file holds an event of the unknown type {other:?}."),
        }
    }
    if let Some(end) = recording.end_value {
        if !open.is_empty() {
            pass(&open, end, &mut last, builder)?;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(profiles: &str) -> String {
        format!(
            r#"{{"$schema":"https://www.speedscope.app/file-format-schema.json",
            "shared":{{"frames":[{{"name":"main","file":"shop/app.py","line":3}},{{"name":"parse","file":"shop/cart.py","line":12}},{{"name":"save"}}]}},
            "profiles":[{profiles}]}}"#
        )
    }

    fn rows(p: &Profile) -> Vec<(&str, f64, f64)> {
        p.nodes
            .iter()
            .map(|n| (p.frames[n.frame as usize].name.as_str(), n.own, n.total))
            .collect()
    }

    #[test]
    fn sampled_profiles_of_all_threads_are_added() {
        let p = read(
            file(
                r#"{"type":"sampled","name":"main","unit":"none","startValue":0,"endValue":6,"samples":[[0,1],[0]],"weights":[4,2]},
                   {"type":"sampled","name":"worker","unit":"none","startValue":0,"endValue":3,"samples":[[0,1],[]],"weights":[3,9]},
                   {"type":"sampled","name":"memory","unit":"bytes","startValue":0,"endValue":3,"samples":[[0,1]],"weights":[3]}"#,
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(rows(&p), [("(all)", 0.0, 9.0), ("main", 2.0, 9.0), ("parse", 7.0, 7.0)]);
        assert_eq!(
            (p.samples, p.sampled, p.title.as_str(), p.notes.len()),
            (9, true, "main", 1)
        );
        assert_eq!((p.frames[1].line, p.frames[1].start), (Some(3), None));
    }

    #[test]
    fn events_become_stretches_of_time() {
        let p = read(
            file(
                r#"{"type":"evented","name":"main","unit":"milliseconds","startValue":10,"endValue":20,"events":[
                {"type":"O","at":10,"frame":0},{"type":"O","at":11,"frame":1},{"type":"C","at":14,"frame":1},
                {"type":"O","at":14,"frame":2},{"type":"C","at":16,"frame":2},{"type":"O","at":17,"frame":1}]}"#,
            )
            .as_bytes(),
        )
        .unwrap();
        let ms = |n: f64| n * 1e6;
        assert_eq!(
            rows(&p),
            [
                ("(all)", 0.0, ms(10.0)),
                ("main", ms(2.0), ms(10.0)),
                ("parse", ms(6.0), ms(6.0)),
                ("save", ms(2.0), ms(2.0))
            ]
        );
        assert_eq!((p.unit, p.samples, p.sampled), (Unit::Nanoseconds, 5, false));
    }

    #[test]
    fn wrong_files_say_what_is_wrong() {
        let evented = |events: &str| {
            file(&format!(
                r#"{{"type":"evented","unit":"none","startValue":0,"endValue":9,"events":[{events}]}}"#
            ))
        };
        let cases = [
            (file(""), "holds no profile"),
            (
                file(r#"{"type":"sampled","unit":"none","samples":[[7]],"weights":[1]}"#),
                "frame 7, but lists only 3",
            ),
            (
                file(r#"{"type":"sampled","unit":"none","samples":[[0]],"weights":[]}"#),
                "1 samples but 0 weights",
            ),
            (
                file(r#"{"type":"sampled","unit":"fortnights","samples":[[0]],"weights":[1]}"#),
                "unknown unit",
            ),
            (file(r#"{"type":"drawn","unit":"none"}"#), "unknown type"),
            (
                file(r#"{"type":"sampled","unit":"none","samples":[[0]],"weights":[-1]}"#),
                "negative weights",
            ),
            (evented(r#"{"type":"C","at":1,"frame":0}"#), "closes frame 0"),
            (
                evented(r#"{"type":"O","at":1,"frame":0},{"type":"O","at":2,"frame":1},{"type":"C","at":3,"frame":0}"#),
                "closes frame 0",
            ),
            (
                evented(r#"{"type":"O","at":5,"frame":0},{"type":"C","at":3,"frame":0}"#),
                "do not follow",
            ),
            (evented(r#"{"type":"X","at":5,"frame":0}"#), "unknown type"),
            (evented(""), "no samples"),
        ];
        for (text, expected) in cases {
            let error = read(text.as_bytes()).unwrap_err().to_string();
            assert!(error.contains(expected), "{error} / {expected}");
        }
    }

    #[test]
    fn a_file_speedscope_converted_holds_first_lines() {
        let text = file(r#"{"type":"sampled","unit":"none","samples":[[0]],"weights":[1]}"#).replacen(
            '{',
            r#"{"exporter":"speedscope@1.20.0","#,
            1,
        );
        let p = read(text.as_bytes()).unwrap();
        assert_eq!((p.frames[1].line, p.frames[1].start), (None, Some(3)));
    }
}
