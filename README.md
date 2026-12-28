# smelt-mux

Manage [smelt](https://github.com/leonardcser/smelt) agents and terminals across
local and remote machines from one terminal. Sessions keep running when you quit
or lose your connection. Reopen `smelt-mux` to pick up where you left off.

## Install

On each machine, install both tools with Cargo:

```sh
cargo install --locked --branch main --git https://github.com/leonardcser/smelt smelt-agent
cargo install --locked --git https://github.com/leonardcser/smelt-mux
```

Check that `command -v smelt` points to `~/.cargo/bin/smelt`. To follow smelt's
`main` branch, add this to `~/.config/smelt/init.lua`:

```lua
smelt.settings.autoupgrade_channel = "unstable"
```

Run `smelt-mux update --here` to switch to builds that [update automatically](GUIDE.md#updates).

## Connect remote machines (optional)

On your local machine, add the hosts you can reach over SSH to
`~/.config/smelt-mux/config.toml`:

```toml
machines = ["dev", "gpu-box"]
```

## Get started

Run `smelt-mux`. In the agent list, press `a` to start an agent or `Enter` to
open the selected one.

For shortcuts, press `Ctrl-a`, release it, then press the next key.

| Shortcut | Action |
| --- | --- |
| `Ctrl-a j` | Return to the agent list |
| `Ctrl-a f` | Find an agent, project or directory |
| `Ctrl-a i` | Jump to the next agent that needs you |
| `Ctrl-a c` | Open a terminal |
| `Ctrl-a d` | Detach and leave sessions running |
| `Ctrl-a ?` | Show all shortcuts |

See the [user guide](GUIDE.md) for more shortcuts, shell commands and agent
workflows, or [config.example.toml](config.example.toml) for configuration options.
