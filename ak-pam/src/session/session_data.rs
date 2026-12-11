use std::{
    fs::{File, OpenOptions, remove_file},
    io::Write as _,
    os::unix::fs::OpenOptionsExt as _,
};

use eyre::{Context as _, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct SessionData {
    pub username: String,
    pub local_socket: String,
}

impl SessionData {
    pub(crate) fn read(id: &str) -> Result<Self> {
        let path = Self::session_file(id);
        let file = File::open(path)?;

        let sd: Self = serde_json::from_reader(file)?;
        Ok(sd)
    }

    pub(crate) fn delete(id: &str) -> Result<()> {
        let path = Self::session_file(id);
        remove_file(path)?;
        Ok(())
    }

    pub(crate) fn write(&self, id: &str) -> Result<()> {
        let json_data = serde_json::to_string(self).context("failed to json encode")?;
        let path = Self::session_file(id);
        // create_new(true) sets O_EXCL, preventing symlink attacks on the predictable path.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(&path)
            .context("failed to create file")?;

        file.write_all(json_data.as_bytes())
            .context("failed to write session data")?;
        Ok(())
    }

    pub(crate) fn session_file(id: &str) -> String {
        format!("/tmp/.aksm-{id}")
    }
}
