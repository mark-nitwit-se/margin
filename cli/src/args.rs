//! The commands with their flags, how they are read, and their help. All help comes from the tables here.

use crate::text::one_line;

pub const LOCATIONS: [&str; 7] = ["inbox", "later", "shortlist", "archive", "feed", "library", "trash"];
/// The Trash has no export, as on the server.
pub const EXPORT_FROM: [&str; 6] = ["inbox", "later", "shortlist", "archive", "feed", "library"];
/// Where a link can be saved to.
pub const SAVE_TO: [&str; 4] = ["inbox", "later", "shortlist", "archive"];
pub const SORTS: [&str; 9] = ["saved", "oldest", "updated", "opened", "highlighted", "longest", "shortest", "continue", "relevance"];

pub struct Flag {
    name: &'static str,
    /// What stands for the value in the help. Without it the flag has no value.
    value: Option<&'static str>,
    help: &'static str,
}

pub struct Command {
    pub name: &'static str,
    /// What comes after the name, except the flags.
    operands: &'static str,
    /// The smallest and the largest number of operands.
    count: (usize, usize),
    about: &'static str,
    flags: &'static [Flag],
    example: &'static str,
}

const fn flag(name: &'static str, help: &'static str) -> Flag {
    Flag { name, value: None, help }
}

const fn value(name: &'static str, value: &'static str, help: &'static str) -> Flag {
    Flag { name, value: Some(value), help }
}

const IN: Flag = value("--in", "<place>", "inbox, later, shortlist, archive, feed, library (all but the Feed) or trash");
const TAG: Flag = value("--tag", "<tag>", "Only documents with this tag");
const FILTER: Flag = value("--filter", "<query>", "A query as in a filtered view, such as \"words__lt:1500\"");
const JSON: Flag = flag("--json", "One JSON object on each line, as the server gives it");

const GLOBAL: [Flag; 4] = [
    value("--server", "<address>", "The address of the server"),
    value("--token-file", "<file>", "A file with the token on its first line"),
    flag("--verbose", "Show each request: method, path and status"),
    flag("--help", "Show help"),
];

pub const COMMANDS: [Command; 11] = [
    Command {
        name: "login",
        operands: "",
        count: (0, 0),
        about: "Asks for the address of the server and an API token, tests them, and stores them.\nMake the token in Margin: Settings, Account, API tokens. If the input is not a terminal, the token is its first line.",
        flags: &[],
        example: "margin login --server https://margin.example.com",
    },
    Command { name: "logout", operands: "", count: (0, 0), about: "Deletes the stored address and token. The token itself works until you revoke it in Settings.", flags: &[], example: "margin logout" },
    Command {
        name: "save",
        operands: "<url>...",
        count: (1, usize::MAX),
        about: "Saves links. With - it reads them from the input, one on each line. A token that only adds is enough.\nThe server takes 120 links in 15 minutes. After that the tool waits as long as the server says.",
        flags: &[
            value("--tag", "<tag>", "Give the new documents this tag. You can use it several times."),
            value("--to", "<place>", "inbox (without this flag), later, shortlist or archive"),
            flag("--no-wait", "Stop at the limit of the server, and say which links were not tried"),
        ],
        example: "pbpaste | margin save - --to later --tag work",
    },
    Command {
        name: "list",
        operands: "",
        count: (0, 0),
        about: "Lists documents: a short id, the title, the site and the reading time. Without --in: all but the Trash.",
        flags: &[
            IN,
            TAG,
            FILTER,
            value("--search", "<text>", "Words in the title, the author or the text"),
            value("--sort", "<order>", "saved, oldest, updated, opened, highlighted, longest, shortest, continue or relevance"),
            value("--limit", "<n>", "How many at most. Without it: 50"),
            flag("--all", "All of them"),
            JSON,
        ],
        example: "margin list --in later --filter \"words__lt:1500\" --sort oldest",
    },
    Command {
        name: "show",
        operands: "<id>",
        count: (1, 1),
        about: "Shows one document. The id can be the short one from the list.",
        flags: &[flag("--text", "The article as plain text"), flag("--html", "The article as HTML"), flag("--json", "All that the server knows of it, as JSON")],
        example: "margin show 1a2b3c4d --text",
    },
    Command {
        name: "highlights",
        operands: "[<id>]",
        count: (0, 1),
        about: "The highlights of a document, or the newest 500 of the library. For all of them: margin export <folder>",
        flags: &[value("--tag", "<tag>", "Only highlights with this tag"), JSON],
        example: "margin highlights --tag idea",
    },
    Command { name: "tags", operands: "", count: (0, 0), about: "The tags of documents, with the number of documents.", flags: &[JSON], example: "margin tags" },
    Command { name: "views", operands: "", count: (0, 0), about: "Your filtered views, with their queries.", flags: &[JSON], example: "margin views" },
    Command { name: "feeds", operands: "", count: (0, 0), about: "Your feeds, with the number of items that you have not seen.", flags: &[JSON], example: "margin feeds" },
    Command {
        name: "export",
        operands: "<folder>",
        count: (1, 1),
        about: "Writes a Markdown file for each document that has highlights or a note. Run it again to bring the folder up to date: it asks only for what changed.\nIt replaces and deletes only files that it wrote itself and that nobody changed since.",
        flags: &[
            value("--in", "<place>", "inbox, later, shortlist, archive, feed or library (all but the Feed)"),
            TAG,
            FILTER,
            value("--template", "<file>", "Your own format, as in Settings, General"),
            flag("--force", "Also replace files that you made or changed. With --watch: only at the start"),
            flag("--prune", "Delete the files of documents that are gone"),
            flag("--full", "Look at every document, not only at what changed"),
            flag("--watch", "Keep running, and do it again and again"),
            value("--every", "<time>", "With --watch: how often, such as 90s, 15m (without this flag) or 2h"),
        ],
        example: "margin export ~/notes/margin --filter \"saved__gt:4w\"",
    },
    Command { name: "help", operands: "[<command>]", count: (0, 1), about: "Shows help.", flags: &[], example: "margin help save" },
];

