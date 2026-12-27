# Contributing to Liten

Bug fixes, documentation and tests on other computers are welcome. For something large, open an issue
first, so that nobody works for nothing.

## Report an issue

Search the [issue tracker](https://github.com/donskyblock/liten/issues) first. Useful to know:

- `liten-comp --version`, your distribution, graphics card and driver, and whether it was a login session or a window.
- What you did, what you expected and what happened.
- `~/.local/state/liten/session.log`, or `session.log.old` for the session before. For the login screen,
  `/var/lib/greetd/.local/state/liten/greeter.log`.
- For displays: `~/.config/liten/displays`, and which port is which. For wallpapers: `wpectl env`.

Look through logs for anything private before you post them.

## Build and test

```sh
./install.sh --deps                               # once, for the packages
cargo build --workspace
cargo test --workspace
cargo test -p liten-comp -- --ignored             # needs a graphics card
target/debug/liten-comp --nested                  # the desktop in a window
target/debug/liten-comp --nested --greeter        # the login screen in a window
```

Build the whole workspace before you run it: the compositor starts the shell and the lock screen that
are next to it.

| Variable | |
| --- | --- |
| `LITEN_OUTPUTS="1280x800,900x640@1.5,1000x600:hdr"` | Several displays in one window |
| `LITEN_IDLE=2` | A minute of the sleep timer lasts two seconds, and it also runs in a window |
| `LITEN_GREETER_DIR=/some/folder` | Where the login screen looks for how users like it |

To log in for real in a window, run it under `fakegreet`, which comes with the source of greetd.

| Path | What lives there |
| --- | --- |
| `crates/liten-comp` | The compositor: windows, displays, input, screen capture, locking |
| `crates/liten-shell` | Bar, dock, launcher and popups, as layer surfaces. Talks to the compositor over a pipe |
| `crates/liten-lock` | The lock screen, and the login screen in `src/bin/liten-greet` |
| `crates/liten-share` | Asks what to share when a program wants to see the screen |
| `crates/liten-draw` | Text, icons, colours, settings, shortcuts and wallpapers, shared by everything |
| `crates/liten-win` | One window with widgets, for the programs |
| `crates/liten-files`, `-term`, `-edit`, `-view`, `-calc`, `-settings` | The programs |
| `session` | What is installed besides programs: the session, portal, systemd and greetd |
| `docs` | The [guide](docs/guide.md) and pictures |

## Open a pull request

- Keep it to one thing, and write like the code around it. Comments say why, in plain words.
- Say what changes for the user, with a picture if it can be seen.
- Say what you tried and on which hardware, and what you could not try.
- Update the guide when settings, keys or files change, and add a line to the [changelog](CHANGELOG.md).
- What you send in is licensed under [GPL-3.0-or-later](LICENSE), like the rest.

## Release

The version of everything is in `Cargo.toml`, under `[workspace.package]`. Run `cargo build` so that
`Cargo.lock` follows, and move the changelog along.
