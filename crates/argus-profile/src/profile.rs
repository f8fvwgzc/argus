//! One model for every profile format, and the builder the readers fill.

use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::HashMap;

/// Largest file that is read, also after unpacking.
pub const MAX_BYTES: usize = 64 << 20;
/// Most nodes a [`Profile`] holds. The calls with the smallest shares are joined
/// into [`OTHER`] under their caller.
pub const MAX_NODES: usize = 50_000;
/// Deepest call that is kept. What lies deeper is joined into [`OTHER`].
pub const MAX_DEPTH: usize = 2_000;
/// Name of the frame that stands for calls that were joined.
pub const OTHER: &str = "(other)";
/// Name of the root frame.
const ALL: &str = "(all)";

/// Most different calls kept while a file is read. A real profile of 25,000
/// samples has about as many.
const MAX_CALLS: usize = 2_000_000;
/// Most different functions and lines.
const MAX_FRAMES: usize = 1_000_000;
/// Most steps from a caller to a callee. Ends the reading of a file made to take long.
const MAX_STEPS: u64 = 300_000_000;

/// The formats that are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// One stack per line, `a;b;c 12`: Brendan Gregg's collapsed stacks, inferno, `py-spy --format raw`.
    Folded,
    Speedscope,
    /// V8's `.cpuprofile`: `node --cpu-prof`, Chrome's developer tools, Deno.
    CpuProfile,
    /// Google's pprof: Go's `runtime/pprof` and many others.
    Pprof,
    /// The Firefox Profiler's processed format, also written by samply.
    Firefox,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Folded => "folded stacks",
            Format::Speedscope => "speedscope",
            Format::CpuProfile => "V8 .cpuprofile",
            Format::Pprof => "pprof",
            Format::Firefox => "Firefox Profiler or samply",
        }
    }
}

/// What a weight counts. Every unit of time is turned into nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Samples,
    Nanoseconds,
    Bytes,
    /// Objects, events or anything else the file counts.
    Count,
}

/// A function, or one line of it, as the profiler names it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Frame {
    pub name: String,
    /// As written in the file: an absolute path, a path relative to something, or a URL.
    pub file: Option<String>,
    /// The line that ran.
    pub line: Option<u32>,
    /// The first line of the function, where the profiler writes that one.
    pub start: Option<u32>,
    /// Column of that first line, from 0.
    pub column: Option<u32>,
    /// The binary or shared library the code is in.
    pub library: Option<String>,
}

impl Frame {
    pub fn named(name: impl Into<String>) -> Frame {
        Frame {
            name: name.into(),
            ..Frame::default()
        }
    }

    /// Two frames with the same key are one function, whatever line ran.
    pub(crate) fn function(&self) -> (&str, &Option<String>, &Option<u32>, &Option<u32>, &Option<String>) {
        (&self.name, &self.file, &self.start, &self.column, &self.library)
    }
}

/// One call: a frame under the calls that led to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    /// Index in [`Profile::frames`].
    pub frame: u32,
    /// Index of the caller in [`Profile::nodes`], always smaller than the node's own. The root is its own parent.
    pub parent: u32,
    /// The root has depth 0.
    pub depth: u32,
    /// Weight of the samples that ended here.
    pub own: f64,
    /// `own` and everything below.
    pub total: f64,
    /// The lines `own` was spent on, where the file counts them per call and not
    /// per frame (V8). A line may lie outside the function: V8 writes the lines of
    /// a function it inlined under the caller's name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<(u32, f64)>,
}

/// A recorded profile as a call tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub format: Format,
    /// Name the file gives the recording, or "".
    pub title: String,
    pub unit: Unit,
    /// What was measured, in the file's own word (`cpu`, `inuse_space`), or "".
    pub measure: String,
    /// How many samples stand behind the weights: how much a share can be trusted.
    pub samples: u64,
    /// False when the file writes the begin and end of each call. `samples` is then
    /// the number of stretches between two such events.
    pub sampled: bool,
    /// Milliseconds since 1970 in UTC, when the file says it. A caller that knows
    /// it from elsewhere (the time of the file) may fill it in.
    pub recorded_at: Option<i64>,
    /// The program and the system it ran on, when the file says it. Never a host name.
    pub recorded_on: String,
    pub frames: Vec<Frame>,
    /// Callers before the calls they make; `nodes[0]` is the root.
    pub nodes: Vec<Node>,
    /// Calls that were joined into [`OTHER`] because they were the smallest.
    pub folded: usize,
    /// Samples whose stack was deeper than [`MAX_DEPTH`].
    pub cut: u64,
    /// What was left out while reading, each a sentence for a person.
    pub notes: Vec<String>,
}

