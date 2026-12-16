//! The command-line reference page (`docs/reference/cli.md`), written from clap's own
//! definition of `spelaiondb`, so a flag cannot be added without the page saying so: the test in
//! `tests/reference.rs` compares this text with the committed file.

use clap::{Arg, Command, CommandFactory};

use crate::Cli;

/// The whole page, in the order clap declares the commands, with `\n` line endings and no
/// version number (the page would go stale at every release).
pub fn render() -> String {
    let mut root = Cli::command();
    root.build();
    let mut out = String::new();
    out.push_str(
        "<!-- Generated from the clap definition in apps/cli by `spelaion_cli::reference`. \
         Do not edit by hand: see docs/reference/README.md. -->\n\n",
    );
    out.push_str("# Command-line reference\n\n");
    out.push_str(
        "`spelaiondb` is the command-line program that ships with the app. Every command takes \
         the global options below, before or after its name.\n\n",
    );
    let globals: Vec<&Arg> = options(&root)
        .into_iter()
        .filter(|arg| arg.is_global_set())
        .collect();
    out.push_str("## Global options\n\n");
    option_table(&mut out, &globals);
    for command in subcommands(&root) {
        write_command(&mut out, &command, "spelaiondb");
    }
    out
}

fn subcommands(command: &Command) -> Vec<Command> {
    command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
        .cloned()
        .collect()
}

/// The arguments given with a dash, without clap's own `--help` and `--version`.
fn options(command: &Command) -> Vec<&Arg> {
    command
        .get_arguments()
        .filter(|arg| !arg.is_positional())
        .filter(|arg| !matches!(arg.get_id().as_str(), "help" | "version"))
        .collect()
}

fn positionals(command: &Command) -> Vec<&Arg> {
    command
        .get_arguments()
        .filter(|arg| arg.is_positional())
        .collect()
}

fn write_command(out: &mut String, command: &Command, parent: &str) {
    let path = format!("{parent} {}", command.get_name());
    let depth = path.split(' ').count();
    out.push_str(&format!("{} `{path}`\n\n", "#".repeat(depth)));
    if let Some(about) = command.get_long_about().or_else(|| command.get_about()) {
        out.push_str(&format!("{}\n\n", one_line(&about.to_string())));
    }
    out.push_str(&format!("```\n{}\n```\n\n", usage(command, &path)));

    let positional = positionals(command);
    if !positional.is_empty() {
        out.push_str("Arguments:\n\n| Argument | Description |\n| --- | --- |\n");
        for arg in positional {
            let required = if arg.is_required_set() {
                " (required)"
            } else {
                ""
            };
            out.push_str(&format!(
                "| `{}`{required} | {} |\n",
                value_name(arg),
                cell(&help(arg))
            ));
        }
        out.push('\n');
    }
    let local: Vec<&Arg> = options(command)
        .into_iter()
        .filter(|arg| !arg.is_global_set())
        .collect();
    if !local.is_empty() {
        out.push_str("Options:\n\n");
        option_table(out, &local);
    }
    for sub in subcommands(command) {
        write_command(out, &sub, &path);
    }
}

/// `spelaiondb task run [OPTIONS] <NAME>`: the command's path, its options, its positional
/// arguments, and `<COMMAND>` when it has subcommands.
fn usage(command: &Command, path: &str) -> String {
    let mut parts = vec![path.to_string()];
    if options(command).iter().any(|arg| !arg.is_global_set()) {
        parts.push("[OPTIONS]".into());
    }
    for arg in positionals(command) {
        let name = value_name(arg);
        parts.push(if arg.is_required_set() {
            format!("<{name}>")
        } else {
            format!("[{name}]")
        });
    }
    if !subcommands(command).is_empty() {
        parts.push("<COMMAND>".into());
    }
    parts.join(" ")
}

fn option_table(out: &mut String, args: &[&Arg]) {
    out.push_str("| Option | Default | Environment variable | Description |\n");
    out.push_str("| --- | --- | --- | --- |\n");
    for arg in args {
        let mut flag = String::new();
        if let Some(short) = arg.get_short() {
            flag.push_str(&format!("-{short}, "));
        }
        if let Some(long) = arg.get_long() {
            flag.push_str(&format!("--{long}"));
        }
        if arg.get_action().takes_values() {
            flag.push_str(&format!(" <{}>", value_name(arg)));
        }
        // A flag's own `false` is not a default worth a column.
        let default = arg
            .get_default_values()
            .iter()
            .filter(|_| arg.get_action().takes_values())
            .map(|value| format!("`{}`", value.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(", ");
        let env = arg
            .get_env()
            .map(|name| format!("`{}`", name.to_string_lossy()))
            .unwrap_or_default();
        out.push_str(&format!(
            "| `{flag}` | {default} | {env} | {} |\n",
            cell(&help(arg))
        ));
    }
    out.push('\n');
}

fn value_name(arg: &Arg) -> String {
    match arg.get_value_names().and_then(|names| names.first()) {
        Some(name) => name.to_string(),
        None => arg.get_id().as_str().to_uppercase().replace('_', "-"),
    }
}

fn help(arg: &Arg) -> String {
    arg.get_long_help()
        .or_else(|| arg.get_help())
        .map(|text| one_line(&text.to_string()))
        .unwrap_or_default()
}

/// Clap keeps a doc comment's line breaks only between paragraphs; the page joins them.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text inside a table cell: a `|` would end it.
fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}
