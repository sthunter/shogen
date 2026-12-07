//! Declared verify commands (T-25): one string in the plan, an argv list
//! when it runs. Never a shell: `|`, `>`, `&&` and `$X` are plain text.

/// Why a command string can't be split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitError {
    /// No words at all.
    Empty,
    /// A `'` or `"` with no matching close.
    UnclosedQuote(char),
}

impl std::fmt::Display for SplitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SplitError::Empty => write!(f, "the command is empty"),
            SplitError::UnclosedQuote(q) => write!(f, "the command has an unclosed {q} quote"),
        }
    }
}

/// Split `command` into words on whitespace. Single or double quotes group
/// words, and are removed; there are no escapes, so a quote of the other
/// kind inside them is literal. Quoted and unquoted text with no space
/// between them form one word (`--name="a b"` is `--name=a b`), and `""`
/// is an empty word.
pub fn split(command: &str) -> Result<Vec<String>, SplitError> {
    let mut words = Vec::new();
    let mut word = String::new();
    // Whether `word` has started: `""` makes an empty word that still counts.
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                in_word = true;
            }
            None if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            None => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if let Some(q) = quote {
        return Err(SplitError::UnclosedQuote(q));
    }
    if in_word {
        words.push(word);
    }
    if words.is_empty() {
        return Err(SplitError::Empty);
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_table() {
        let cases: Vec<(&str, Result<Vec<&str>, SplitError>)> = vec![
            ("cargo test", Ok(vec!["cargo", "test"])),
            ("  cargo   test  ", Ok(vec!["cargo", "test"])),
            ("cargo\ttest", Ok(vec!["cargo", "test"])),
            (
                "cargo clippy --all-targets -- -D warnings",
                Ok(vec![
                    "cargo",
                    "clippy",
                    "--all-targets",
                    "--",
                    "-D",
                    "warnings",
                ]),
            ),
            ("echo 'a b' c", Ok(vec!["echo", "a b", "c"])),
            ("echo \"a b\" c", Ok(vec!["echo", "a b", "c"])),
            ("echo \"it's\"", Ok(vec!["echo", "it's"])),
            ("echo 'say \"hi\"'", Ok(vec!["echo", "say \"hi\""])),
            ("echo --name=\"a b\"", Ok(vec!["echo", "--name=a b"])),
            ("echo \"\" x", Ok(vec!["echo", "", "x"])),
            ("echo a | wc", Ok(vec!["echo", "a", "|", "wc"])),
            (
                "echo $HOME && rm x",
                Ok(vec!["echo", "$HOME", "&&", "rm", "x"]),
            ),
            ("echo a\\ b", Ok(vec!["echo", "a\\", "b"])),
            ("", Err(SplitError::Empty)),
            ("   ", Err(SplitError::Empty)),
            ("echo 'a b", Err(SplitError::UnclosedQuote('\''))),
            ("echo \"a", Err(SplitError::UnclosedQuote('"'))),
        ];
        for (input, want) in cases {
            let want = want.map(|w| w.into_iter().map(String::from).collect::<Vec<_>>());
            assert_eq!(split(input), want, "{input:?}");
        }
    }
}