impl Profile {
    pub fn total(&self) -> f64 {
        self.nodes.first().map_or(0.0, |root| root.total)
    }
}

/// What a reader knows beside the stacks.
pub(crate) struct Head {
    pub format: Format,
    pub title: String,
    pub unit: Unit,
    pub measure: String,
    pub samples: u64,
    pub sampled: bool,
    pub recorded_at: Option<i64>,
    pub recorded_on: String,
    pub notes: Vec<String>,
}

impl Head {
    pub fn new(format: Format, unit: Unit) -> Head {
        Head {
            format,
            title: String::new(),
            unit,
            measure: String::new(),
            samples: 0,
            sampled: true,
            recorded_at: None,
            recorded_on: String::new(),
            notes: Vec::new(),
        }
    }
}

struct Call {
    frame: u32,
    parent: u32,
    depth: u32,
    own: f64,
    /// Stands for everything deeper than [`MAX_DEPTH`].
    deeper: bool,
}

/// Collects stacks into a call tree.
pub(crate) struct Builder {
    frames: HashMap<Frame, u32>,
    calls: Vec<Call>,
    callees: HashMap<(u32, u32), u32>,
    lines: HashMap<u32, Vec<(u32, f64)>>,
    steps: u64,
    cut: u64,
}

/// The root call, the caller of every stack.
pub(crate) const ROOT: u32 = 0;
const ALL_FRAME: u32 = 0;
const OTHER_FRAME: u32 = 1;

impl Builder {
    pub fn new() -> Builder {
        Builder {
            frames: HashMap::from([(Frame::named(ALL), ALL_FRAME), (Frame::named(OTHER), OTHER_FRAME)]),
            calls: vec![Call {
                frame: ALL_FRAME,
                parent: ROOT,
                depth: 0,
                own: 0.0,
                deeper: false,
            }],
            callees: HashMap::new(),
            lines: HashMap::new(),
            steps: 0,
            cut: 0,
        }
    }

    pub fn frame(&mut self, frame: Frame) -> Result<u32> {
        let next = self.frames.len() as u32;
        let id = *self.frames.entry(frame).or_insert(next);
        ensure!(
            self.frames.len() <= MAX_FRAMES,
            "The profile names more than {MAX_FRAMES} functions and lines. Record a shorter time."
        );
        Ok(id)
    }

    /// The call of `frame` from `caller`.
    pub fn callee(&mut self, caller: u32, frame: u32) -> Result<u32> {
        self.steps += 1;
        ensure!(
            self.steps <= MAX_STEPS,
            "The stacks of this profile are too many and too deep to read. Record a shorter time."
        );
        let (depth, deeper) = match self.calls.get(caller as usize) {
            Some(call) => (call.depth as usize + 1, call.deeper),
            None => bail!("The profile refers to a call it does not hold."),
        };
        if deeper {
            return Ok(caller);
        }
        let deeper = depth >= MAX_DEPTH;
        let frame = if deeper { OTHER_FRAME } else { frame };
        let next = self.calls.len() as u32;
        let id = *self.callees.entry((caller, frame)).or_insert(next);
        if id == next {
            ensure!(
                self.calls.len() < MAX_CALLS,
                "The profile holds more than {MAX_CALLS} different calls. Record a shorter time or fewer threads."
            );
            self.calls.push(Call {
                frame,
                parent: caller,
                depth: depth as u32,
                own: 0.0,
                deeper,
            });
        }
        Ok(id)
    }

    /// Adds the weight of samples that ended in `call`.
    pub fn weigh(&mut self, call: u32, weight: f64) -> Result<()> {
        check_weight(weight)?;
        let Some(found) = self.calls.get_mut(call as usize) else {
            bail!("The profile refers to a call it does not hold.")
        };
        found.own += weight;
        if found.deeper && weight > 0.0 {
            self.cut += 1;
        }
        Ok(())
    }

