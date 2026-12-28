---
name: smelt-mux
description: Start agents and terminals that the user sees in smelt-mux, on this machine or another one. Load when the user asks for agents on several machines, or for a server or a long command they can watch.
---

# Agents and terminals in smelt-mux

smelt-mux shows the user every smelt session and every terminal of all their
machines. Whatever you start with these commands appears there by itself, keeps
running without you, and the user can open it and type in it.

## Agents

```bash
smelt session start -C <dir> "task"                   # on this machine
smelt session start --host <machine> -C <dir> "task"  # on another one
```

Both print the ID of the session: `<id>` here, `<machine>/<id>` elsewhere. Every
other `smelt session` command takes that ID, such as:

```bash
smelt session list --host <machine>
smelt session last <id>
```

- `<machine>` is a name that `ssh` knows. The machines of the user are in
  `~/.config/smelt-mux/config.toml`. Ask when none was named.
- `<dir>` is a directory of that machine. Check with `ssh <machine> ls <dir>`
  when you are not sure.
- An agent there does not know what you know. Give it the whole task.
- Start only as many as the user asked for.

## Terminals

Use one for a program the user may want to look at, such as a server or a long
build. Use your own shell for everything else.

```bash
smelt-mux terminal start --name server --cwd <dir> -- "npm run dev"
smelt-mux terminal list
smelt-mux terminal text <id> --screen
printf 'yes\r' | smelt-mux terminal send <id>
smelt-mux terminal follow <id>
smelt-mux terminal wait <id>
smelt-mux terminal focus <id>
smelt-mux terminal stop <id>
```

For reads, use `smelt-mux terminal list --host dev` and `smelt-mux terminal text dev/<id>`.
If a machine shares its terminals back over the app connection, use `@name`
instead of `dev`. This only supports `list` and `text`. Other remote commands
need SSH.

- Omit `--screen` for scrollback and pipe through `tail`.
- `send` sends stdin as is. `\r` presses Enter. Check what is running first.
  Only send input to terminals you started or were asked to control. Check
  the screen before retrying after an error.
- `follow` streams new raw output. `wait` is silent. Both return the exit status.
- `focus` changes what the user sees. Only use it when asked.
- A program that ends leaves its last screen until you or the user stop it.
- Stop only the ones you started.

## Showing a directory

`smelt-mux open <dir>` puts a directory in front of the user, on the machine you
run it on. That takes the screen from what they look at, so do it only when they
ask.