pub struct Parsed {
    pub command: &'static Command,
    pub operands: Vec<String>,
    flags: Vec<(&'static str, String)>,
}

pub enum Request {
    Run(Parsed),
    Help(Option<&'static Command>),
    Version,
}

impl Parsed {
    pub fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|(n, _)| *n == name)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.flags.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.flags.iter().filter(move |(n, _)| *n == name).map(|(_, v)| v.as_str())
    }

    /// The value of a flag that has only some values.
    pub fn one_of(&self, name: &str, values: &[&str]) -> Result<Option<&str>, String> {
        match self.get(name) {
            Some(v) if !values.contains(&v) => Err(format!("{name} cannot be \"{}\". It is one of: {}.", one_line(v), values.join(", "))),
            v => Ok(v),
        }
    }
}

fn find_command(name: &str) -> Result<&'static Command, String> {
    COMMANDS.iter().find(|c| c.name == name).ok_or_else(|| format!("There is no command \"{}\". See: margin help", one_line(name)))
}

/// Reads the arguments, without the name of the program. The error is for the user.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Request, String> {
    let mut args = args.into_iter();
    let mut command: Option<&'static Command> = None;
    let mut operands = vec![];
    let mut flags: Vec<(&'static str, String)> = vec![];
    let mut early = vec![];
    let mut only_operands = false;
    let mut help = false;
    while let Some(arg) = args.next() {
        if only_operands || arg == "-" || !arg.starts_with('-') {
            match command {
                None => command = Some(find_command(&arg)?),
                Some(_) => operands.push(arg),
            }
            continue;
        }
        let (name, joined) = match arg.split_once('=') {
            Some((name, value)) => (name.to_string(), Some(value.to_string())),
            None => (arg, None),
        };
        match name.as_str() {
            "--" => {
                only_operands = true;
                continue;
            }
            "--help" | "-h" => {
                help = true;
                continue;
            }
            "--version" | "-V" => return Ok(Request::Version),
            // Never show the value.
            "--token" => return Err("There is no --token: other programs and the history of the shell would see the token. Use margin login, --token-file or the variable MARGIN_API_TOKEN.".into()),
            _ => {}
        }
        let own = command.map_or(&[][..], |c| c.flags);
        let Some(flag) = GLOBAL.iter().chain(own).find(|f| f.name == name) else {
            let place = command.map_or("before the command".into(), |c| format!("for margin {}", c.name));
            return Err(format!("There is no {} {place}. See: margin help{}", one_line(&name), command.map_or(String::new(), |c| format!(" {}", c.name))));
        };
        let value = match (flag.value, joined) {
            (None, None) => String::new(),
            (None, Some(_)) => return Err(format!("{} has no value.", flag.name)),
            (Some(_), Some(value)) => value,
            (Some(what), None) => args.next().ok_or_else(|| format!("{} needs a value: {} {what}", flag.name, flag.name))?,
        };
        early.push(flag.name);
        flags.push((flag.name, value));
    }
    let Some(command) = command else {
        return if help { Ok(Request::Help(None)) } else { Err("Which command? See: margin help".into()) };
    };
    if help {
        return Ok(Request::Help(Some(command)));
    }
    for (i, name) in early.iter().enumerate() {
        if early[..i].contains(name) && !(command.name == "save" && *name == "--tag") {
            return Err(format!("{name} is there twice."));
        }
    }
    let (least, most) = command.count;
    if operands.len() < least {
        return Err(format!("margin {} needs {}. See: margin help {}", command.name, command.operands, command.name));
    }
    if operands.len() > most {
        // It can be a token that somebody typed here, so it is not shown.
        return Err(format!("margin {} takes {} after its name. See: margin help {}", command.name, if most == 0 { "nothing" } else { "one thing" }, command.name));
    }
    if command.name == "help" {
        return Ok(Request::Help(operands.first().map(|name| find_command(name)).transpose()?));
    }
    Ok(Request::Run(Parsed { command, operands, flags }))
}

