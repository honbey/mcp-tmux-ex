//! Raw mode's only defence: split on shell operators and check the first token
//! of every segment (plus `-exec`/`-ok` payloads) against the deny list.
//!
//! Deliberately shallow: it catches `foo; reboot`, but not `base64 -d | sh`.
//! Raw mode is an explicit, config-gated hole; the switch bounds the blast radius.

use crate::security;

/// Flags whose next token is a program to run (`find … -exec reboot {} \\;`).
const EXEC_FLAGS: &[&str] = &["-exec", "-execdir", "-ok", "-okdir"];

/// Upper bound on payload text re-parsed after `-exec`/`-ok` and `env -S`.
/// Raw mode is not a parser; unbounded nesting would let a caller burn CPU.
const MAX_PAYLOAD_BYTES: usize = 1 << 20;

/// Returns `Err(reason)` when any segment's command is denied.
pub fn check_denied(command: &str, extra: &[String]) -> Result<(), String> {
    let mut pending: Vec<String> = split_segments(command);
    let mut budget = MAX_PAYLOAD_BYTES;
    while let Some(segment) = pending.pop() {
        let (program, split_strings) = scan_segment(&segment);
        if let Some(token) = program
            && let Some(denied) = security::denied_program(&token, extra)
        {
            return Err(format!("raw command uses denied program '{denied}'"));
        }
        for payload in split_strings.into_iter().chain(exec_payloads(&segment)) {
            budget = budget
                .checked_sub(payload.len() + 1)
                .ok_or_else(|| "raw command nests too many command payloads".to_string())?;
            pending.push(payload);
        }
    }
    Ok(())
}

/// Text after each `-exec`/`-ok` flag: these run a program too, so
/// `find … -exec reboot` must be caught even though the segment starts with
/// `find`. The whole remainder is parsed, so a wrapper after `-exec`
/// (`-exec env -u FOO reboot`) is seen through as well.
fn exec_payloads(segment: &str) -> Vec<String> {
    let tokens: Vec<&str> = segment.split_whitespace().collect();
    let mut out = Vec::new();
    for (idx, token) in tokens.iter().enumerate() {
        if EXEC_FLAGS.contains(token) && idx + 1 < tokens.len() {
            out.push(tokens[idx + 1..].join(" "));
        }
    }
    out
}

/// Splits on `;`, `&&`, `||`, `|`, `&` and newlines. Quoting is *not* handled:
/// that would imply real shell parsing, which raw mode does not pretend to do.
fn split_segments(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ';' | '\n' | '|' | '&' => {
                // Collapse runs of the same operator (`||`, `&&`).
                out.push(std::mem::take(&mut current));
                while matches!(chars.peek(), Some('|') | Some('&')) {
                    chars.next();
                }
            }
            _ => current.push(c),
        }
    }
    out.push(current);
    out
}

/// Tokens that run another program. They are scanned past instead of being
/// treated as the target, otherwise `env reboot` / `timeout 5 reboot` would
/// trivially bypass the deny list.
const WRAPPERS: &[&str] = &[
    "busybox", "command", "env", "exec", "ionice", "nice", "nohup", "setsid", "stdbuf", "time",
    "timeout", "xargs",
];

/// What a wrapper token resolves to.
enum WrapperTarget {
    /// Index (relative to the tokens after the wrapper) of the program it runs.
    Program(usize),
    /// `env -S`/`--split-string`: the value is a command line of its own.
    SplitString(String),
    /// The wrapper runs nothing (`timeout` without a command).
    Nothing,
}

/// First program a segment runs, plus any `env -S` payloads met on the way.
/// Skips `VAR=value` prefixes, wrapper tokens (and their options), and the
/// `(`/`{`/`!` glyphs shells accept before a command.
fn scan_segment(segment: &str) -> (Option<String>, Vec<String>) {
    let tokens = tokenize(segment);
    let mut split_strings = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i].as_str();
        if token.is_empty() || is_assignment(token) || token.starts_with('-') {
            i += 1;
            continue;
        }
        if WRAPPERS.contains(&token) {
            match wrapper_program(token, &tokens[i + 1..]) {
                WrapperTarget::Program(offset) => {
                    i += offset + 1;
                    continue;
                }
                WrapperTarget::SplitString(value) => {
                    split_strings.push(value);
                    return (None, split_strings);
                }
                WrapperTarget::Nothing => return (None, split_strings),
            }
        }
        return (Some(token.to_string()), split_strings);
    }
    (None, split_strings)
}

