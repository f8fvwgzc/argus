use super::*;

mod astro;
mod svelte;
mod vue;

/// What a file is read as, line by line, without the blanks at the ends of the lines.
fn read_as(path: &str, src: &str) -> String {
    let script = script(path, src.as_bytes()).expect("a file with markup");
    let text = String::from_utf8(script.text).expect("text");
    assert_eq!(text.len(), src.len(), "as many bytes");
    let ends = |text: &str| -> Vec<usize> { text.match_indices(['\n', '\r']).map(|(at, _)| at).collect() };
    assert_eq!(ends(&text), ends(src), "the same line ends");
    text.lines().map(|line| line.trim_end().to_string() + "\n").collect()
}

/// The same with single blanks, which is easier to read.
fn code_of(path: &str, src: &str) -> String {
    let lines = read_as(path, src);
    let lines = lines
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "));
    lines.filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
}

fn has_error(path: &str, src: &str) -> bool {
    let script = script(path, src.as_bytes()).expect("a file with markup");
    let mut parser = Parser::new();
    parser.set_language(&script.language).unwrap();
    parser.parse(&script.text, None).unwrap().root_node().has_error()
}