fn flag_lines(flags: &[Flag]) -> String {
    let left = |f: &Flag| format!("{} {}", f.name, f.value.unwrap_or("")).trim_end().to_string();
    flags.iter().map(|f| format!("  {:<22} {}\n", left(f), f.help)).collect()
}

pub fn help(command: Option<&Command>) -> String {
    let Some(c) = command else {
        let commands: String = COMMANDS.iter().map(|c| format!("  {:<22} {}\n", format!("{} {}", c.name, c.operands).trim_end(), c.about.lines().next().unwrap_or(""))).collect();
        return format!(
            "margin: save links to your Margin server, read the library and export highlights.\n\n\
             Usage: margin <command> [flags]\n\nCommands:\n{commands}\nFlags for every command:\n{}  {:<22} Show the version of this tool\n\n\
             The address and the token come from the flags, or from the variables MARGIN_SERVER and MARGIN_API_TOKEN, or from margin login.\n\
             No flag takes the token itself: other programs and the history of the shell would see it.\n\n\
             Example: margin save https://example.com/article\nMore about a command: margin help <command>\n",
            flag_lines(&GLOBAL),
            "--version"
        );
    };
    let own = if c.flags.is_empty() { String::new() } else { format!("Flags:\n{}\n", flag_lines(c.flags)) };
    let operands = if c.operands.is_empty() { String::new() } else { format!(" {}", c.operands) };
    format!("Usage: margin {}{operands} [flags]\n\n{}\n\n{own}Flags for every command:\n{}\nExample: {}\n", c.name, c.about, flag_lines(&GLOBAL), c.example)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Request, String> {
        parse(line.split_whitespace().map(str::to_string))
    }

    fn run(line: &str) -> Parsed {
        match read(line) {
            Ok(Request::Run(p)) => p,
            Ok(_) => panic!("{line}: help"),
            Err(e) => panic!("{line}: {e}"),
        }
    }

    #[test]
    fn commands_and_flags() {
        let p = run("--verbose save a --tag=x b --tag y --to later");
        assert_eq!((p.command.name, p.operands.as_slice()), ("save", ["a".to_string(), "b".to_string()].as_slice()));
        assert_eq!(p.all("--tag").collect::<Vec<_>>(), ["x", "y"]);
        assert_eq!((p.get("--to"), p.has("--verbose"), p.has("--no-wait")), (Some("later"), true, false));
        assert_eq!(run("save -").operands, ["-"]);
        assert_eq!(run("save -- --odd").operands, ["--odd"]);
        // A value can begin with a dash, and have a `=`.
        assert_eq!(run("list --search -x").get("--search"), Some("-x"));
        assert_eq!(run("list --filter=a:b=c").get("--filter"), Some("a:b=c"));
    }

    #[test]
    fn wrong_usage() {
        for line in [
            "", "nothing", "save", "list extra", "show", "show a b", "list --tag", "list --json=1", "list --to later", "--json list", "list --tag a --tag b", "tags --all", "-x", "help nothing",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
    }

    #[test]
    fn a_token_in_the_arguments_is_not_shown() {
        for line in ["--token margin_secret list", "login --token=margin_secret", "login margin_secret", "show a margin_secret"] {
            assert!(!read(line).err().unwrap().contains("secret"), "{line}");
        }
    }

    #[test]
    fn values_with_a_choice() {
        assert_eq!(run("list --in later").one_of("--in", &LOCATIONS), Ok(Some("later")));
        assert_eq!(run("list").one_of("--in", &LOCATIONS), Ok(None));
        assert!(run("list --in nowhere").one_of("--in", &LOCATIONS).is_err());
        assert!(run("save a --to feed").one_of("--to", &SAVE_TO).is_err());
    }

    #[test]
    fn every_command_has_help_with_an_example() {
        assert!(matches!(read("help"), Ok(Request::Help(None))));
        assert!(matches!(read("--help"), Ok(Request::Help(None))));
        assert!(matches!(read("--version"), Ok(Request::Version)));
        for c in &COMMANDS {
            assert!(matches!(read(&format!("{} --help", c.name)), Ok(Request::Help(Some(found))) if found.name == c.name));
            assert!(help(Some(c)).contains("Example: "));
            assert!(help(None).contains(c.name));
        }
    }
}
