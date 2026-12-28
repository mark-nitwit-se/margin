# Working with sub-agents

Covers what made the loop "Fable plans, Opus codes" of `CLAUDE.md` work better. For the main chat that writes the briefs.

What made this loop work better (learned over six features in a row):

- **A second sub-agent reviews the diff, read-only,** before the commit. It gets the diff and the rules, not the report of the first one, and one question to look at hardest (for example "what can a client store with this flag" or "does every old key do the same"). It ranks findings as must fix, should fix and nit. Each of the six reviews found real problems that the tests and the browser check had missed.
- **Fixes go back to the sub-agent that wrote the code** (`SendMessage`), as a numbered list. It keeps its context, so this is fast.
- **Keep the scratch setup running until the fixes are in,** and tell the sub-agent that it may use it and must not stop it. Keep the sign-in of the browser until your last check. Restart the scratch server yourself after a Rust change, and make the scratch database again if a migration that is not committed has changed.
- **The brief says what the existing controls do in the new view,** and lists the edge cases to report on. For a change to existing behaviour it asks for a table of every case before the work starts, checked row by row at the end.
- **The brief asks the sub-agent to read its own diff as a reviewer** before it reports, and to end with what in the brief was unclear. Use that for the next brief.
- **Fix a cheap problem in a migration before its first commit.** After the commit it needs a new file.
- **Environment:** the shell is zsh (a variable is not split into words) and `date` is the GNU one. The Browser pane paints no frames while a script runs, so take a screenshot in a separate step. Use real key presses for keyboard checks: a scripted event skips the path that breaks. The pane cannot hold a key down or open a native date picker; such checks go in `docs/MANUAL-CHECKS.md` for a person.
- **A first account for a scratch server** takes a few lines of shell: wait for the port, call the setup with the token `scratch-setup-token` and a random password that is never printed, and give the session token to the page on 5173. Delete any file with the token at once.
