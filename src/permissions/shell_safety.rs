use tree_sitter::{Node, Parser};

pub(super) fn force_removes(command: &str) -> bool {
    script_force_removes(&mut parser(), command, 0)
}

fn parser() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_bash::LANGUAGE.into())
        .expect("Bash grammar matches the parser");
    parser
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReusableScript {
    Commands(Vec<Vec<String>>),
    Exact,
}

pub(super) fn reusable_script(command: &str) -> Option<ReusableScript> {
    let tree = parser().parse(command, None)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut pending = vec![root];
    let mut commands = Vec::new();
    let mut redirected = false;
    while let Some(node) = pending.pop() {
        match node.kind() {
            "program" | "list" | "pipeline" => {
                let mut cursor = node.walk();
                pending.extend(node.children(&mut cursor));
            }
            "&&" | "||" | ";" | "|" if !node.is_named() => {}
            "redirected_statement" => {
                let body = node.child_by_field_name("body")?;
                let mut cursor = node.walk();
                for child in node.children(&mut cursor).filter(|child| *child != body) {
                    if !literal_file_redirect(child, command) {
                        return None;
                    }
                }
                redirected = true;
                pending.push(body);
            }
            "command" => {
                let (words, has_redirect) = reusable_words(node, command)?;
                redirected |= has_redirect;
                commands.push((node.start_byte(), words));
            }
            _ if !node.is_named() && node.kind().trim().is_empty() => {}
            _ => return None,
        }
    }
    if commands.is_empty() {
        return None;
    }
    commands.sort_unstable_by_key(|(offset, _)| *offset);
    let commands: Vec<_> = commands.into_iter().map(|(_, words)| words).collect();
    // A reusable rule is scoped to the launching directory and environment.
    // Earlier segments must not change how a later segment resolves its argv.
    if commands.len() > 1
        && commands.iter().any(|words| {
            matches!(
                words[0].as_str(),
                "cd" | "pushd"
                    | "popd"
                    | "."
                    | "source"
                    | "alias"
                    | "unalias"
                    | "export"
                    | "unset"
                    | "set"
                    | "shift"
                    | "trap"
                    | "read"
                    | "getopts"
                    | "readonly"
                    | "hash"
                    | "enable"
                    | "umask"
                    | "ulimit"
            )
        })
    {
        return None;
    }
    if commands.iter().any(|words| !allows_prefix(words)) {
        return None;
    }
    if redirected {
        // The redirection and its destination are part of the approval.
        // No argument prefix can represent the complete operation.
        return (!command.chars().any(char::is_control)).then_some(ReusableScript::Exact);
    }
    Some(ReusableScript::Commands(commands))
}

fn reusable_words(invocation: Node<'_>, command: &str) -> Option<(Vec<String>, bool)> {
    if invocation.kind() != "command" || invocation.child_count() != invocation.named_child_count()
    {
        return None;
    }
    let name = invocation.child_by_field_name("name")?;
    let mut words = vec![literal(name.named_child(0)?, command)?];
    let mut cursor = invocation.walk();
    let mut redirected = false;
    for child in invocation
        .named_children(&mut cursor)
        .filter(|child| *child != name)
    {
        if literal_file_redirect(child, command) {
            redirected = true;
        } else {
            words.push(literal(child, command)?);
        }
    }
    if words[0].is_empty() || words.iter().any(|word| word.chars().any(char::is_control)) {
        return None;
    }
    Some((words, redirected))
}

fn literal_file_redirect(node: Node<'_>, source: &str) -> bool {
    node.kind() == "file_redirect"
        && node.child_count() == 2
        && node
            .child(0)
            .is_some_and(|op| matches!(op.kind(), "<" | ">" | ">>"))
        && node
            .child_by_field_name("destination")
            .and_then(|path| literal(path, source))
            .is_some_and(|path| !path.is_empty() && !path.chars().any(char::is_control))
}

pub(super) fn allows_prefix(prefix: &[String]) -> bool {
    let Some(program) = prefix.first().and_then(|word| word.rsplit('/').next()) else {
        return false;
    };
    // Interpreters and command wrappers can execute arbitrary code from their arguments.
    if matches!(
        program,
        "bash"
            | "sh"
            | "dash"
            | "zsh"
            | "ksh"
            | "fish"
            | "cmd"
            | "cmd.exe"
            | "pwsh"
            | "powershell"
            | "powershell.exe"
            | "env"
            | "sudo"
            | "eval"
            | "exec"
            | "command"
            | "builtin"
            | "xargs"
            | "find"
            | "rm"
            | "osascript"
            | "python"
            | "python3"
            | "pypy"
            | "pypy3"
            | "node"
            | "nodejs"
            | "bun"
            | "deno"
            | "ruby"
            | "perl"
            | "php"
            | "lua"
            | "Rscript"
            | "julia"
    ) {
        return false;
    }
    match prefix {
        [_] if program == "git" => false,
        [_, verb] if matches!(program, "npm" | "pnpm" | "yarn") && verb == "run" => false,
        _ => true,
    }
}