    /// The lines the own weight of `call` was spent on.
    pub fn lines(&mut self, call: u32, lines: Vec<(u32, f64)>) {
        if !lines.is_empty() && !self.calls.get(call as usize).is_some_and(|c| c.deeper) {
            self.lines.entry(call).or_default().extend(lines);
        }
    }

    pub fn finish(mut self, head: Head) -> Result<Profile> {
        // A callee is always made after its caller, so one pass from the end adds everything up.
        let mut total: Vec<f64> = self.calls.iter().map(|c| c.own).collect();
        for i in (1..self.calls.len()).rev() {
            total[self.calls[i].parent as usize] += total[i];
        }
        ensure!(total[0] > 0.0, "The profile holds no samples.");
        ensure!(
            total[0].is_finite(),
            "The weights of this profile are too large to add up."
        );

        let (keep, folded) = keep_largest(&self.calls, &total, MAX_NODES);
        // The weight of the callees that are not kept, per caller.
        let mut joined = vec![0.0f64; self.calls.len()];
        let mut first = vec![u32::MAX; self.calls.len()];
        let mut next = vec![u32::MAX; self.calls.len()];
        for i in (1..self.calls.len()).rev() {
            let parent = self.calls[i].parent as usize;
            if keep[i] {
                next[i] = first[parent];
                first[parent] = i as u32;
            } else if keep[parent] {
                joined[parent] += total[i];
            }
        }

        let mut names: Vec<Option<Frame>> = vec![None; self.frames.len()];
        for (frame, id) in self.frames.drain() {
            names[id as usize] = Some(frame);
        }
        let mut frames: Vec<Frame> = Vec::new();
        let mut place = vec![u32::MAX; names.len()];
        let mut use_frame = |id: u32| {
            let at = &mut place[id as usize];
            if *at == u32::MAX {
                *at = frames.len() as u32;
                frames.push(names[id as usize].take().unwrap_or_default());
            }
            *at
        };

        let mut nodes: Vec<Node> = Vec::new();
        let mut waiting: Vec<(u32, u32)> = vec![(ROOT, 0)];
        while let Some((call, parent)) = waiting.pop() {
            if next[call as usize] != u32::MAX {
                waiting.push((next[call as usize], parent));
            }
            let at = nodes.len() as u32;
            let c = &self.calls[call as usize];
            nodes.push(Node {
                frame: use_frame(c.frame),
                parent,
                depth: c.depth,
                own: c.own,
                total: total[call as usize],
                lines: sum_lines(self.lines.remove(&call).unwrap_or_default()),
            });
            let joined = joined[call as usize];
            if joined > 0.0 {
                nodes.push(Node {
                    frame: use_frame(OTHER_FRAME),
                    parent: at,
                    depth: c.depth + 1,
                    own: joined,
                    total: joined,
                    lines: Vec::new(),
                });
            }
            if first[call as usize] != u32::MAX {
                waiting.push((first[call as usize], at));
            }
        }
        let mut notes = head.notes;
        if folded > 0 {
            notes.push(format!(
                "{folded} calls with the smallest shares are joined into \"{OTHER}\" under their caller."
            ));
        }
        if self.cut > 0 {
            notes.push(format!(
                "Calls deeper than {MAX_DEPTH} are joined into \"{OTHER}\": {} stacks.",
                self.cut
            ));
        }
        Ok(Profile {
            format: head.format,
            title: head.title,
            unit: head.unit,
            measure: head.measure,
            samples: head.samples,
            sampled: head.sampled,
            recorded_at: head.recorded_at,
            recorded_on: head.recorded_on,
            frames,
            nodes,
            folded,
            cut: self.cut,
            notes,
        })
    }
}

/// A weight that can be drawn.
pub(crate) fn check_weight(weight: f64) -> Result<()> {
    ensure!(weight.is_finite(), "The profile holds a weight that is not a number.");
    ensure!(
        weight >= 0.0,
        "The profile holds negative weights: it is a difference between two profiles, not one recording."
    );
    Ok(())
}

/// One entry per line, in the order of the lines.
fn sum_lines(mut lines: Vec<(u32, f64)>) -> Vec<(u32, f64)> {
    lines.sort_by_key(|(line, _)| *line);
    lines.dedup_by(|later, kept| {
        let same = later.0 == kept.0;
        if same {
            kept.1 += later.1;
        }
        same
    });
    lines
}