/// Splits a segment into shell-ish words: whitespace separates tokens outside
/// quotes, quotes are stripped, and `\` escapes the next character. No
/// expansion happens, so `$(reboot)` stays one opaque token.
fn tokenize(segment: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in segment.chars() {
        if escaped {
            current.push(c);
            escaped = false;
            continue;
        }
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            Some(_) => {
                if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            None => match c {
                '\'' | '"' => quote = Some(c),
                '\\' => escaped = true,
                c if c.is_whitespace() => {
                    if !current.is_empty() {
                        out.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(c),
            },
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out.into_iter()
        .map(|token| {
            token
                .trim_start_matches(['(', '{', '!'])
                .trim_end_matches([')', '}'])
                .to_string()
        })
        .filter(|token| !token.is_empty())
        .collect()
}

/// What a wrapper executes, relative to `tokens` (which start right after the
/// wrapper word). Option values are skipped using each wrapper's own option
/// table, so `env -u FOO reboot` resolves to `reboot` instead of `FOO`.
fn wrapper_program(wrapper: &str, tokens: &[String]) -> WrapperTarget {
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i].as_str();
        if token == "--" {
            i += 1;
            break;
        }
        if token.starts_with('-') && token != "-" {
            if wrapper == "env"
                && let Some(value) = split_string_value(token, tokens.get(i + 1))
            {
                return WrapperTarget::SplitString(value);
            }
            i += if option_takes_value(wrapper, token) {
                2
            } else {
                1
            };
            continue;
        }
        break;
    }
    if i > tokens.len() {
        return WrapperTarget::Nothing;
    }
    match wrapper {
        // `timeout DURATION COMMAND …`: the first positional is the duration.
        "timeout" => {
            if i < tokens.len() {
                i += 1;
            }
        }
        // `env [NAME=VALUE]… COMMAND`: assignments sit between options and
        // the program.
        "env" => {
            while i < tokens.len() && is_assignment(&tokens[i]) {
                i += 1;
            }
        }
        _ => {}
    }
    if i < tokens.len() {
        WrapperTarget::Program(i)
    } else {
        WrapperTarget::Nothing
    }
}

/// Value of `env -S` / `--split-string`, which is a command line of its own
/// (`env -S 'reboot -f'`). Handles the separated, `=`, attached, and clustered
/// (`-iSvalue`) forms.
fn split_string_value(token: &str, next: Option<&String>) -> Option<String> {
    if let Some(value) = token.strip_prefix("--split-string=") {
        return Some(value.to_string());
    }
    if token == "--split-string" {
        return next.cloned();
    }
    if token.starts_with("--") {
        return None;
    }
    let short = token.strip_prefix('-')?;
    for (idx, c) in short.char_indices() {
        match c {
            // `u`/`C` consume the rest of the cluster as their value, so an
            // `S` after them is data, not an option.
            'u' | 'C' => return None,
            'S' => {
                let rest = &short[idx + 1..];
                return if rest.is_empty() {
                    next.cloned()
                } else {
                    Some(rest.to_string())
                };
            }
            _ => {}
        }
    }
    None
}

/// Whether `token` consumes the following word as its value. Long options with
/// an inline value (`--signal=KILL`) and short clusters with an attached value
/// (`-sKILL`) are self-contained.
fn option_takes_value(wrapper: &str, token: &str) -> bool {
    if let Some(long) = token.strip_prefix("--") {
        if long.is_empty() || long.contains('=') {
            return false;
        }
        return match wrapper {
            "timeout" => matches!(long, "signal" | "kill-after"),
            "env" => matches!(long, "unset" | "chdir" | "split-string"),
            "nice" => long == "adjustment",
            "ionice" => matches!(long, "class" | "classdata" | "pid" | "pgid" | "uid"),
            "stdbuf" => matches!(long, "input" | "output" | "error"),
            "xargs" => matches!(
                long,
                "arg-file"
                    | "delimiter"
                    | "eof"
                    | "replace"
                    | "max-lines"
                    | "max-args"
                    | "max-procs"
                    | "max-chars"
            ),
            "time" => matches!(long, "format" | "output"),
            _ => false,
        };
    }
    let Some(short) = token.strip_prefix('-') else {
        return false;
    };
    if short.chars().count() != 1 {
        return false;
    }
    matches!(
        (wrapper, short),
        ("timeout", "s" | "k")
            | ("env", "u" | "C" | "S")
            | ("nice", "n")
            | ("ionice", "c" | "n" | "p" | "P" | "u")
            | ("stdbuf", "i" | "o" | "e")
            | ("exec", "a")
            | ("xargs", "a" | "d" | "E" | "I" | "L" | "n" | "P" | "s")
            | ("time", "f" | "o")
    )
}

/// Raw commands are concatenated with a prologue and an epilogue on one shell
/// line. A word-initial `#` comments out the epilogue and a trailing backslash
/// continues onto it; either would leave the run without a completion marker,
/// turning "finished" into "timeout". Reject them up front instead.
pub fn breaks_epilogue(command: &str) -> Option<String> {
    let trimmed = command.trim_end();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    // Last unquoted, unescaped character: what the shell still sees as syntax.
    let mut last_syntax: Option<char> = None;
    let mut prev = ' ';
    for c in trimmed.chars() {
        if escaped {
            escaped = false;
            prev = c;
            continue;
        }
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                }
            }
            Some(_) => {
                if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    quote = None;
                }
            }
            None => match c {
                '\\' => {
                    escaped = true;
                    last_syntax = Some(c);
                    prev = c;
                    continue;
                }
                '\'' | '"' => {
                    quote = Some(c);
                    last_syntax = Some(c);
                }
                '#' if is_word_start(prev) => {
                    return Some(
                        "raw command contains an unquoted '#' comment, which would swallow the completion marker"
                            .to_string(),
                    );
                }
                _ => last_syntax = Some(c),
            },
        }
        prev = c;
    }
    if quote.is_some() {
        return Some("raw command has an unbalanced quote".to_string());
    }
    if escaped {
        return Some("raw command ends with a line continuation".to_string());
    }
    // Bash parses the whole composed line up front: a dangling operator is a
    // syntax error, so the epilogue never runs and the call would look like a
    // timeout even though nothing executed.
    if matches!(last_syntax, Some('|' | '&' | ';' | '>' | '<')) {
        return Some("raw command ends with an incomplete shell operator".to_string());
    }
    None
}

