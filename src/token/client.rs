//! Starts worker processes and combines their answers.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use wait_timeout::ChildExt;
use zeroize::Zeroizing;

use super::types::{Request, Response, SignRequest, Token, TokenError};

const LIST_TIMEOUT: Duration = Duration::from_secs(15);
/// Signing is slow on some tokens, and a kill during a login is not safe to repeat.
const SIGN_TIMEOUT: Duration = Duration::from_secs(60);

pub struct TokenClient {
    worker_exe: PathBuf,
    drivers: Vec<PathBuf>,
    list_timeout: Duration,
}

#[derive(Debug, Default)]
pub struct Scan {
    pub tokens: Vec<Token>,
    /// Drivers that gave an error. Many drivers do this when no token is connected.
    pub failures: Vec<(PathBuf, TokenError)>,
}

impl TokenClient {
    /// `worker_exe` is the executable that accepts the hidden `worker` command.
    pub fn new(worker_exe: PathBuf, drivers: Vec<PathBuf>) -> Self {
        Self {
            worker_exe,
            drivers,
            list_timeout: LIST_TIMEOUT,
        }
    }

    /// Asks all drivers at the same time for their connected tokens.
    pub fn scan(&self) -> Scan {
        let answers: Vec<_> = thread::scope(|scope| {
            let jobs: Vec<_> = self
                .drivers
                .iter()
                .map(|driver| scope.spawn(move || (driver, self.list(driver))))
                .collect();
            jobs.into_iter()
                .map(|job| job.join().expect("token scan thread panicked"))
                .collect()
        });

        let mut scan = Scan::default();
        for (driver, answer) in answers {
            match answer {
                Ok(tokens) => {
                    for token in tokens {
                        if !scan.tokens.iter().any(|known| is_same_token(known, &token)) {
                            scan.tokens.push(token);
                        }
                    }
                }
                Err(error) => scan.failures.push((driver.clone(), error)),
            }
        }
        scan
    }

    pub fn drivers(&self) -> &[PathBuf] {
        &self.drivers
    }

    /// Asks one driver for its connected tokens.
    pub fn list(&self, driver: &Path) -> Result<Vec<Token>, TokenError> {
        match self.call(driver, &Request::List, self.list_timeout)? {
            Response::Tokens(mut tokens) => {
                for token in &mut tokens {
                    token.driver = driver.to_path_buf();
                    // A driver can give them in a different sequence each time. The same token
                    // must always look the same.
                    token
                        .certificates
                        .sort_by(|a, b| (&a.der, &a.key_id).cmp(&(&b.der, &b.key_id)));
                }
                Ok(tokens)
            }
            Response::Error(error) => Err(error),
            Response::Signature(_) => Err(TokenError::Driver("unexpected answer".into())),
        }
    }

    /// Signs one digest. This function never tries a PIN more than one time.
    pub fn sign(&self, driver: &Path, request: SignRequest) -> Result<Vec<u8>, TokenError> {
        match self.call(driver, &Request::Sign(request), SIGN_TIMEOUT)? {
            Response::Signature(signature) => Ok(signature),
            Response::Error(error) => Err(error),
            Response::Tokens(_) => Err(TokenError::Driver("unexpected answer".into())),
        }
    }

    fn call(
        &self,
        driver: &Path,
        request: &Request,
        timeout: Duration,
    ) -> Result<Response, TokenError> {
        let fail = |what: &str, error: &dyn std::fmt::Display| {
            TokenError::Driver(format!("{what}: {error}"))
        };
        let input = Zeroizing::new(
            serde_json::to_vec(request).map_err(|e| fail("cannot encode request", &e))?,
        );
        let mut child = Command::new(&self.worker_exe)
            .arg("worker")
            .arg(driver)
            .arg(std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| fail("cannot start worker", &e))?;

        // Read on a second thread, so a large answer cannot block the worker.
        let mut stdout = child.stdout.take().expect("stdout is piped");
        let reader = thread::spawn(move || {
            let mut output = Vec::new();
            stdout.read_to_end(&mut output).map(|_| output)
        });
        // A failed write means that the worker stopped. The empty answer reports it.
        let _ = child
            .stdin
            .take()
            .expect("stdin is piped")
            .write_all(&input);

        let status = child
            .wait_timeout(timeout)
            .map_err(|e| fail("cannot wait for worker", &e))?;
        if status.is_none() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TokenError::Timeout);
        }
        let output = reader
            .join()
            .expect("worker reader thread panicked")
            .map_err(|e| fail("cannot read answer", &e))?;
        // Some vendor drivers print to stdout. The answer is always the last line.
        let line = output
            .split(|byte| *byte == b'\n')
            .rfind(|line| !line.is_empty())
            .ok_or_else(|| TokenError::Driver("the driver process stopped".into()))?;
        serde_json::from_slice(line).map_err(|e| fail("cannot read answer", &e))
    }
}

/// Adds the tokens that a different driver did not find before.
pub fn add_new_tokens(known: &mut Vec<Token>, tokens: Vec<Token>) {
    for token in tokens {
        if !known.iter().any(|other| is_same_token(other, &token)) {
            known.push(token);
        }
    }
}

fn is_same_token(a: &Token, b: &Token) -> bool {
    a.serial == b.serial && a.certificates == b.certificates
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn client(folder: &Path, script: &str) -> TokenClient {
        let worker = folder.join("worker.sh");
        std::fs::write(&worker, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&worker, PermissionsExt::from_mode(0o755)).unwrap();
        let mut client = TokenClient::new(worker, vec!["driver".into()]);
        client.list_timeout = Duration::from_secs(2);
        client
    }

    #[test]
    fn a_driver_that_hangs_is_stopped() {
        let folder = tempfile::tempdir().unwrap();
        let scan = client(folder.path(), "exec sleep 30").scan();
        assert_eq!(scan.failures[0].1, TokenError::Timeout);
    }

    #[test]
    fn a_driver_that_crashes_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let scan = client(folder.path(), "kill -SEGV $$").scan();
        assert!(matches!(scan.failures[0].1, TokenError::Driver(_)));
    }

    #[test]
    fn text_that_a_driver_prints_is_ignored() {
        let folder = tempfile::tempdir().unwrap();
        let scan = client(folder.path(), "echo vendor debug; echo '{\"tokens\":[]}'").scan();
        assert!(scan.failures.is_empty() && scan.tokens.is_empty());
    }

    #[test]
    fn two_drivers_can_list_the_certificates_of_one_token_in_a_different_sequence() {
        let folder = tempfile::tempdir().unwrap();
        // The worker gets the driver as its second argument.
        let script = r#"
            one='{"key_id":[1],"der":[1]}'
            two='{"key_id":[2],"der":[2]}'
            if [ "$2" = first ]; then list="$one,$two"; else list="$two,$one"; fi
            echo '{"tokens":[{"label":"","manufacturer":"","serial":"1","pin_state":"ok",'"\"certificates\":[$list]}]}"
        "#;
        let mut client = client(folder.path(), script);
        client.drivers = vec!["first".into(), "second".into()];
        let scan = client.scan();
        assert!(scan.failures.is_empty(), "{:?}", scan.failures);
        assert_eq!(scan.tokens.len(), 1);
    }
}
