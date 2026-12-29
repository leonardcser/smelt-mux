# smelt-mux user guide

See the [README](README.md) for installation and setup.

In this guide, `C-a` means `Ctrl-a`. Press it and wait to see the available shortcuts.

## Updates

While smelt-mux runs, it keeps smelt and smelt-mux up to date on all your
machines. It looks every hour, and a machine that was offline follows a few
minutes after it is back. Each machine downloads for itself, checks the download
and runs the new program once before it replaces the old one. If anything fails,
the old one stays.

- Your agents and terminals run on. Agents that are idle restart into the new
  smelt by themselves, and go on where they were.
- smelt-mux restarts once you were in another window for a minute and nothing is
  open in it that you would lose.
- `smelt-mux update` does it now, and says how it went on each machine.
- Only builds that GitHub made update by themselves. For a local build,
  `smelt-mux update` will only install GitHub's latest build if it is the same
  commit. Otherwise, repeat the install steps to switch to `main`.
- The settings of smelt on each machine decide about smelt, such as
  `autoupgrade = "off"`.

A new version is ready about an hour after its commit, if the tests pass. If two
machines still have different ones, the list says so.

To update only by hand, put this into `~/.config/smelt-mux/config.toml`:

```toml
auto_update = false
```

## What is what

- An **agent** is a smelt session, whoever started it. You see the ones in the
  background too. One that another agent started hangs below it.
- A **terminal** is a shell or a program such as a server. Type `smelt` in a
  shell, and its window is that of the agent until you leave smelt.
- A **project** is a repository on a machine. It has **windows**, and each shows
  one agent or terminal, or several side by side.

## Keys

These are the ones you need most. `C-a ?` shows all of them.

| Key                         | What it does                             |
| --------------------------- | ---------------------------------------- |
| `C-a j`                     | The list of agents, with a live preview  |
| `C-a s`, `C-a U`            | The projects, the usage                  |
| `C-a m`                     | Toggle live machine stats                |
| `C-a f`                     | Find an agent, a project or a directory  |
| `C-a i`                     | The next agent that needs you            |
| `C-a h`                     | The agents that ended, to go on with     |
| `C-a a`, `C-a c`            | A new agent, a new terminal              |
| `C-a %`, `C-a "`            | Split to the right, or below             |
| `C-a 1` to `9`, `n` `p`     | Another window of the project            |
| `C-a l`                     | The last window of the project, and back |
| `C-a L`                     | The last project, and back               |
| `C-a` with an arrow         | Another pane                             |
| `C-a z`, `C-a x`            | Only this pane, end what is in it        |
| `C-a [`                     | Scroll, select and copy with keys of vi  |
| `C-a d`                     | Quit. Everything runs on                 |

`C-a m` toggles a floating panel with CPU, memory, GPU, disk and round-trip time.
It starts in the center. Drag it to move it; the position is saved across restarts.
Scroll over it to see more machines. Typing and clicks outside the panel still
go to the view underneath. Offline machines are listed at the bottom of the
sidebar. The status line warns when a disk is at least 95% full.

`C-a [` freezes the whole screen for copying, including the sidebar, previews,
status line and dialogs. Move with `hjkl` or arrows. Use `v` for text, `V` for
rows, `C-v` for a rectangle, or `C-a` to select the visible screen. You can also
drag with the mouse. `y` or `enter` copies and returns, `q` returns without
copying. In a window, move above the top to read the focused pane's history.

A new agent takes what you type at once, while its session still starts. If that
fails, your text stays and `enter` tries again. For this, smelt-mux keeps one
more `smelt` running for every machine it is connected to.

A new terminal is ready at once too. When you stay somewhere for half a second,
a shell loads your config in that directory, and the next terminal there gets
it. There is one for each machine. It is in no list and ends with the app. A
fresh one replaces it when another terminal ends and after five minutes, so only
a change of your config since then may be missing in it.

What you close ends: the agent, or the terminal. An agent can go on later, so it
ends without a question, and `u` in the list brings it back. smelt-mux asks first
if something would be lost, such as a terminal, the work of an agent, or text you
did not send. `y` ends it anyway, and any other key does not. It also asks if an
agent started others: `y` ends those too and `o` only that one. A smelt that has
control off can only be closed in its own terminal.