/// `#` starts a comment only at the beginning of a word: after whitespace or
/// any shell metacharacter (but not after `$`, `{`, `=` or a word character).
fn is_word_start(prev: char) -> bool {
    prev.is_whitespace() || matches!(prev, ';' | '|' | '&' | '(' | ')' | '<' | '>' | '`')
}

fn is_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn denied(cmd: &str) -> bool {
        check_denied(cmd, &[]).is_err()
    }

    #[test]
    fn catches_obvious_sequences() {
        assert!(denied("reboot"));
        assert!(denied("foo; reboot"));
        assert!(denied("a && sudo b"));
        assert!(denied("x | mkfs.ext4 /dev/sda"));
        assert!(denied("FOO=1 /sbin/reboot -f"));
        assert!(denied("'reboot'"));
    }

    #[test]
    fn looks_inside_find_exec() {
        assert!(denied("find /tmp -name x -exec reboot {} \\;"));
        assert!(denied("find . -execdir /sbin/shutdown -h now +"));
        assert!(denied("find . -exec env -u FOO reboot {} +"));
        assert!(denied("find . -exec env -S 'reboot -f' {} +"));
        assert!(!denied("find . -exec echo reboot {} +"));
    }

    #[test]
    fn allows_normal_commands() {
        assert!(!denied("podman pull docker.io/acme/a:latest"));
        assert!(!denied("systemctl --user restart a.service"));
        assert!(!denied("echo $(date)"));
        assert!(!denied("echo reboot"));
    }

    #[test]
    fn skips_leading_options() {
        assert!(denied("-x reboot"));
    }

    #[test]
    fn looks_through_wrappers() {
        assert!(denied("env reboot"));
        assert!(denied("env -u FOO reboot"));
        assert!(denied("env --unset=FOO reboot"));
        assert!(denied("env FOO=1 reboot"));
        assert!(denied("timeout 5 reboot"));
        assert!(denied("timeout -s KILL 5 reboot"));
        assert!(denied("timeout -k 1 5 reboot"));
        assert!(denied("nice -n 10 reboot"));
        assert!(denied("stdbuf -o L reboot"));
        assert!(denied("exec -a x reboot"));
        assert!(denied("ionice -c 2 -n 7 reboot"));
        assert!(denied("xargs -n 1 reboot"));
        assert!(denied("xargs -n1 reboot"));
        assert!(denied("busybox reboot"));
        assert!(denied("env timeout 5 reboot"));
        // `env -S` treats its value as a whole command line.
        assert!(denied("env -S reboot"));
        assert!(denied("env -S 'reboot -f'"));
        assert!(denied("env --split-string 'reboot'"));
        assert!(denied("env --split-string=reboot"));
        assert!(denied("env -Sreboot"));
        assert!(denied("env -iSreboot"));
        assert!(denied("env -uSHELL reboot"));
        assert!(denied("env -S 'env -S reboot'"));
        assert!(!denied("env -S 'echo reboot'"));
        assert!(!denied("env -uSHELL echo reboot"));
        assert!(!denied("timeout 5 podman pull docker.io/acme/a:latest"));
        assert!(!denied("env FOO=1 echo reboot"));
    }

    #[test]
    fn rejects_commands_that_would_eat_the_marker() {
        assert!(breaks_epilogue("echo hi # note").is_some());
        assert!(breaks_epilogue("echo hi;# note").is_some());
        assert!(breaks_epilogue("echo hi >#log").is_some());
        assert!(breaks_epilogue("echo hi \\").is_some());
        assert!(breaks_epilogue("echo '# quoted'").is_none());
        assert!(breaks_epilogue("echo '&&'").is_none());
        assert!(breaks_epilogue("echo a\\#b").is_none());
        assert!(breaks_epilogue("echo \"a\\\"b\"").is_none());
        assert!(breaks_epilogue("curl https://x/#frag").is_none());
        assert!(breaks_epilogue("echo hi &&").is_some());
        assert!(breaks_epilogue("echo hi |").is_some());
        assert!(breaks_epilogue("echo 'unterminated").is_some());
    }
}
