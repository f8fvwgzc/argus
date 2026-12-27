//! An end for the parse of every text. One bracket that is not closed, or bytes that are no text,
//! can make a grammar look through the rest of the file again for each word. Then twice the size
//! takes four times as long, and one megabyte takes minutes.

use std::cell::Cell;
use std::ops::ControlFlow;
use std::time::{Duration, Instant};
use tree_sitter::{ParseOptions, ParseState, Parser, Tree};

/// How long the texts of one file may be parsed. It is far more than any file that a person writes
/// takes: sixteen megabytes of ordinary code are read in it.
pub(crate) const LIMIT: Duration = Duration::from_secs(30);

/// The time of one file.
#[derive(Clone, Copy)]
struct Time {
    until: Instant,
    /// A parse was ended by it.
    is_over: bool,
}

thread_local! {
    /// That of the file which this thread reads.
    static OF_FILE: Cell<Option<Time>> = const { Cell::new(None) };
}

/// What `read` gives of one file, or `None` when the texts in it could not be parsed in this time.
/// All parses share it: the file is read as a whole or not at all.
pub(crate) fn of_a_file<T>(limit: Duration, read: impl FnOnce() -> T) -> Option<T> {
    /// Also after a panic the thread goes on with other files.
    struct Before(Option<Time>);
    impl Drop for Before {
        fn drop(&mut self) {
            OF_FILE.set(self.0);
        }
    }
    let time = Time {
        until: Instant::now() + limit,
        is_over: false,
    };
    let _before = Before(OF_FILE.replace(Some(time)));
    let found = read();
    OF_FILE.get().is_some_and(|time| !time.is_over).then_some(found)
}

/// `parser.parse(text, None)`, but it ends.
pub(crate) fn parse(parser: &mut Parser, text: &[u8]) -> Option<Tree> {
    let time = OF_FILE.get().unwrap_or(Time {
        until: Instant::now() + LIMIT,
        is_over: false,
    });
    if time.is_over {
        return None;
    }
    let mut is_over = false;
    let mut look = |_: &ParseState| match Instant::now() < time.until {
        true => ControlFlow::Continue(()),
        false => {
            is_over = true;
            ControlFlow::Break(())
        }
    };
    let options = ParseOptions::new().progress_callback(&mut look);
    let mut rest = |at: usize, _| text.get(at..).unwrap_or_default();
    let tree = parser.parse_with_options(&mut rest, None, Some(options));
    if is_over {
        // Else the next text would be read as the rest of this one.
        parser.reset();
        OF_FILE.set(OF_FILE.get().map(|time| Time { is_over, ..time }));
    }
    tree
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Lua with a bracket that nobody closes: the grammar looks for its end again and again.
    pub(crate) fn slow() -> String {
        let functions = (0..60_000).map(|i| format!("function f{i}(a) return a + {i} end\n"));
        "local t = (\n".to_string() + &functions.collect::<String>()
    }

    fn lua() -> Parser {
        let mut parser = Parser::new();
        parser.set_language(&tree_sitter_lua::LANGUAGE.into()).unwrap();
        parser
    }

    #[test]
    fn a_parse_that_takes_too_long_is_ended_and_the_file_is_not_read() {
        let text = slow();
        let start = Instant::now();
        let limit = Duration::from_millis(300);
        let read = of_a_file(limit, || parse(&mut lua(), text.as_bytes()).is_some());
        assert_eq!(read, None);
        assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
        // The next file has its own time, and the thread is as before.
        let read = of_a_file(limit, || parse(&mut lua(), b"return 1\n").is_some());
        assert_eq!(read, Some(true));
        assert!(OF_FILE.get().is_none());
    }

    #[test]
    fn the_texts_of_one_file_share_its_time() {
        let text = slow();
        let start = Instant::now();
        let read = of_a_file(Duration::from_millis(100), || {
            (0..200).filter_map(|_| parse(&mut lua(), text.as_bytes())).count()
        });
        assert_eq!(read, None);
        assert!(start.elapsed() < Duration::from_secs(15), "{:?}", start.elapsed());
    }

    #[test]
    fn the_parser_can_read_another_text_after_that() {
        let mut parser = lua();
        let text = slow();
        of_a_file(Duration::from_millis(50), || {
            assert!(parse(&mut parser, text.as_bytes()).is_none())
        });
        let tree = parse(&mut parser, b"return 1\n").unwrap();
        assert_eq!((tree.root_node().end_byte(), tree.root_node().has_error()), (9, false));
    }

    #[test]
    fn the_tree_is_that_of_a_parse_without_an_end() {
        for text in [
            "",
            "x = 1\n",
            "local a = {1, 2,\n b = function() end}\nfor i = 1, 2 do print(i) end",
        ] {
            let with = parse(&mut lua(), text.as_bytes()).unwrap();
            let without = lua().parse(text, None).unwrap();
            assert_eq!(with.root_node().to_sexp(), without.root_node().to_sexp());
        }
    }
}