`C-a h` shows the agents that ended, the last one first. `enter` goes on with one
where it was. Type to search their titles, and from three letters on also what
was said in them. What another agent started shows only when you search for it.

A window follows its agent. After `/clear` or `/resume` it shows the other
session, and a session in which nothing was said ends.

Drop files on a program of another machine, and they are copied there first.
What you type meanwhile waits, and `esc` cancels. The machine keeps them for 7
days in `~/.cache/smelt-mux/drops`.

Images show in full where your terminal knows the graphics protocol of kitty, as
Ghostty and kitty do, but not inside tmux.

In the list:

| Key                         | What it does                              |
| --------------------------- | ----------------------------------------- |
| `enter`, `i`                | Open it, or type in its preview           |
| `a`, `A`                    | New agent in its checkout, or in the main |
| `t`, `T`                    | The terminal of its checkout, or the main |
| `y`, `Y`                    | Copy the path of its checkout, or of main |
| `space`, `R`                | Read or unread, mark all read             |
| `s`, `w`                    | Stash it, park it until it is done        |
| `dd`                        | End it, and its window. `C-a h` has it    |
| `u`, `C-r`                  | Undo, redo                                |
| `J`, `K`                    | Move it and its window down or up         |
| `h`, `l`                    | Fold what it started, or unfold it        |
| `zM`, `zR`                  | Fold all, unfold all                      |
| `v`                         | Select several                            |
| `n`, `N`                    | Next/previous unread, else busy or waiting |
| `/`                         | Find                                      |
| `tab`, `S-tab`              | The next view, the one before             |

In Projects, a project previews all its windows, a window shows its panes,
and a pane fills the preview. `l` expands a project or split window, then
moves to its first child. `h` folds it or goes to its parent. `zM` folds
all projects and windows, `zR` expands them. `enter` opens the selection.

The mark of an agent says how it is:

| Mark       | What it means                                                |
| ---------- | ------------------------------------------------------------ |
| orange `●` | It works                                                     |
| orange `○` | It waits for something it started, and goes on by itself      |
| orange `◌` | It is done, and processes it started still run               |
| violet `?` | It waits for your answer                                     |
| violet `●` | It finished something you have not seen                      |
| grey `○`   | It is done                                                   |
| `z`        | It sleeps. Open it to resume the conversation                |
| `✓`        | Its whole task is done                                       |

The end of a row says what the agent thinks with: `o56h` is Opus 5.6 at high
effort. The last letter is the effort, in the color it has in smelt: `l`, `m`,
`h`, `x` for xhigh, `!` for max and `u` for ultra.

An agent that goes to another project takes its window along, and you with it if
you look at it. From a split only its own pane goes.

The finder puts the places first that you go to often and lately. A project comes
before its agents, but an agent comes first when you type words of its title.
`enter` goes to what is open there, or else opens a terminal. `C-t` always opens
a new one.

In the finder, `esc` stops typing. The keys of the list then work on what is
selected: `y` copies its path, `a` starts an agent there. `i` goes on with
the search, `C-a f` starts a new one, and `esc` goes back. `C-y` copies the path
while you type.

A count repeats a move, as in `5j`. `C-g` goes back from a preview to the list.
In Agents and Projects, scroll or click a row to preview it. Click the selected
row to open it. Moving the pointer alone leaves the selection in place.

The agents of a project are in the order of its windows. Those without one come
last, and get one when you move them.

Agents that another agent started follow it as a tree, in the order they started
and wherever they work. They move and go away with it:

```text
 smelt                                    main
   ● release
   ├─ ? windows-build                       2m
   └─ ● docs
   ● port-tests +24
```

The tree below an agent is folded until you press `l`, and `+24` says how many
that hides. One that needs you shows even then. `h` folds it again. On an agent
with nothing to fold, `h` goes to the one that started it. A click on the lines
or on the number does the same.

What such an agent finishes is news for the one that started it, so it does not
call you. It does when it asks something, once you typed something else than an
answer in it, or when the agent that started it is gone.

The parked and the stashed ones are at the end of the list. Their section opens
when you move into it and closes when you leave. After the last one comes the
first again, and a held `j` or `k` is fast.

## After a reboot

