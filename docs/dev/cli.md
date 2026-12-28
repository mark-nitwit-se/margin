# The command line tool

Covers the tool `margin`: its token, its messages, and the export to a folder. `margin organize run` is in [organize.md](organize.md). These are rules, not background.

## Files

| Path | What it is |
| --- | --- |
| `cli/` | The command line tool `margin` (`margin-cli`). `client.rs` is the only file that calls the server, `args.rs` has the commands with their help, `export.rs` the folder of Markdown files, `organize.rs` what a job needs that organizes the library, `organize_run.rs` the job itself (`margin organize run`) with its instructions in `organize_prompt.md`, `model.rs` the only file that starts Claude Code, `lock.rs` the lock that lets one export or one such job work at a time. `docs/CLI.md` is its manual, and `docs/ORGANIZE.md` that of the job. |

## Rules

- **The command line tool** (`cli/`) uses only what `docs/API.md` has, with an API token, and never prints a token in its messages, errors or `--verbose`: `Token` has no `Debug`, an error of the server goes through `Token::hide`, and no message shows a line of the settings file. The variable is `MARGIN_API_TOKEN`, never `MARGIN_TOKEN` (an old name of the setup token). There is no flag with the token in it. It follows no redirect. Text of the library goes through `one_line` or `lines` (`text.rs`) before a terminal gets it. Its messages go through `say`, never `eprintln!`, which panics when nobody reads them. Every answer is read up to a limit (`read` in `client.rs`). `margin export` replaces a file only if it still is what the tool wrote, and puts it in its list before it writes it, so that it can be stopped at any point. In a test, set `MARGIN_CONFIG_DIR`, so that the real settings stay as they are. A 404 means "gone" only with the JSON `error` of Margin (`Trouble::NotFound`), because a proxy has 404s of its own. An error that can go away by itself is a `Fail::Later`: `--watch` ends at its first run with any other. Read a `Value` from outside with `get_mut`, never change it with `v["x"]`, which panics if it is no object.
