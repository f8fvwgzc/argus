//! Messages that name nothing: a greeting, or whether the agent can write code. To look for their
//! words in the code finds functions called `write`, and a small model needs a minute to read them.

/// A longer message is about something.
const WORDS: usize = 14;

/// Words that say nothing about a project, also together.
const PLAIN: &[&str] = &[
    "a",
    "able",
    "about",
    "afternoon",
    "ai",
    "am",
    "an",
    "and",
    "any",
    "are",
    "argus",
    "ask",
    "can",
    "chat",
    "code",
    "codes",
    "coding",
    "could",
    "do",
    "evening",
    "fine",
    "for",
    "good",
    "hallo",
    "hello",
    "help",
    "hey",
    "hi",
    "i",
    "is",
    "just",
    "know",
    "language",
    "languages",
    "llm",
    "me",
    "model",
    "morning",
    "my",
    "name",
    "now",
    "of",
    "ok",
    "okay",
    "only",
    "or",
    "please",
    "program",
    "programming",
    "programs",
    "question",
    "questions",
    "ready",
    "some",
    "something",
    "talk",
    "tell",
    "thank",
    "thanks",
    "the",
    "there",
    "to",
    "us",
    "want",
    "we",
    "what",
    "which",
    "who",
    "will",
    "with",
    "would",
    "write",
    "writing",
    "yes",
    "you",
    "your",
    "yourself",
];

/// Whether `text` names nothing that could be looked up or changed.
pub(super) fn names_nothing(text: &str) -> bool {
    // A name of the code has other signs, or capitals inside: `write()`, `app.rs`, `makeCode`.
    let is_plain = |word: &str| {
        let word = word.trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ':' | ';' | '(' | ')'));
        let inside = word.chars().skip(1).any(char::is_uppercase) && word.chars().any(char::is_lowercase);
        word.is_empty() || (!inside && PLAIN.contains(&word.to_lowercase().as_str()))
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    words.len() <= WORDS && !text.contains("()") && words.into_iter().all(is_plain)
}

#[cfg(test)]
mod tests {
    use super::names_nothing;

    #[test]
    fn what_names_something_is_looked_up() {
        for plain in [
            "Can you write a code?",
            "Hi",
            "hello, who are you?",
            "Can you help me with my code please",
            "What can you do?",
            "Which model are you?",
            "OK",
        ] {
            assert!(names_nothing(plain), "{plain}");
        }
        for about in [
            "Can you write a test?",
            "What does this project do?",
            "How does it work?",
            "Write a login page",
            "fix it",
            "Who calls write()?",
            "what is makeCode",
            "write.rs",
            "Код бичиж чадах уу?",
            "コードを書けますか",
            "can you can you can you can you can you can you can you can you",
        ] {
            assert!(!names_nothing(about), "{about}");
        }
    }
}
