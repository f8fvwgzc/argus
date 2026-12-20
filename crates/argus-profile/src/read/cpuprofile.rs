//! V8's `.cpuprofile`: a tree of functions, and which of them ran at each tick.

use crate::profile::{Builder, Format, Frame, Head, Profile, Unit, ROOT};
use anyhow::{bail, ensure, Result};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    nodes: Vec<Written>,
    #[serde(default)]
    samples: Option<Vec<u64>>,
    #[serde(default)]
    time_deltas: Option<Vec<f64>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Written {
    id: u64,
    call_frame: CallFrame,
    #[serde(default)]
    hit_count: Option<f64>,
    #[serde(default)]
    children: Option<Vec<u64>>,
    /// Older files and traces name the caller instead of the callees.
    #[serde(default)]
    parent: Option<u64>,
    #[serde(default)]
    position_ticks: Option<Vec<Tick>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CallFrame {
    #[serde(default)]
    function_name: String,
    #[serde(default)]
    url: String,
    /// From 0; -1 for code that is not JavaScript.
    #[serde(default = "none")]
    line_number: f64,
    #[serde(default = "none")]
    column_number: f64,
}

fn none() -> f64 {
    -1.0
}

#[derive(Deserialize)]
struct Tick {
    line: f64,
    ticks: f64,
}

pub(super) fn read(bytes: &[u8]) -> Result<Profile> {
    let file: File = super::json(bytes)?;
    let mut place: HashMap<u64, usize> = HashMap::with_capacity(file.nodes.len());
    for (i, node) in file.nodes.iter().enumerate() {
        ensure!(
            place.insert(node.id, i).is_none(),
            "The CPU profile holds node {} twice.",
            node.id
        );
    }

    let (weights, unit, samples, idle) = weigh(&file, &place)?;
    let calls = tree(&file.nodes, &place)?;
    let mut builder = Builder::new();
    let mut ids: Vec<u32> = vec![ROOT; file.nodes.len()];
    for (i, caller) in calls {
        let node = &file.nodes[i];
        let caller = caller.map_or(ROOT, |c| ids[c]);
        if caller == ROOT && node.call_frame.function_name == "(root)" {
            continue;
        }
        let frame = builder.frame(frame(&node.call_frame))?;
        ids[i] = builder.callee(caller, frame)?;
        let weight = weights[i];
        if node.call_frame.function_name == "(idle)" || weight == 0.0 {
            continue;
        }
        builder.weigh(ids[i], weight)?;
        builder.lines(ids[i], lines(node, weight)?);
    }
    let mut head = Head::new(Format::CpuProfile, unit);
    head.samples = samples;
    head.measure = "wall".into();
    if idle > 0 {
        head.notes
            .push(format!("Samples left out because the program waited: {idle}."));
    }
    builder.finish(head)
}

/// The weight of every node, the unit, the number of samples that count, and those that were idle.
fn weigh(file: &File, place: &HashMap<u64, usize>) -> Result<(Vec<f64>, Unit, u64, u64)> {
    let is_idle = |i: usize| file.nodes[i].call_frame.function_name == "(idle)";
    let mut weights = vec![0.0; file.nodes.len()];
    let (mut samples, mut idle) = (0u64, 0u64);
    if let (Some(ids), Some(deltas)) = (file.samples.as_deref(), file.time_deltas.as_deref()) {
        if !ids.is_empty() {
            ensure!(
                ids.len() == deltas.len(),
                "The CPU profile has {} samples but {} times.",
                ids.len(),
                deltas.len()
            );
            for (k, id) in ids.iter().enumerate() {
                let Some(&i) = place.get(id) else {
                    bail!("The CPU profile refers to node {id}, which it does not hold.")
                };
                // `deltas[k]` is the time before sample k, so a sample lasts until the next one.
                // V8 writes small negative times when two threads read the clock.
                let next = deltas.get(k + 1).copied().unwrap_or(0.0);
                ensure!(next.is_finite(), "The CPU profile holds a time that is not a number.");
                weights[i] += next.max(0.0) * 1e3;
                if is_idle(i) {
                    idle += 1;
                } else {
                    samples += 1;
                }
            }
            return Ok((weights, Unit::Nanoseconds, samples, idle));
        }
    }
    for (i, node) in file.nodes.iter().enumerate() {
        let hits = node.hit_count.unwrap_or(0.0);
        crate::profile::check_weight(hits)?;
        weights[i] = hits;
        if is_idle(i) {
            idle = idle.saturating_add(hits as u64);
        } else {
            samples = samples.saturating_add(hits as u64);
        }
    }
    Ok((weights, Unit::Samples, samples, idle))
}

/// Every node with its caller, callers first.
fn tree(nodes: &[Written], place: &HashMap<u64, usize>) -> Result<Vec<(usize, Option<usize>)>> {
    let mut caller: Vec<Option<usize>> = vec![None; nodes.len()];
    let mut callees: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    let missing = |id: u64| format!("The CPU profile refers to node {id}, which it does not hold.");
    let mut link = |from: usize, to: usize| -> Result<()> {
        match caller[to] {
            Some(known) if known == from => {}
            Some(_) => bail!("The CPU profile gives node {} two callers.", nodes[to].id),
            None => {
                caller[to] = Some(from);
                callees[from].push(to);
            }
        }
        Ok(())
    };
    for (i, node) in nodes.iter().enumerate() {
        for id in node.children.iter().flatten() {
            let Some(&to) = place.get(id) else { bail!(missing(*id)) };
            link(i, to)?;
        }
        if let Some(id) = node.parent {
            let Some(&from) = place.get(&id) else {
                bail!(missing(id))
            };
            link(from, i)?;
        }
    }
    let mut order = Vec::with_capacity(nodes.len());
    let mut waiting: Vec<usize> = (0..nodes.len()).rev().filter(|&i| caller[i].is_none()).collect();
    while let Some(i) = waiting.pop() {
        order.push((i, caller[i]));
        waiting.extend(callees[i].iter().rev());
    }
    ensure!(order.len() == nodes.len(), "The calls of the CPU profile form a ring.");
    Ok(order)
}

fn frame(call: &CallFrame) -> Frame {
    let name = if call.function_name.is_empty() {
        "(anonymous)"
    } else {
        &call.function_name
    };
    let start = super::line(call.line_number as i64 + 1).filter(|_| call.line_number >= 0.0);
    Frame {
        file: Some(call.url.clone()).filter(|u| !u.is_empty()),
        start,
        column: start.and_then(|_| u32::try_from(call.column_number as i64).ok()),
        ..Frame::named(name)
    }
}

/// The weight of a node, spread over the lines as its ticks are.
fn lines(node: &Written, weight: f64) -> Result<Vec<(u32, f64)>> {
    let ticks = node.position_ticks.as_deref().unwrap_or_default();
    for tick in ticks {
        crate::profile::check_weight(tick.ticks)?;
    }
    let sum: f64 = ticks.iter().map(|t| t.ticks).sum();
    if sum <= 0.0 {
        return Ok(Vec::new());
    }
    let place = |t: &Tick| super::line(t.line as i64).map(|line| (line, weight * t.ticks / sum));
    Ok(ticks.iter().filter_map(place).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: &str = r#"{"nodes":[
        {"id":1,"callFrame":{"functionName":"(root)","scriptId":"0","url":"","lineNumber":-1,"columnNumber":-1},"hitCount":0,"children":[2,3,5]},
        {"id":2,"callFrame":{"functionName":"(idle)","scriptId":"0","url":"","lineNumber":-1,"columnNumber":-1},"hitCount":1},
        {"id":3,"callFrame":{"functionName":"","scriptId":"9","url":"file:///srv/shop/app.js","lineNumber":0,"columnNumber":0},"hitCount":1,"children":[4]},
        {"id":4,"callFrame":{"functionName":"total","scriptId":"9","url":"file:///srv/shop/app.js","lineNumber":4,"columnNumber":14},"hitCount":3,"positionTicks":[{"line":6,"ticks":2},{"line":7,"ticks":1}]},
        {"id":5,"callFrame":{"functionName":"(program)","scriptId":"0","url":"","lineNumber":-1,"columnNumber":-1},"hitCount":0}],
        "startTime":100,"endTime":190,"samples":[3,4,4,2,4],"timeDeltas":[5,10,20,30,40]}"#;

    fn rows(p: &Profile) -> Vec<(&str, f64, f64)> {
        p.nodes
            .iter()
            .map(|n| (p.frames[n.frame as usize].name.as_str(), n.own, n.total))
            .collect()
    }

    #[test]
    fn a_sample_lasts_until_the_next_one() {
        let p = read(SMALL.as_bytes()).unwrap();
        assert_eq!(
            rows(&p),
            [("(all)", 0.0, 60e3), ("(anonymous)", 10e3, 60e3), ("total", 50e3, 50e3)]
        );
        assert_eq!((p.unit, p.samples, p.notes.len()), (Unit::Nanoseconds, 4, 1));
        let total = &p.frames[2];
        assert_eq!((total.start, total.column, total.line), (Some(5), Some(14), None));
        let lines: Vec<(u32, i64)> = p.nodes[2].lines.iter().map(|(l, w)| (*l, w.round() as i64)).collect();
        assert_eq!(lines, [(6, 33_333), (7, 16_667)]);
    }

    #[test]
    fn without_samples_the_hits_count() {
        let text = SMALL.replace(r#","samples":[3,4,4,2,4],"timeDeltas":[5,10,20,30,40]"#, "");
        let p = read(text.as_bytes()).unwrap();
        assert_eq!(
            rows(&p),
            [("(all)", 0.0, 4.0), ("(anonymous)", 1.0, 4.0), ("total", 3.0, 3.0)]
        );
        assert_eq!((p.unit, p.samples), (Unit::Samples, 4));
    }

    #[test]
    fn wrong_files_say_what_is_wrong() {
        let cases = [
            (
                SMALL.replace("[2,3,5]", "[2,3,5,77]"),
                "node 77, which it does not hold",
            ),
            (
                SMALL.replace("\"samples\":[3,", "\"samples\":[42,"),
                "node 42, which it does not hold",
            ),
            (SMALL.replace("\"children\":[4]", "\"children\":[4,5]"), "two callers"),
            (
                SMALL
                    .replace("\"hitCount\":3,", "\"hitCount\":3,\"children\":[3],")
                    .replace("[2,3,5]", "[2,5]"),
                "ring",
            ),
            (SMALL.replace("\"id\":5", "\"id\":4"), "node 4 twice"),
            (SMALL.replace("[5,10,20,30,40]", "[5,10]"), "5 samples but 2 times"),
            (SMALL.replace("\"nodes\":[", "\"nodes\":{"), "expected"),
        ];
        for (text, expected) in cases {
            let error = read(text.as_bytes()).unwrap_err().to_string();
            assert!(error.contains(expected), "{error} / {expected}");
        }
    }
}