fn script_force_removes(parser: &mut Parser, script: &str, depth: usize) -> bool {
    let Some(tree) = parser.parse(script, None) else {
        return false;
    };
    if tree.root_node().has_error() {
        return false;
    }
    let mut nodes = vec![tree.root_node()];
    while let Some(node) = nodes.pop() {
        if node.kind() == "command"
            && let Some(command) = node.child_by_field_name("name")
            && let Some(name) = command
                .named_child(0)
                .and_then(|name| literal(name, script))
        {
            let mut cursor = node.walk();
            let argv = std::iter::once(name)
                .chain(
                    node.named_children(&mut cursor)
                        .filter(|child| *child != command)
                        .filter_map(|child| literal(child, script)),
                )
                .collect::<Vec<_>>();
            if command_force_removes(parser, &argv, depth) {
                return true;
            }
        }
        nodes.extend(node.named_children(&mut node.walk()));
    }
    false
}

fn command_force_removes(parser: &mut Parser, argv: &[String], depth: usize) -> bool {
    if depth > 8 {
        return true;
    }
    let Some((program, args)) = argv.split_first() else {
        return false;
    };
    match program.rsplit('/').next() {
        Some("rm") => args.iter().take_while(|arg| *arg != "--").any(|arg| {
            arg == "--force"
                || arg
                    .strip_prefix('-')
                    .is_some_and(|flags| !flags.starts_with('-') && flags.contains('f'))
        }),
        Some("sudo") => command_force_removes(parser, args, depth + 1),
        Some("env") => {
            let first = args
                .iter()
                .position(|arg| {
                    !matches!(arg.as_str(), "-i" | "--ignore-environment")
                        && !arg
                            .split_once('=')
                            .is_some_and(|(name, _)| !name.is_empty() && !name.starts_with('-'))
                })
                .unwrap_or(args.len());
            let mut remaining = &args[first..];
            if remaining.first().is_some_and(|arg| arg == "--") {
                remaining = &remaining[1..];
            }
            command_force_removes(parser, remaining, depth + 1)
        }
        Some("trap") => {
            let action = if args.first().is_some_and(|arg| arg == "--") {
                args.get(1)
            } else {
                args.first().filter(|arg| !arg.starts_with('-'))
            };
            action.is_some_and(|script| script_force_removes(parser, script, depth + 1))
        }
        Some("sh" | "bash" | "dash" | "zsh" | "ksh") => {
            matches!(args.first().map(String::as_str), Some("-c" | "-lc" | "-cl"))
                && args
                    .get(1)
                    .is_some_and(|script| script_force_removes(parser, script, depth + 1))
        }
        _ => false,
    }
}

fn literal(node: Node<'_>, script: &str) -> Option<String> {
    let raw = node.utf8_text(script.as_bytes()).ok()?;
    let mut cursor = node.walk();
    let mut children = node.named_children(&mut cursor);
    match node.kind() {
        "word" | "number"
            if children.next().is_none()
                && !raw.starts_with('=')
                && !raw.contains(['{', '}', '*', '?', '[', ']', '\\', '~', '^', '#', '$', '`']) =>
        {
            Some(raw.to_owned())
        }
        "string" if children.all(|child| child.kind() == "string_content") => {
            let raw = raw.strip_prefix('"')?.strip_suffix('"')?;
            if raw.as_bytes().windows(2).any(|pair| {
                pair[0] == b'\\' && matches!(pair[1], b'$' | b'`' | b'"' | b'\\' | b'\n')
            }) {
                return None;
            }
            Some(raw.to_owned())
        }
        "raw_string" => Some(raw.strip_prefix('\'')?.strip_suffix('\'')?.to_owned()),
        "concatenation" => children.map(|part| literal(part, script)).collect(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn and_lists_preserve_each_command_and_quoted_arguments() {
        assert_eq!(
            reusable_script("git status && echo 'a && b' && pwd").unwrap(),
            ReusableScript::Commands(vec![
                vec!["git".into(), "status".into()],
                vec!["echo".into(), "a && b".into()],
                vec!["pwd".into()],
            ])
        );
    }

    #[test]
    fn codex_sequence_operators_preserve_each_command_in_order() {
        assert_eq!(
            reusable_script("git status || echo fallback; printf ok | cat").unwrap(),
            ReusableScript::Commands(vec![
                vec!["git".into(), "status".into()],
                vec!["echo".into(), "fallback".into()],
                vec!["printf".into(), "ok".into()],
                vec!["cat".into()],
            ])
        );
    }

    #[test]
    fn literal_file_redirection_requires_an_exact_script() {
        assert_eq!(
            reusable_script(": > ../a.txt && ls -l ../a.txt"),
            Some(ReusableScript::Exact)
        );
        assert_eq!(
            reusable_script("printf ok >> ../a.txt"),
            Some(ReusableScript::Exact)
        );
    }

    #[test]
    fn destructive_or_dynamic_tail_cannot_reuse_a_prefix() {
        let destructive = "echo done && rm -rf *";
        assert!(force_removes(destructive));
        for command in [
            destructive,
            "echo done && (echo hidden)",
            "echo done && echo $(echo expanded)",
            "echo done && echo redirected > \"$target\"",
            "echo done > output.txt && rm -rf *",
            "echo done > output.txt && echo $(echo expanded)",
            "cd .. && echo elsewhere",
            "echo done && echo background &",
        ] {
            assert!(reusable_script(command).is_none(), "{command}");
        }
    }
}
