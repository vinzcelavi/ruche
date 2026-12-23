# Ruche

A Zed-looking terminal for macOS that only does terminals: tabs in a left
sidebar, `cmd-t` opens a Claude Code instance in `~/code`, and sessions keep
running when the app quits.

On a first launch, with no tab to come back to, Ruche opens a Claude tab.

Design decisions are in `docs/BRIEF.md`, milestones in `docs/TODO.md`.

Language: code and documentation are in English.

## Install

Ruche is built from source; it needs a Rust toolchain and Xcode's command line
tools.

```sh
scripts/bundle.sh                      # builds target/release/Ruche.app
open target/release/Ruche.app
```

The script builds the release binary, then assembles and signs the bundle under
`target/release/`. Without a certificate the signature is ad-hoc, and macOS
forgets the app's permissions at every build; to keep them, name one once with
`git config ruche.signIdentity "Apple Development: …"` (`security find-identity
-v -p codesigning` lists yours). It installs nothing; copy `Ruche.app` to
`/Applications` yourself if you want it there.

Without the bundle, `cargo run --release` works too. The only difference is
notifications: a bare binary posts them through `osascript`, and clicking one
cannot bring its tab back.

After rebuilding, use **Ruche → Quit and Stop All Sessions** once: a daemon
started by an older build keeps running the older code, and the two may not
understand each other.

## Shortcuts

