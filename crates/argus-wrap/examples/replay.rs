//! What `argus wrap` would print for outputs that were recorded: reads one JSON object per line
//! (`command`, `output`, and maybe `exit`, `nested`) and prints the tokens before and after.
//! With `--show` the shortened outputs too.

use argus_proxy::command::pieces;
use argus_retrieve::budget::count;
use argus_wrap::family::family;
use argus_wrap::filters::{closed, shorten, Ended};
use std::io::BufRead;

fn main() {
    let show = std::env::args().any(|a| a == "--show");
    let (mut before, mut after) = (0, 0);
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let v: serde_json::Value = serde_json::from_str(&line).expect("one JSON object per line");
        let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let (command, output) = (text("command"), text("output"));
        let ended = Ended {
            exit: v["exit"].as_i64().map(|e| e as i32),
            nested: v["nested"].as_bool().unwrap_or(false),
        };
        let words = pieces(&command).and_then(|p| Some(p.first()?.words.clone()));
        let found = words.as_ref().and_then(|w| family(w));
        let whole = count(&output);
        let short = found.as_ref().zip(words.as_ref()).and_then(|(f, w)| {
            let short = shorten(f, w, &output, ended)?;
            closed(&short, whole, Some("/tmp/argus-501/0123456789.txt"))
        });
        let shown = short.as_deref().map_or(whole, count);
        before += whole;
        after += shown;
        let name = found.map_or("-".to_string(), |f| format!("{f:?}").chars().take(14).collect());
        let head: String = command.chars().take(70).collect();
        println!("{whole:8} {shown:8}  {name:14} {head}");
        if let (true, Some(short)) = (show, short) {
            println!("{short}\n----------");
        }
    }
    println!("{before:8} {after:8}  total");
}
