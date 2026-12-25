//! Finds connected tokens in the background.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use dsc_signer::token::client::TokenClient;

use crate::state::{Message, Send};

const INTERVAL: Duration = Duration::from_secs(2);

/// Gives one request at a time to each driver, so a search never disturbs a signature.
pub struct TokenAccess {
    pub client: TokenClient,
    locks: Vec<(PathBuf, Mutex<()>)>,
}

impl TokenAccess {
    pub fn new(client: TokenClient) -> Self {
        let locks = client
            .drivers()
            .iter()
            .map(|driver| (driver.clone(), Mutex::new(())))
            .collect();
        Self { client, locks }
    }

    pub fn lock(&self, driver: &Path) -> Option<MutexGuard<'_, ()>> {
        let (_, lock) = self.locks.iter().find(|(path, _)| path == driver)?;
        Some(lock.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Asks each driver on its own thread, because a slow driver must not delay a fast one.
pub fn watch(access: &Arc<TokenAccess>, send: Send) {
    for driver in access.client.drivers().to_vec() {
        let access = access.clone();
        let send = send.clone();
        thread::spawn(move || {
            loop {
                let tokens = {
                    let _guard = access.lock(&driver);
                    access.client.list(&driver)
                };
                send(Message::Tokens {
                    driver: driver.clone(),
                    tokens,
                });
                thread::sleep(INTERVAL);
            }
        });
    }
}