The focused pane comes back first. Sleeping agents (`z`) stay in the list. Open
one to resume its conversation. Browsing the list does not start them. A terminal
that showed smelt resumes that conversation in its pane. Other terminals open a
fresh shell in the last known directory, without rerunning commands. Closing a
pane in smelt-mux forgets it. If a program disappears without a known exit, its
place stays open.

## Your own keys and commands

`~/.config/smelt-mux/config.toml` can add keys, and commands that run in the
directory of what is selected:

```toml
[keys]                  # everywhere, in front of every program
"<M-j>" = "agents"

[list]                  # only in the list
"x" = "stop"
"dd" = false            # nothing

[actions."gd"]
cmd = "smelt diff"
description = "review git changes"
checkout = "main"       # in the main checkout, not in the linked worktree
```

Your key wins over a default that it clashes with. `<space>gs` takes `<space>`
from read and unread, for example, so give that another key such as
`<space><space>`. [`config.example.toml`](config.example.toml) shows the rest.

## From a shell

`smelt-mux open` shows a directory in the app that runs, or starts the app with
it. It shows what you have open there, or else a new terminal:

```sh
smelt-mux open ~/dev/website
smelt-mux open dev:~/dev/trainer
```

It works in a shell on any of your machines while the app is connected.
`smelt-mux places` prints the directories that the finder offers, on all
machines, so this picks one with `fzf`:

```sh
smelt-mux open "$(smelt-mux places | fzf --scheme=path --tiebreak=index)"
```

Each machine offers up to 20,000 directories, the ones near your `roots` first.
A `+` after the count in the finder says there are more. To leave a big directory
out, name it in a `.ignore` file above it: `echo tmp >> ~/dev/.ignore`. Tools
such as `rg` and `fd` read that file too.

### Terminals

`smelt-mux terminal list` prints JSON with the IDs on this machine. `cwd` is
the starting directory. `foreground_cwd` is the current directory of the
foreground process, or null if the machine cannot tell.
`exit` is null while running, then e.g. `{"code": 0}` or `{"signal": 15}`.

`text` joins wrapped lines and includes scrollback. Use `--screen` for just
the current screen and `--ansi` for colors and styles. Reading a terminal
does not focus or resize it.

```sh
id=$(smelt-mux terminal start --size 100 30 -- 'npm run dev')
smelt-mux terminal text "$id" | tail -100
smelt-mux terminal text "$id" --screen
printf 'yes\r' | smelt-mux terminal send "$id"  # yes, then Enter
printf '\003' | smelt-mux terminal send "$id"   # Ctrl-C
```

`send` reads up to 1 MiB and sends it at EOF without adding Enter. Success
means the terminal accepted the bytes, not that the program read them. On
error, check the screen before retrying: some input may have arrived.

`smelt-mux terminal follow "$id"` streams new raw output, including control
sequences, until the program ends. It reports an error if output is lost.
`smelt-mux terminal wait "$id"` waits without printing. Both return the
program's exit code, or 128 plus the signal number.

`smelt-mux terminal focus "$id"` asks connected apps to show the terminal.
For another machine, put `ssh dev` before `smelt-mux`.

### Reading terminals across machines

From a machine with SSH access, use `smelt-mux terminal list --host dev`
and `smelt-mux terminal text dev/ID --screen --ansi`.

For the other direction, the machine running the app can give a trusted
remote account read access in `~/.config/smelt-mux/config.toml`:

```toml
machines = ["dev"]
read_terminals_from = ["dev"]
```

Restart the app after changing permissions. While it is connected, any
process running as that account on `dev` can list and read **all** terminals
on the app's machine, including arguments and scrollback that may contain
secrets. From `dev`, use the short hostname of the app's machine with `@`:

```sh
smelt-mux terminal list --host @macbook
smelt-mux terminal text @macbook/ID --ansi
```

Use a unique short hostname. If multiple apps share the same name, reads
fail rather than picking one. Sharing uses a separate SSH channel and needs
no SSH server on the app's machine. It grants no input, lifecycle or
forwarding access. It is separate from agent messaging and does not expose
native agent conversations.

## Usage

`C-a U` adds up the tokens and the cost of every session on every machine, by
day, model, project and machine. `h` and `l` change the period, `j` and `k`
switch between tokens and cost.

