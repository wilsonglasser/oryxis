# Command line

```
oryxis [OPTIONS] [USER@HOST[:PORT]]
```

`oryxis user@host` connects in a tab, in the window already open if there is
one. Without a host it just opens the app. The user is required: a bare name
is not taken for a host.

| Option | What it does | The setting it stands for |
|---|---|---|
| `-t`, `--title <name>` | Names the tab `user@host` opens | |
| `--connect <id>` | Opens a saved host, by its id. A host's own shortcut uses it | |
| `--render-mode <mode>` | Picks the graphics renderer: `auto`, `opengl` or `software` | Settings > Interface > Graphics renderer |
| `--performance-mode` | Turns off the terminal's live highlighting and the tab gradient | Settings > Interface > Performance mode |
| `--offline` | Oryxis makes no request of its own: no update check, no font or plugin download | Settings > Advanced > Offline mode |
| `--debug-log` | Writes the debug log for the whole run | Settings > Advanced > Debug logging |
| `-h`, `--help` | Shows the options | |

An option that takes a value also accepts `--option=value`. A value that is
missing or wrong is an error, and nothing opens. An option Oryxis does not
know is ignored, with a line on the terminal.

`--render-mode`, `--performance-mode` and `--offline` last for that run and
never change the settings. They belong to the window the command opens: when
Oryxis is already open, `oryxis --offline user@host` hands the host over to
that window, which stays as it is.

## Which renderer wins

1. `--render-mode`
2. The `ICED_BACKEND` environment variable (`vello-cpu` is the software
   renderer, `wgpu` the graphics card)
3. Settings > Interface > Graphics renderer

"Active renderer", in the same place, shows the one in use. `WGPU_BACKEND`
picks the graphics API (`vulkan`, `dx12`, `metal`, `gl`) while the setting is
Automatic.

## Without a graphics card

A virtual machine, a remote session or an old computer may have none. On
Windows, Oryxis finds out by itself, uses the software renderer and turns
Performance mode on, once. To ask for it:

```
oryxis --render-mode software --performance-mode
```

With the software renderer the terminal is drawn at most 30 times a second.

## Without a network

```
oryxis --offline
```

A language in Chinese, Japanese or Korean downloads its font the first time.
Without a network, take the `oryxis-offline-<platform>-<arch>` package of the
[release](https://github.com/wilsonglasser/oryxis/releases): the fonts and
the plugins are inside, and Offline mode is already on.
