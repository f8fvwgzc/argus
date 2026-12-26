//! The elements and blocks around a place in markup.

use std::collections::HashMap;

/// What is open, the innermost last. Only what gives names of its own (`v-for`, a slot,
/// `{#each}`) has a brace in the text of the script: a block of TypeScript with them.
#[derive(Debug)]
pub(super) struct Levels<'s> {
    stack: Vec<Level<'s>>,
    /// How many elements of each name are open in each block, so that an end tag that
    /// closes nothing is known at once.
    names: Vec<HashMap<&'s [u8], usize>>,
}

#[derive(Debug, Clone, Copy)]
struct Level<'s> {
    /// None for a block of Svelte.
    element: Option<&'s [u8]>,
    start: usize,
    /// Where the brace stands that opens it.
    brace: Option<usize>,
}

impl<'s> Levels<'s> {
    pub fn new() -> Levels<'s> {
        Levels {
            stack: Vec::new(),
            names: vec![HashMap::new()],
        }
    }

    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// Opens the element whose tag starts there.
    pub fn element(&mut self, name: &'s [u8], start: usize, has_brace: bool) {
        self.stack.push(Level {
            element: Some(name),
            start,
            brace: has_brace.then_some(start),
        });
        if let Some(names) = self.names.last_mut() {
            *names.entry(name).or_default() += 1;
        }
    }

    pub fn block(&mut self, brace: usize) {
        self.stack.push(Level {
            element: None,
            start: brace,
            brace: Some(brace),
        });
        self.names.push(HashMap::new());
    }

    /// Gives the innermost element a brace, because something in it is named. `None` when
    /// it has one, or when a block is the innermost.
    pub fn open_element(&mut self) -> Option<usize> {
        let level = self.stack.last_mut().filter(|level| level.brace.is_none())?;
        level.brace = Some(level.start);
        level.brace
    }

    /// Whether an element of this name is open, in whatever block.
    pub fn is_in(&self, name: &[u8]) -> bool {
        let mut open = self.names.iter().filter_map(|names| names.get(name));
        open.any(|open| *open > 0)
    }

    /// Ends the innermost element of this name in the block, and those in it that have no
    /// end tag. Gives the braces that are closed with it, the outermost last. `None` when
    /// none is open.
    pub fn end_element(&mut self, name: &[u8]) -> Option<Vec<usize>> {
        self.names.last()?.get(name).filter(|open| **open > 0)?;
        let mut braces = Vec::new();
        while let Some(level) = self.stack.pop() {
            braces.extend(level.brace);
            let Some(element) = level.element else { break };
            if let Some(open) = self.names.last_mut().and_then(|names| names.get_mut(element)) {
                *open -= 1;
            }
            if element == name {
                break;
            }
        }
        Some(braces)
    }

    /// The same for the innermost block.
    pub fn end_block(&mut self) -> Option<Vec<usize>> {
        if self.names.len() < 2 {
            return None;
        }
        self.names.pop();
        let mut braces = Vec::new();
        while let Some(level) = self.stack.pop() {
            braces.extend(level.brace);
            if level.element.is_none() {
                break;
            }
        }
        Some(braces)
    }

    /// The outermost brace that nothing has closed.
    pub fn first_brace(&self) -> Option<usize> {
        self.stack.iter().find_map(|level| level.brace)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_end_tag_ends_what_has_no_end_tag_of_its_own() {
        let mut levels = Levels::new();
        levels.element(b"ul", 1, true);
        levels.element(b"li", 2, true);
        levels.element(b"p", 3, false);
        levels.element(b"li", 4, true);
        assert_eq!(levels.end_element(b"div"), None);
        assert_eq!(levels.end_element(b"li"), Some(vec![4]));
        assert_eq!(levels.end_element(b"ul"), Some(vec![2, 1]));
        assert_eq!((levels.depth(), levels.end_element(b"p")), (0, None));
    }

    #[test]
    fn an_end_tag_in_a_block_ends_nothing_around_it() {
        let mut levels = Levels::new();
        levels.element(b"li", 1, true);
        levels.block(2);
        assert_eq!(levels.end_element(b"li"), None);
        levels.element(b"li", 3, true);
        assert_eq!(levels.first_brace(), Some(1));
        assert_eq!(levels.end_block(), Some(vec![3, 2]));
        assert_eq!(levels.end_block(), None);
        assert_eq!(levels.end_element(b"li"), Some(vec![1]));
        assert_eq!(levels.first_brace(), None);
    }

    #[test]
    fn an_element_gets_a_brace_when_something_in_it_is_named() {
        let mut levels = Levels::new();
        assert_eq!(levels.open_element(), None);
        levels.element(b"p", 1, false);
        levels.element(b"b", 2, false);
        assert_eq!(levels.open_element(), Some(2));
        assert_eq!(levels.open_element(), None);
        assert_eq!(levels.end_element(b"p"), Some(vec![2]));
    }
}
