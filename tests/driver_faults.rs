//! Faults of real vendor drivers, made with small C drivers.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use dsc_signer::token::client::TokenClient;

fn driver(folder: &Path, code: &str) -> PathBuf {
    let source = folder.join("driver.c");
    let driver = folder.join("driver.dylib");
    std::fs::write(&source, code).unwrap();
    let status = Command::new("cc")
        .args(["-dynamiclib", "-o"])
        .args([&driver, &source])
        .status()
        .unwrap();
    assert!(status.success());
    driver
}

/// `libcastle_v2.1.0.0.dylib` and `libcryptoida_pkcs11_f2.dylib` do this.
#[test]
fn a_driver_that_hangs_when_it_unloads_still_gives_its_answer() {
    let softhsm = Path::new(env!("CARGO_MANIFEST_DIR")).join(".dev/test-tokens/driver");
    let folder = tempfile::tempdir().unwrap();
    let config = folder.path().join("softhsm2.conf");
    let setting = format!("directories.tokendir = {}\n", folder.path().display());
    std::fs::write(&config, setting).unwrap();
    let code = format!(
        r#"
        #include <dlfcn.h>
        #include <stdlib.h>
        #include <unistd.h>
        unsigned long C_GetFunctionList(void *list) {{
            setenv("SOFTHSM2_CONF", "{}", 1);
            void *real = dlopen("{}", RTLD_NOW);
            unsigned long (*get)(void *) = dlsym(real, "C_GetFunctionList");
            return get(list);
        }}
        __attribute__((destructor)) static void unload(void) {{ for (;;) pause(); }}
        "#,
        config.display(),
        softhsm.display()
    );
    let driver = driver(folder.path(), &code);
    let client = TokenClient::new(
        env!("CARGO_BIN_EXE_dsc-signer").into(),
        vec![driver.clone()],
    );
    let start = Instant::now();
    client.list(&driver).unwrap();
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_driver_that_hangs_stops_when_the_app_closes() {
    close_app("\"$0\" worker \"$1\" $$ <\"$2\" & sleep 1");
}

#[test]
fn a_driver_that_starts_after_the_app_closes_stops() {
    close_app("(sleep 1; exec \"$0\" worker \"$1\" $$ <\"$2\") &");
}

/// The shell is the app. `script` starts the worker with a driver that hangs, then the app closes.
fn close_app(script: &str) {
    let folder = tempfile::tempdir().unwrap();
    let code = "#include <unistd.h>
        unsigned long C_GetFunctionList(void *list) { for (;;) pause(); }";
    let driver = driver(folder.path(), code);
    let request = folder.path().join("request.json");
    std::fs::write(&request, r#"{"op":"list"}"#).unwrap();
    let app = Command::new("sh")
        .args(["-c", script, env!("CARGO_BIN_EXE_dsc-signer")])
        .args([&driver, &request])
        // A worker that stays open must not keep the output of the test open.
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(app.success());
    let find = |tool: &str| {
        let search = Command::new(tool).arg("-f").arg(&driver).output().unwrap();
        search.status.success()
    };
    assert!(find("pgrep"), "the worker did not start");
    let start = Instant::now();
    while find("pgrep") {
        if start.elapsed() > Duration::from_secs(10) {
            find("pkill");
            panic!("the worker is still open");
        }
        sleep(Duration::from_millis(100));
    }
}
