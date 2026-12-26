#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dsc_signer::token::client::TokenClient;
use dsc_signer::token::{drivers, worker};
use dsc_signer_app::state::{Message, State};
use dsc_signer_app::tokens::TokenAccess;
use dsc_signer_app::{tokens, view};
use rune::{App, AppSpec, ColorScheme, Titlebar};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    // The app starts itself again for each token request. See `dsc_signer::token::client`.
    if first.as_deref() == Some("worker".as_ref()) {
        let driver = args.next().ok_or("the worker needs a driver")?;
        let app = args.next().ok_or("the worker needs the app process")?;
        let app = app.to_string_lossy().parse()?;
        return Ok(worker::run(Path::new(&driver), app)?);
    }

    let client = TokenClient::new(std::env::current_exe()?, token_drivers());
    let access = Arc::new(TokenAccess::new(client));

    rune::set_app_id("in.dscsigner.app");
    let spec = AppSpec {
        min_size: Some((760.0, 520.0)),
        ..AppSpec::without_init("DSC Signer", (1180.0, 820.0), view::view)
    };
    let app = App::new(spec);
    let handle = app.handle();
    let send = Arc::new(move |message: Message| {
        handle.update(move |state: &mut State, tx| state.receive(message, tx));
    });
    let mut watch = Some((access.clone(), send.clone()));
    let mut state = State::new(access, send);
    if let Some(path) = first
        .map(PathBuf::from)
        .filter(|path| is_pdf(path) && path.is_file())
    {
        state.open(path);
    }
    app.init(move || state)
        .color_scheme(ColorScheme::System)
        .keymap(view::keymap())
        .titlebar(Titlebar::new(view::TOP_BAR_HEIGHT))
        // The token search starts one process for each driver, which delays the window.
        .on_ready(move |_| {
            if let Some((access, send)) = watch.take() {
                tokens::watch(&access, send);
            }
        })
        .on_open_files(|state, paths, _| {
            if let Some(path) = paths.iter().find(|path| is_pdf(path)) {
                state.open(path.clone());
            }
        })
        .run();
    Ok(())
}

fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

/// `DSC_SIGNER_DRIVERS` replaces the known drivers, for tests with simulated tokens.
fn token_drivers() -> Vec<PathBuf> {
    match std::env::var_os("DSC_SIGNER_DRIVERS") {
        Some(paths) => std::env::split_paths(&paths).collect(),
        None => drivers::installed(),
    }
}