/// Which calls stay when at most `limit` nodes may be written, and how many with
/// a weight do not. A caller weighs at least as much as each of its callees, so
/// the heaviest calls always form one tree. Each caller that loses a callee needs
/// one more node for [`OTHER`].
fn keep_largest(calls: &[Call], total: &[f64], limit: usize) -> (Vec<bool>, usize) {
    let weighed: Vec<u32> = (0..calls.len() as u32).filter(|&i| total[i as usize] > 0.0).collect();
    let mut keep = vec![false; calls.len()];
    if weighed.len() <= limit {
        for i in weighed {
            keep[i as usize] = true;
        }
        return (keep, 0);
    }
    let mut missing = vec![0u32; calls.len()];
    for &i in weighed.iter().skip(1) {
        missing[calls[i as usize].parent as usize] += 1;
    }
    let mut order = weighed;
    // A caller comes before its callees also when they weigh the same.
    order.sort_by(|&a, &b| {
        let weights = total[b as usize].total_cmp(&total[a as usize]);
        weights.then(a.cmp(&b))
    });
    let mut written = 0usize;
    let mut kept = 0usize;
    for &i in &order {
        let (i, parent) = (i as usize, calls[i as usize].parent as usize);
        let mut after = written + 1 + usize::from(missing[i] > 0);
        if i != ROOT as usize && missing[parent] == 1 {
            after -= 1;
        }
        if after > limit {
            break;
        }
        if i != ROOT as usize {
            missing[parent] -= 1;
        }
        keep[i] = true;
        written = after;
        kept += 1;
    }
    let folded = order.len() - kept;
    (keep, folded)
}

/// The order in which nodes are written is not needed by a reader; sorting by
/// weight is, for lists. Heaviest first, then as given.
pub(crate) fn heaviest_first<T>(items: &mut [T], weight: impl Fn(&T) -> f64) {
    items.sort_by_key(|item| Reverse(ordered(weight(item))));
}

