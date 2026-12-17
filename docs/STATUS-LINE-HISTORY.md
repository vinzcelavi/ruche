# The word `history` in Claude Code's status line

In a Claude tab, Ruche opens a popup with the last prompts of the conversation
when the pointer is on the word `history` of the status line. The word comes
from the user's own script, `~/.claude/hooks/statusline.sh`, which Ruche never
edits. This is the change to make to it by hand.

**Status: tried on a copy, then applied on 2026-12-02**, at the user's request.
Outside Ruche the output is the same to the byte; in Ruche it is one line that
ends with `history`. The former script is in `~/.claude/hooks/statusline.sh.orig`.
The steps below are for another machine, or for a script that was reinstalled.

**2026-12-16: the script was rewritten**, at the user's request, in two rows: the
model, its effort, the folder and the branch in cartouches, then the context, the
cost, the time and the 5-hour usage window. It is the same in every terminal but for `history`, a
cartouche at the end of the first row in Ruche (see [What else Ruche reads
there](#what-else-ruche-reads-there)). No account badge, no row with the last
prompt. The patch below only applies to the script before that one, kept in
`~/.claude/hooks/statusline.sh.bak`.

## What changes

| | In Ruche (`RUCHE_SESSION_ID` is set) | In other terminals |
|---|---|---|
| First line, the last prompt | gone | as today |
| After the caveman badge | `history`, in violet | nothing, as today |

## What Ruche looks for

- The word on its own, with a blank or the edge of the screen on both sides.
  `history.jsonl` or `[history]` do not count.
- On a row below the prompt box, that is after the last `─` rule as wide as the
  terminal.

Its color does not matter, to change at will.

## The patch

```diff
--- a/statusline.sh
+++ b/statusline.sh
@@ -1,6 +1,7 @@
 #!/bin/bash
 # Status line: account, model + effort, context usage (colored), caveman badge,
-# with the session's last prompt on a line above.
+# with the session's last prompt on a line above. In Ruche, the word "history"
+# after the badge replaces that line: hovering it shows the last prompts.
 # Kept separate from caveman-statusline.sh so a caveman reinstall does not
 # overwrite it.
 #
@@ -54,6 +55,11 @@
   fi
 
   bash "${CLAUDE_CONFIG_DIR:-$HOME/.claude}/hooks/caveman-statusline.sh" </dev/null
+
+  # Ruche opens a popup over this word; it has to stand on its own.
+  if [ -n "$RUCHE_SESSION_ID" ]; then
+    printf ' \033[38;5;134mhistory\033[0m'
+  fi
 }
 
 # First line: last prompt of this session, as the up arrow recalls it — read
@@ -61,7 +67,7 @@
 # width (Claude Code passes it in $COLUMNS) and to 180 chars at most.
 SESSION_ID=$(printf '%s' "$INPUT" | jq -r '.session_id // empty' 2>/dev/null)
 HISTORY_FILE="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/history.jsonl"
-if [ -n "$SESSION_ID" ] && [ -f "$HISTORY_FILE" ]; then
+if [ -z "$RUCHE_SESSION_ID" ] && [ -n "$SESSION_ID" ] && [ -f "$HISTORY_FILE" ]; then
   PROMPT=$(grep -F "\"sessionId\":\"$SESSION_ID\"" "$HISTORY_FILE" | tail -n 1 | jq -r '
     .display // empty | gsub("\\s+"; " ") | ltrimstr(" ") | rtrimstr(" ")' 2>/dev/null)
   if [ -n "$PROMPT" ]; then
```

The word is printed from an `if`, not from `[ … ] && printf`: as the last command
of the script, a test that fails would make it exit with status 1 in the other
terminals.

## Try it on a copy

Copy the patch above to the clipboard, then:

```sh
dir=$(mktemp -d)
cp ~/.claude/hooks/statusline.sh "$dir/before.sh"
cp "$dir/before.sh" "$dir/after.sh"
pbpaste | patch "$dir/after.sh"

sample='{"session_id":"none","model":{"display_name":"Opus 5.5"},"effort":{"level":"high"},"context_window":{"used_percentage":25}}'

# In another terminal: the two must be the same.
echo "$sample" | env -u RUCHE_SESSION_ID bash "$dir/before.sh" > "$dir/before.txt"
echo "$sample" | env -u RUCHE_SESSION_ID bash "$dir/after.sh" > "$dir/after.txt"
cmp "$dir/before.txt" "$dir/after.txt" && echo same

# In Ruche: one line, with "history" at its end.
echo "$sample" | env RUCHE_SESSION_ID=1 bash "$dir/after.sh"
```

For the first line (the last prompt) to show in the comparison, replace `none`
with the `sessionId` of a line of `~/.claude/history.jsonl`.

## Apply it

With the patch on the clipboard:

```sh
pbpaste | patch -b ~/.claude/hooks/statusline.sh
```

`-b` keeps the former script next to it, as `statusline.sh.orig`. Claude Code runs
the script again at its next update; nothing has to be restarted.

## What else Ruche reads there

The card beside a tab of the sidebar shows the account, the model, the effort and
the context, read from the same line (`src/status_line.rs`). The rows below the
prompt box are read as one; the current script prints, each word of the first
row on a background of its own:

```
 Opus 5.5  xhigh   ~/code/ruche   main  ✓  history
ctx ▰▰▰▰▰▰▰▰▱▱▱▱▱▱▱▱ 47.2% · $0.42 · 8m 47s · 5h ▰▰▰▱▱▱▱▱ 32%
```

Ruche expects either:

- the model on a background of its own, with another one right after it (the
  effort's, or the folder's when the model has no effort), then the effort
  (`low`, `medium`, `high`, `xhigh`, `max`);
- or the account first, on a background of its own that plain words follow (the
  card takes its colors), or an address, or `no login`; then the model, then the
  effort;

and anywhere after, `ctx`, a gauge of `▰` and `▱` maybe, and a percentage,
rounded.

What a script does not print is left out of the card.