| Keys | Action |
|---|---|
| `cmd-t` | New Claude tab: a login shell in `new_tab.cwd` that runs `new_tab.command`; the tab closes when the command exits, and the shell stays only when it fails |
| `cmd-shift-t` | The same with the other account, the first of `new_tab.accounts` |
| `cmd-alt-t` | New plain shell tab |
| `cmd-n` | New draft: a tab of plain text (see below) |
| `cmd-enter` | In a draft: put its text in the terminal used last, without sending it |
| `cmd-shift-s` | In a draft: save a copy of its text to a file |
| `cmd-w` | Close the tab (asks first when something other than the shell runs in it, or when a draft has text that is not in a file) |
| `cmd-1` … `cmd-9` | Go to tab 1 … 9, counted from the top of the sidebar (tabs of folded projects are skipped) |
| `cmd-shift-]` / `cmd-shift-[`, `ctrl-tab` / `ctrl-shift-tab` | Next / previous tab |
| `cmd-d` / `cmd-shift-d` | Split the focused pane right / down, with a new shell |
| `cmd-alt-arrows` | Move the keyboard to the pane on that side |
| `cmd-c` / `cmd-v` | Copy the selection / paste. In a Claude tab, pasting an image hands it to Claude Code and shows a thumbnail for a few seconds |
| `cmd-a` | In a Claude tab: select the text typed in the prompt. `cmd-c` copies it; deleting, typing or pasting replaces it, as in a text field (Ruche sends ctrl-c, which empties the prompt, except while Claude works) |
| `ctrl-g` | In a Claude tab: edit the prompt in a draft (see Drafts) |
| `cmd-+` / `cmd--` / `cmd-0` | Bigger / smaller text (terminal and sidebar) / back to the settings' sizes. Not saved |
| `cmd-s` | Hide the sidebar, or show it again. A relaunch always shows it |
| `cmd-,` | Settings panel |
| `cmd-k` | Go to a Claude: the ones that are open, with what each is doing, its project and its branch. Those at work come first, the ones that wait for you ahead, then the ones whose run ended last; the tab you are in follows the same rule. Type words of the title, the project or the branch, in any order, accents or not |
| `cmd-shift-p` | Command palette: every command that can run from where the keyboard is, by its name, with its shortcut. Type a few letters of it (`nst` for New Shell Tab), the arrows move, `enter` runs it, `escape` closes. The ones run last come first |
| `cmd-shift-k` | Clear the screen and the scrollback |
| `cmd-f` | Search the terminal and its scrollback (see [Search](#search)) |
| `cmd-g` / `cmd-shift-g` | Next / previous match, while the search bar is open |
| `cmd-h` / `cmd-alt-h` | Hide Ruche / the other apps |
| `cmd-q` | Quit the app; sessions keep running |

In the terminal: `shift-enter` sends a line feed (a new line without
submitting, in Claude Code), `alt-left` / `alt-right` move by word,
`cmd-left` / `cmd-right` go to the start / end of the line, `cmd-backspace`
deletes the line.

With the mouse: drag to select, double click for a word, triple click for a
line; hold `shift` to select in a program that tracks the mouse. Claude tabs
need no `shift`, fullscreen mode included: Claude Code gets the plain clicks and
the wheel, Ruche the rest of the left button. Copying in a Claude tab joins
again the rows Claude Code cut to fit the window, and drops the margin they
share. Drop files
from the Finder to paste their paths (Claude Code turns an image's path into
the image). In a Claude tab, hover an `[Image #N]` to see the picture, when it
was pasted or dropped in Ruche; hover the word `history` in Claude Code's status
line (see `docs/STATUS-LINE-HISTORY.md`) to see all the prompts of the
conversation, the latest at the bottom, and click one to scroll to it (see
[Back to a prompt](#back-to-a-prompt)), or the button at its right to copy it;
`cmd`-click
a link, such as the pull request below that line, to open it (Claude Code does,
in fullscreen mode). In the
sidebar: click a tab to show it, double click to rename it, drag to reorder,
`+` for a new Claude tab (a plain shell with `alt` held), the cross that appears
on a hovered tab to close it,
rest on a tab to see its whole title, folder and git branch (each with a button
that copies it), and for Claude the account, model, effort and context (read from
its status line, see `docs/STATUS-LINE-HISTORY.md`),
right click on a Claude tab → **Add Folder to Claude…** to pick a folder that
Ruche hands to Claude Code as `/add-dir <folder>` (Claude then asks to confirm;
type it on an empty prompt, as the command is added to whatever is there). Drag the line between two panes to resize them.
Drag the sidebar's right edge to make it wider or narrower (160 to 480 pixels);
a double click on it goes back to 220. Dragged far to the left, it hides the
sidebar, as `cmd-s` does.

The sidebar can hold projects: the `+` next to **Projects** adds a folder, the
`+` of a hovered project opens a Claude tab in that folder, or a plain shell with
`alt` held (also in its right click menu). Tabs are filed by
hand, by dropping them on a project or with a right click (**Move to …**);
filing a tab does not change the folder it runs in. Click a project to fold it:
it then shows when one of its tabs works or waits. Drag a project onto another
one to reorder them. A project shows the icon found in its folder, its favicon or
its app icon (`public/`, `app/`, `assets/`, an Xcode `AppIcon`…), looked for when
Ruche opens or the project is added; without one, a folder. Right click on a tab → **Pin**
keeps it on top; unpinned, it goes back to its project. Removing a project
keeps its tabs.

A tab closes when its shell ends (`exit`, `ctrl-d`). If the shell is killed
instead, the tab stays, marked "exited", with Restart and Close.

A new tab, or a hidden tab you select, takes the place of the focused pane's
session; the session it replaces keeps running, hidden.

### Drafts

`cmd-n` opens a tab to write a prompt or a message in: plain text, line numbers,
the usual macOS keys (by word with `alt`, to the end of the row with `cmd`, undo
with `cmd-z`). There is no file to name or to save. `cmd-enter` pastes the text
in the terminal you used last, which comes on screen; pressing `enter` there is
up to you. The draft stays, until you close its tab. Files dropped from the
Finder put their paths where they fall, escaped as a drop in the terminal
types them, for Claude Code to find the files.

Lines go by Zed's keys: `cmd-shift-enter` opens one above, `cmd-shift-k`
deletes it, `alt-up` / `alt-down` move it, `alt-shift-up` / `alt-shift-down`
copy it above / below, `cmd-]` / `cmd-[` indent / outdent it; all of them take
every line of the selection. With nothing selected, `cmd-c` and `cmd-x` take the
whole line, and `cmd-v` puts it back above the caret's line. `cmd-enter` stays
Ruche's: Zed opens a line below with it.

To keep one as a file, `cmd-shift-s` asks where, starting from the folder of the
terminal you used last. The name it suggests ends in `.md`; type any other
extension. It is a copy: what you write in the draft afterwards is not in the
file until you save again.

Drafts are at the bottom of the sidebar, under **Drafts**, named after their
first line. They cannot be pinned, filed under a project or reordered. An empty
one is used again by `cmd-n`.

In a Claude tab, `ctrl-g` opens the prompt in a draft, which takes the tab's
place: Claude Code's "open in editor", with Ruche as the editor (Ruche starts
`claude` with `VISUAL` set to `ruche edit`). `cmd-enter` gives the text back to
Claude and its tab comes back; closing the draft leaves the prompt as it was.

## Settings

`~/.config/ruche/settings.json`, created on first launch with commented
defaults. Comments and trailing commas are allowed. The file is reloaded while
the app runs; a file that cannot be read falls back to the defaults.

**Open settings.json**, at the bottom of the settings panel (`cmd-,`), opens the
file in a draft, colored as Zed colors JSON with the theme's syntax colors.
`cmd-enter` saves it and applies it at once, unless it does
not read as settings: then it says why and the file is left as it was. Closing
the draft without `cmd-enter` leaves the file as it was too.

| Key | Default | |
|---|---|---|
| `theme.mode` | `"dark"` | `"dark"`, `"light"` or `"system"` (follow macOS) |
| `theme.dark` | `"Catppuccin Mocha (Blue Blur+)"` | Theme used in dark mode |
| `theme.light` | `"Catppuccin Latte (Blue Blur+)"` | Theme used in light mode |
| `ui_font_family` | `"IBM Plex Sans"` | Font of the sidebar |
| `ui_font_size` | `16` | |
| `buffer_font_family` | `"Lilex"` | Font of the terminal |
| `buffer_font_size` | `12` | |
| `terminal.shell.program` | `"/bin/zsh"` | Shell of every tab |
| `terminal.scrollback_lines` | `10000` | Applies to new tabs |
| `terminal.option_as_meta` | `false` | `true`: option-letter sends ESC + letter instead of typing the layout's character |
| `new_tab.cwd` | `"~/code"` | Directory of new tabs |
| `new_tab.command` | `"claude"` | What `cmd-t` runs |
| `new_tab.status_hooks` | `true` | Give the command Ruche's hooks (`--settings <file>`), which feed the tab's status. Turn off if the command is not Claude Code |
| `window.opacity` | none | From `0.3` to `1` (opaque), for the whole window, terminals included, with any theme. Text, colored cells, menus and panels stay opaque. Left out, the theme decides |
| `window.blur` | none | With an opacity under 1: whether what is behind the window is blurred or sharp. Left out, the theme decides |
| `new_tab.accounts` | `[]` | Other accounts of Claude Code: `{ "name": "work", "command": "claude-work", "folders": ["~/work"] }`. The command is run by your shell, so a function or an alias will do. `cmd-shift-t` opens the first one, in the first of its `folders` (`new_tab.cwd` without any); the `+` of a project in one of them opens it too. A tab keeps its account when it is restored |
| `sidebar.width` | `220` | In pixels. Also set by dragging the sidebar's right edge |
| `sidebar.floating` | `true` | The sidebar is a rounded card detached from the window's edges. `false`: a panel that fills the window's left side |
| `sidebar.compact` | `false` | Each tab on one line, without its branch or the badge of its last commit's author. Also a switch in the settings panel |
| `sidebar.waiting_animation` | `"glow"` | How a tab whose Claude waits for you calls for you. `"glow"`: its background breathes in yellow, its title turns yellow and Claude's sphere shakes. `"shake"`: the whole row shakes sideways. `"shake_tint"`: it shakes over a light yellow background |

The gear at the bottom of the sidebar (`cmd-,`) opens a panel to pick the theme:
click one, or go through them with the up and down arrows; the app changes at
once. Under the themes, it has a switch for the floating sidebar, a slider
for the window's opacity and a switch for the blur. The last switch
is macOS's, not the file's (see [Keep the Mac awake](#keep-the-mac-awake)). The panel writes the
matching keys of `settings.json` and leaves the rest of the file, comments
included, alone. To leave the opacity and the blur to the theme again, remove
them from the file.

macOS does not blur anything when **Reduce transparency** is on (System
Settings, Accessibility, Display): what is behind the window is then sharp
whatever the blur setting.

Themes are Zed theme files. Built in: Zed's own (One, Ayu, Gruvbox), Catppuccin
with and without blur, Dracula, Everforest, GitHub, Kanagawa, Noctis Obscuro,
Nord, Rosé Pine, Tokyo Night and Vercel. Any `*.json` in
`~/.config/ruche/themes/` is read too, so a Zed theme drops in.
`scripts/vendor-themes.py` downloads the ones in `assets/themes/zed/`, each with
its license (all MIT).

Lilex and IBM Plex Sans are embedded in the binary. Nothing is read from a Zed
installation.

## Branches

A tab whose folder is in a git repository shows its branch under its title, in
small and in a gray fainter than the title, terminal tabs included. A branch too
long for the sidebar fades out; under the pointer, it slides to its end, as on
the tab's card. Ruche reads it again every two seconds, so a
checkout or a `cd` in the tab shows on its own. In a Claude tab the folder is
Claude's, followed into the worktrees it goes into, which its hooks do not
tell: the daemon looks at Claude's process every second.

The picture of whoever made the last commit of that branch, you included,
sits as a badge at the bottom right of the tab's icon, unless it is Claude
(git's `noreply@anthropic.com`), whose mark is there already: from GitHub, through `gh`, when the repository is there, and kept
in `pictures/` in the state directory; their initials otherwise. Ruche looks at
the author once a minute.

A tab's card, which opens when the pointer rests on the tab, tells the worktree
the tab is in, when it is one added to its repository, as Claude Code adds them.
Both lines are in Claude's darker orange: the project's path, without
`.claude/worktrees/<name>`, then the worktree's name after a folder icon. The
folder's copy button still copies where the tab really is.

## Claude status

Each tab where Claude is shows it with a sphere of pixels, like LEDs lit from
the top left: its pixels flash near white and fade back while Claude works; it
is in the theme's warning color when Claude waits for you (to grant a
permission, or to answer a question in the last three lines of its turn), and
gray and still the rest of the time. A tab whose Claude waits glows in yellow (or shakes, see `sidebar.waiting_animation`) until you answer; in the tab you are in, it keeps still. Ruche's icon in the Dock shows a dot for each
Claude that waits, in neon yellow, then for each at work, in neon orange, on a
dark pill in its top right corner (five at most). Each dot is that same
sphere; those of a Claude at work sparkle eight times a second,
which costs Ruche and the Dock a couple of percent of a core while Claudes
work, and nothing otherwise. When one more starts waiting while you are in another app,
Ruche's icon jumps in the Dock until you come back. An interrupted Claude rests, as its title tells. While Claude works, the sphere
takes the background color of the account's badge, when your status line starts with
one, lighter or darker if it would not show on the sidebar; it is orange
otherwise.

A tab whose Claude finished while you were elsewhere gets a dot at the end of
its title, in the honey of Ruche's bee, until you come to it; a collapsed
project shows the dot of its tabs.

When Claude works through a Markdown checklist, as `/next` and `/afk` do with
`docs/TODO.md`, its tab fills from the left as far as the run went, with the
count of points done (`52/71`) beside the title: in Claude's color while it
works, yellow while it waits for you, green once no point is left, gray when it
stopped halfway. The checklist is the last Markdown file with two boxes or more
that Claude wrote in the conversation, with its tools or with a shell command
that names it, and the tab follows whatever changes it afterwards; sections whose heading starts with
"Later", "Ideas", "To discuss" (or "Plus tard", "Idées", "À discuter") do not
count, and a point marked ⛔ is blocked. Rest on the tab: its card shows the
run, the points done last (with how long ago, when Ruche saw them ticked), the
point being worked on with what Claude is about to do, the next ones, and the
blocked ones. Needs the daemon of this version: "Quit and Stop All Sessions"
once.

While Claude works in a tab, a band of light crosses its title, over and over.
In a project, or among the tabs in none, a tab where Claude starts working
moves to the top, and stays there once Claude is done: the latest runs gather
at the top, and no tab goes back and forth. Pinned tabs keep the order you
gave them.

When Claude finishes or starts waiting in a tab you are not looking at, Ruche
posts a notification: the tab's title, its folder, and what Claude wants. The
reminder Claude Code sends a minute after it finished is left out. To keep
notifications on screen until you dismiss them, which only macOS can decide, set
Ruche's alert style to Persistent in System Settings → Notifications.

If your own Claude Code hooks post notifications too, you get both. Have them
stay quiet for the Claudes that Ruche launches: `RUCHE_SESSION_ID` is set, and
`claude` runs with `--settings …/claude-settings.json`.

This comes from Claude Code hooks declared in a file Ruche owns
(`claude-settings.json` in its state directory) and passed with
`claude --settings`. A Claude you start yourself in a tab does not have them: the
sidebar still shows when it works, from the title it gives the terminal, but not
when it waits, and its prompts are not shown over the word `history`. Your
`~/.claude/settings.json` is never touched.

The hooks also tell where Claude Code keeps its configuration (`~/.claude`, or
`CLAUDE_CONFIG_DIR`). The prompts shown over the word `history` are read there,
from `history.jsonl`.

## Search

`cmd-f` opens a bar over the bottom of the focused terminal. It looks for what you type
as plain text, whatever its case, in the scrollback and on the screen, and goes
on as new output comes. `enter` goes to the next match, downwards, and
`shift-enter` to the previous one, as the two arrows do. So do `cmd-g` and
`cmd-shift-g`, even with the keyboard back in the terminal. `escape` or the cross
closes the bar and goes back to the latest output. Only the last 10,000 matches
count.

A program that draws on the whole screen (vim, less) has no scrollback: there, the
search covers what is on screen. Claude Code in its fullscreen mode has none
either, but Ruche has it scroll, with its own keys: a match that is not on screen
is looked for page by page, a conversation of a thousand rows in a few seconds, up
from the latest message once you stop typing, then up or down with `shift-enter`
and `enter`, and around. The bar counts the matches on screen only. Typing, the
wheel or `escape` stops it.

The daemon searches: after an update, that takes a "Quit and Stop All Sessions".
Until then, the bar says so.

## Back to a prompt

A click on a prompt, in the list shown over the word `history`, scrolls to where
Claude Code shows it, and the list closes. A prompt sent several times is told
from the others by its place. One that is no longer there (after `/clear`, or
past `terminal.scrollback_lines`) says "Not found".

In Claude Code's fullscreen mode, the terminal has no scrollback: Ruche has
Claude Code itself go up, with its own keys (`ctrl-end`, then `page up` until the
prompt shows), which takes a moment for one far above; a key or the wheel stops
it. Otherwise the daemon finds it, if it is recent enough: after an update, that
takes a "Quit and Stop All Sessions". Until then, a click copies the prompt.

## Keep the Mac awake

**Keep awake, lid closed**, in the settings panel (`cmd-,`), keeps the Mac from
sleeping, even with its lid closed (`pmset -a disablesleep 1`); the coffee bean
at the top of the sidebar is green while it does. It is a setting of the whole
system, not Ruche's: it stays on once Ruche quits, until you turn it off. Ruche
reads it again every five seconds, so a change made in a terminal shows too. With
the lid closed, the Mac keeps running, on battery as well: turn it off before
putting it in a bag.

macOS asks for an administrator's password each time it changes. To be asked no
more, allow these two commands, and nothing else, without a password:

```sh
echo "$USER ALL=(root) NOPASSWD: /usr/bin/pmset -a disablesleep 0, /usr/bin/pmset -a disablesleep 1" > /tmp/ruche-pmset
visudo -cf /tmp/ruche-pmset && sudo install -o root -g wheel -m 0440 /tmp/ruche-pmset /etc/sudoers.d/ruche-pmset
```

`sudo rm /etc/sudoers.d/ruche-pmset` takes it back.

## Terminal status

A tab where Claude is not shows a `>_` in pixels, as big as those of Claude's
sphere and in the gray of a sphere at rest, its top left pixel white as the
sphere's shine. While its shell runs something, a band of light sweeps its pixels every
two seconds. When that ends in a tab you are not typing in, they turn yellow
and shake until you come to the tab or start something else in it. The daemon looks once a
second, so a command that short may go unseen.

A terminal tab where you start `claude` by hand shows Claude's sphere instead,
sparkling while Claude works, as long as Claude runs there. It learns that from
the title Claude sets, as it has none of Ruche's hooks, so it never turns yellow
when Claude waits for you. Under a name you gave the tab, which hides that
title, Claude is told by its program, `claude` or a binary of its native
installer named after its version (`2.1.337`): the sphere shows, but does not
sparkle.

The daemon tells the app what the shells run, and only a daemon of this build or
later can: after an update, both take effect once the daemon restarts (**Ruche →
Quit and Stop All Sessions**, then open Ruche again). With an older daemon the
icon simply stays still.

## How it works

One binary, three roles:

- `ruche` is the app (GPUI). It draws what it is sent and forwards keys and
  mouse; it never parses terminal output.
- `ruche daemon` owns every PTY, its process and its terminal state
  (`alacritty_terminal`). The app starts it, detached, when its socket does
  not answer, and talks to it over a Unix socket (length-prefixed `postcard`
  frames): a full snapshot of the screen on attach, then only the rows that
  changed.
- `ruche hook <event>` is what Claude Code's hooks run; it tells the daemon
  and exits.

Quitting the app leaves the daemon and its sessions running; relaunching
finds the same tabs, panes and screens. The tabs, their order, names,
directories, Claude conversation ids and the pane layout are also written to
`sessions.json` on every change, so after a reboot (or "Quit and Stop All
Sessions") the daemon recreates them: shells in their last directory, Claude
tabs with `claude --resume <id>`, those on screen at once and the others one
second apart.

State lives in `~/Library/Application Support/Ruche/`: `daemon.sock`,
`daemon.lock`, `daemon.log`, `sessions.json`, `claude-settings.json`, and
`window.json` and `drafts.json`, where the app keeps the window's size and place
and the text of the drafts for its next launch.
`RUCHE_STATE_DIR` and `RUCHE_CONFIG_DIR` move the state and settings
directories, which is how tests and trial runs stay out of the real ones.

## Development

```sh
cargo build
cargo clippy --all-targets -- -D warnings
cargo test
```

Tests run real PTYs with `/bin/sh` and fake commands; they never start the
real `claude`. `cargo run --example dump_sessions` prints what the daemon
holds for each session (size, title, screen as text).
