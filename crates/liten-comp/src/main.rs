//! The Liten compositor: puts windows on the screen and gives them the keyboard and mouse.

mod colour;
mod cursor;
mod deco;
mod desktop;
mod edid;
mod grabs;
mod handlers;
mod input;
mod keys;
mod live;
mod outputs;
mod outside;
mod overview;
mod paint;
mod session;
mod shot;
mod state;
mod surface;
mod udev;
mod winit;
mod wm;

use std::time::Duration;

use smithay::reexports::{
    calloop::{
        timer::{TimeoutAction, Timer},
        EventLoop,
    },
    wayland_server::Display,
};
pub use state::Liten;

const HELP: &str = "\
Usage: liten-comp [OPTIONS]

  -c, --command COMMAND  Run a command once the desktop is up
      --nested           Run in a window of the current desktop
      --tty              Take over the screen
      --greeter          Ask who wants to log in, for greetd (see liten-greeter)
  -h, --help             Show this text
  -V, --version          Show the version

Without --nested or --tty it runs in a window if there is a desktop to put one on.
";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (mut commands, mut nested, mut greeter) = (Vec::new(), None, false);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--command" => commands.push(args.next().ok_or("--command needs a command")?),
            "--nested" => nested = Some(true),
            "--tty" => nested = Some(false),
            "--greeter" => greeter = true,
            "-h" | "--help" => return Ok(print!("{HELP}")),
            "-V" | "--version" => return Ok(println!("liten {}", env!("CARGO_PKG_VERSION"))),
            other => return Err(format!("unknown option {other}; try --help").into()),
        }
    }
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,liten_comp=info".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();
    liten_draw::config::migrate();

    let mut event_loop: EventLoop<'static, Liten> = EventLoop::try_new()?;
    let mut state = Liten::new(&mut event_loop, Display::new()?);
    state.greeter = greeter;

    // Whatever was being tried when the last session ended did not work out.
    liten_draw::displays::undo();
    // Nested when there is a desktop to nest in, otherwise take over the screen.
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let nested = nested.unwrap_or_else(|| set("WAYLAND_DISPLAY") || set("DISPLAY"));
    if nested {
        winit::init_winit(&mut event_loop, &mut state)?;
    } else {
        udev::init(&mut event_loop, &mut state)?;
    }
    liten_draw::live::on_display(&state.socket_name);
    // Left behind by a session that crashed.
    liten_draw::live::clear();
    state.reload_settings(true);
    if greeter {
        state.start_greeter();
    } else {
        state.start_xwayland();
        state.start_timer();
    }
    event_loop.handle().insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, state| {
        state.reload_settings(false);
        state.check_displays();
        state.check_idle();
        state.tend_wallpapers();
        TimeoutAction::ToDuration(Duration::from_secs(1))
    })?;
    if let Err(err) = state.watch_settings() {
        tracing::info!(%err, "changed settings take a second to arrive");
    }
    tracing::info!(socket = ?state.socket_name, nested, "Liten is up");

    let shell = liten_draw::config::sibling("liten-shell");
    if shell.exists() && !greeter {
        state.start_shell(shell);
    }
    state.begin_session();
    for command in commands {
        state.run_action(keys::Action::Spawn(command));
    }

    event_loop.run(None, &mut state, Liten::pump)?;
    state.end_session();
    liten_draw::live::clear();
    if state.lock.gave_up {
        return Err("the login screen does not start".into());
    }
    Ok(())
}