Below, charts show how busy the processor, the memory and the NVIDIA GPU of each
machine were, with the value now, the average and the peak. With several GPUs, it
is the busiest one. `disk` and `vram`, the memory of the GPU, are numbers only.
`H` and `L` change the time: the last hour, 24 hours or 7 days. Where a chart is
empty, the machine was off or asleep. Point at a time to see its numbers.

The bottom line shows how busy the machine of what you look at is now.

## For agents

An agent can start others, and terminals you can look at. They show up by
themselves:

```sh
smelt session start --host gpu-box -C ~/dev/trainer "Find out why it diverges"
smelt-mux terminal start --name server -- "npm run dev"
```

[`skills/smelt-mux`](skills/smelt-mux/SKILL.md) teaches them. Copy or link it
into `~/.config/smelt/skills`.

### Agents that message each other

With the [peers plugin](https://github.com/leonardcser/smelt/blob/main/docs/docs/extend/bundled-plugins.md#peers)
of smelt, agents find and message each other, also on other machines. Your
machine reaches the others with `ssh`, but they may not reach yours. Let them
message the agents on it in `~/.config/smelt-mux/config.toml`:

```toml
machines = ["dev"]
messages_from = ["dev"]
```

While smelt-mux runs, agents on `dev` then see which agents run on your machine
and can message them. They cannot do anything else, and your machine opens no
port. List it on `dev` by its host name, in `~/.config/smelt/init.lua`:

```lua
require("smelt.plugins.peers").setup({ hosts = { "macbook" }, name = "dev" })
```

And on your machine, so its agents can answer:

```lua
require("smelt.plugins.peers").setup({ hosts = { "dev" }, name = "macbook" })
```

## How it works

```mermaid
flowchart LR
  subgraph here [Your machine]
    app[smelt-mux]
    preview[smelt draws a session]
    app --> preview
  end
  subgraph there [Another machine]
    sessions[smelt sessions]
    watch[smelt-mux watch]
    terminals[terminals]
    record[smelt-mux record]
    watch -.-> terminals
    watch -. starts .-> record
  end
  preview -- "ssh: what changes in the session" --> sessions
  app -- "ssh: which sessions run, usage" --> sessions
  app -- "ssh: load, which terminals run" --> watch
  app -- "ssh: a terminal" --> terminals
```

All of this shares two SSH connections to each machine, one for the sessions and
one for the rest, so a terminal that prints a lot does not slow down the agents.
A machine that is off, asleep or out of reach shows as `offline`, and comes back
by itself.

A connection stays open for a minute after its last use. If your SSH config sets
a `ControlPath` for the machine, that one is used instead.

The 30 agents and terminals you looked at last stay connected, so going back to
one is instant. An SSH server usually lets 10 programs share a connection. Each
of the 30 is one, and two more wait for the next terminal. Any beyond the limit
work too, but they open slower, since each logs in by itself. To raise it, set
`MaxSessions 100` in `/etc/ssh/sshd_config` on the machine and reload its SSH
server.

`smelt-mux watch` runs only while the app is connected. What stays are the
sessions, one small process for each terminal, and one that records how busy the
machine is, every minute. It keeps 7 days in `~/.local/state/smelt-mux/load`
and starts again the first time the app connects after a restart of the machine.

It is built from the libraries of smelt: `smelt-control` finds, starts and
watches sessions anywhere, `smelt-pty` runs, serves and shows terminals, and
`smelt-term` draws. Agents of another program would be one more
[`Source`](src/source/mod.rs).

## Development

```sh
scripts/check
```

`cargo update smelt-control` moves to the latest commit of smelt. To
try changes of smelt before you push them, name your checkout of it in
`.cargo/config.toml`, which Git ignores:

```toml
[patch."https://github.com/leonardcser/smelt"]
smelt-control = { path = "../smelt/crates/control" }
smelt-pty = { path = "../smelt/crates/pty" }
smelt-style = { path = "../smelt/crates/style" }
smelt-term = { path = "../smelt/crates/term" }
smelt-upgrade = { path = "../smelt/crates/upgrade" }
smelt-worktree = { path = "../smelt/crates/worktree" }
```

This changes `Cargo.lock` too. Remove it again before you commit or run
`scripts/check`.
