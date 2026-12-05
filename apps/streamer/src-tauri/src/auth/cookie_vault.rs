use std::{io::Write, ops::Deref, path::Path, sync::Arc};

use anyhow::Result;
use reqwest_cookie_store::CookieStoreMutex;
use tauri_plugin_log::log::{debug, info, warn};

pub type SharedCookieStore = Arc<CookieStoreMutex>;

#[derive(Clone, Default)]
pub struct CookieVault {
    cookie_store: SharedCookieStore,
}

impl Deref for CookieVault {
    type Target = SharedCookieStore;
    fn deref(&self) -> &Self::Target {
        &self.cookie_store
    }
}

impl CookieVault {
    pub fn from_filename(filename: &str) -> Result<Self> {
        debug!("cookie_vault: loading cookies from {filename}");
        let file = std::fs::File::open(filename).map(std::io::BufReader::new)?;
        let cookies = cookie_store::serde::json::load(file).map_err(|e| anyhow::anyhow!(e))?;
        debug!(
            "cookie_vault: loaded {} cookies from {filename}",
            cookies.iter_unexpired().count()
        );
        Ok(Self {
            cookie_store: Arc::new(CookieStoreMutex::new(cookies)),
        })
    }

    pub fn try_from_filename(filename: &str) -> Self {
        if !Path::new(filename).exists() {
            debug!("cookie_vault: no cookies file at {filename}; starting empty");
            return Self::default();
        }
        Self::from_filename(filename).unwrap_or_else(|e| {
            warn!("cookie_vault: could not load {filename}: {e}; starting with an empty vault");
            Self::default()
        })
    }

    pub fn save_into(&self, filename: &str) -> Result<()> {
        debug!("cookie_vault: saving cookies to {filename}");
        let mut writer = std::fs::File::create(filename).map(std::io::BufWriter::new)?;
        let store = self
            .cookie_store
            .lock()
            .map_err(|_| anyhow::anyhow!("Can't get the cookie store lock"))?;
        cookie_store::serde::json::save(&store, &mut writer).map_err(|e| anyhow::anyhow!(e))?;
        writer.flush()?;
        info!("cookie_vault: saved cookies to {filename}");
        Ok(())
    }

    pub fn clear_cookies(&self) -> Result<()> {
        debug!("cookie_vault: clearing in-memory cookies");
        let mut store = self
            .cookie_store
            .lock()
            .map_err(|_| anyhow::anyhow!("Can't get the cookie store lock"))?;
        store.clear();
        info!("cookie_vault: cookies cleared");
        Ok(())
    }
}