/// A finite weight as a number that has an order.
fn ordered(weight: f64) -> u64 {
    // Weights are never negative, and the bits of such floats order as the floats do.
    weight.max(0.0).to_bits()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(stacks: &[(&[&str], f64)]) -> Result<Profile> {
        let mut b = Builder::new();
        for (stack, weight) in stacks {
            let mut at = ROOT;
            for name in *stack {
                let frame = b.frame(Frame::named(*name))?;
                at = b.callee(at, frame)?;
            }
            b.weigh(at, *weight)?;
        }
        b.finish(Head::new(Format::Folded, Unit::Samples))
    }

    fn path(p: &Profile, node: usize) -> String {
        let mut names = Vec::new();
        let mut at = node;
        while at != 0 {
            names.push(p.frames[p.nodes[at].frame as usize].name.clone());
            at = p.nodes[at].parent as usize;
        }
        names.reverse();
        names.join(";")
    }

    fn rows(p: &Profile) -> Vec<(String, f64, f64)> {
        (0..p.nodes.len())
            .map(|i| (path(p, i), p.nodes[i].own, p.nodes[i].total))
            .collect()
    }

    #[test]
    fn a_tree_has_own_and_total_weights() {
        let p = build(&[
            (&["main", "parse"], 3.0),
            (&["main"], 1.0),
            (&["main", "save", "parse"], 2.0),
            (&["main", "parse"], 4.0),
        ])
        .unwrap();
        let expected = [
            ("", 0.0, 10.0),
            ("main", 1.0, 10.0),
            ("main;parse", 7.0, 7.0),
            ("main;save", 0.0, 2.0),
            ("main;save;parse", 2.0, 2.0),
        ];
        assert_eq!(rows(&p), expected.map(|(a, b, c)| (a.to_string(), b, c)));
        assert_eq!(p.frames[0].name, "(all)");
        assert_eq!(p.nodes[0].parent, 0);
        assert!(p
            .nodes
            .iter()
            .skip(1)
            .enumerate()
            .all(|(i, n)| (n.parent as usize) < i + 1));
        assert_eq!((p.folded, p.cut, p.notes.len()), (0, 0, 0));
    }

    #[test]
    fn calls_without_weight_and_unused_frames_are_left_out() {
        let mut b = Builder::new();
        let (used, unused) = (b.frame(Frame::named("a")).unwrap(), b.frame(Frame::named("b")).unwrap());
        let a = b.callee(ROOT, used).unwrap();
        b.callee(a, unused).unwrap();
        b.weigh(a, 2.0).unwrap();
        let p = b.finish(Head::new(Format::Folded, Unit::Samples)).unwrap();
        assert_eq!(
            p.frames.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            ["(all)", "a"]
        );
        assert_eq!(p.nodes.len(), 2);
    }

    #[test]
    fn a_profile_without_weight_is_an_error() {
        for stacks in [&[][..], &[(&["main"][..], 0.0)][..]] {
            assert_eq!(build(stacks).unwrap_err().to_string(), "The profile holds no samples.");
        }
        for weight in [f64::NAN, f64::INFINITY, -1.0] {
            assert!(build(&[(&["main"], weight)]).is_err(), "{weight}");
        }
        assert!(build(&[(&["a"], 1e308), (&["b"], 1e308)]).is_err());
    }

    #[test]
    fn the_smallest_calls_are_joined_under_their_caller() {
        // 300 callers with 300 callees each: 90,300 calls under main.
        let mut b = Builder::new();
        let main = b.frame(Frame::named("main")).unwrap();
        let main = b.callee(ROOT, main).unwrap();
        let mut sum = 0.0;
        for i in 0..300u32 {
            let outer = b.frame(Frame::named(format!("outer{i}"))).unwrap();
            let outer = b.callee(main, outer).unwrap();
            for j in 0..300u32 {
                let inner = b.frame(Frame::named(format!("inner{j}"))).unwrap();
                let inner = b.callee(outer, inner).unwrap();
                let weight = f64::from(1 + i * j);
                b.weigh(inner, weight).unwrap();
                sum += weight;
            }
        }
        let p = b.finish(Head::new(Format::Folded, Unit::Samples)).unwrap();
        assert!(
            p.nodes.len() <= MAX_NODES && p.nodes.len() > MAX_NODES - 3,
            "{}",
            p.nodes.len()
        );
        assert_eq!(p.total(), sum);
        assert_eq!(p.nodes.iter().map(|n| n.own).sum::<f64>(), sum);
        let other = p.frames.iter().position(|f| f.name == OTHER).unwrap() as u32;
        let others = p.nodes.iter().filter(|n| n.frame == other).count();
        assert_eq!(p.folded, 90_302 - (p.nodes.len() - others));
        // Nothing that was kept is lighter than what was joined away, and every total still holds.
        let smallest = p
            .nodes
            .iter()
            .filter(|n| n.frame != other)
            .map(|n| n.total)
            .fold(f64::MAX, f64::min);
        assert!(smallest > 1.0);
        let mut sums: Vec<f64> = p.nodes.iter().map(|n| n.own).collect();
        for i in (1..p.nodes.len()).rev() {
            sums[p.nodes[i].parent as usize] += sums[i];
        }
        assert!(p.nodes.iter().zip(&sums).all(|(n, s)| n.total == *s));
        assert_eq!(p.notes.len(), 1);
    }

    #[test]
    fn a_very_deep_stack_is_cut_and_counted() {
        let mut b = Builder::new();
        let f = b.frame(Frame::named("f")).unwrap();
        let mut at = ROOT;
        for _ in 0..1_000_000 {
            at = b.callee(at, f).unwrap();
        }
        b.weigh(at, 5.0).unwrap();
        let p = b.finish(Head::new(Format::Folded, Unit::Samples)).unwrap();
        assert_eq!(p.nodes.last().unwrap().depth as usize, MAX_DEPTH);
        assert_eq!(p.frames[p.nodes.last().unwrap().frame as usize].name, OTHER);
        assert_eq!((p.total(), p.cut, p.nodes.len()), (5.0, 1, MAX_DEPTH + 1));
    }

    #[test]
    fn too_many_calls_are_refused() {
        let mut b = Builder::new();
        let f = b.frame(Frame::named("f")).unwrap();
        let g = b.frame(Frame::named("g")).unwrap();
        let mut made = Vec::from([ROOT]);
        let mut next = 0;
        let error = loop {
            let at = made[next];
            next += 1;
            match b.callee(at, f).and_then(|a| b.callee(at, g).map(|c| (a, c))) {
                Ok((a, c)) => made.extend([a, c]),
                Err(e) => break e.to_string(),
            }
        };
        assert!(
            error.starts_with("The profile holds more than 2000000 different calls"),
            "{error}"
        );
    }
}
