//! Paths that belong to one computer (the spec's "Paths that belong to one machine"). A connection's database file,
//! CA file, client certificate and SSH key are on this PC at a place of its own: a connection that came from the
//! Mac or the synced list brings its paths only as a starting value. A path changed here is kept in `paths.json`
//! next to `tools.json`, never in `connections.json`, so it never syncs back and never changes `modified`, the way
//! the Mac already keeps `localToolPath`.

use serde::{Deserialize, Serialize};

use crate::connection::ConnectionConfig;

/// One of the four paths a connection can point at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathField {
    /// SQLite and DuckDB: the database file. BigQuery and Snowflake: the key file.
    FilePath,
    CaFile,
    ClientCertFile,
    SshKeyPath,
}

impl PathField {
    pub const ALL: [PathField; 4] = [Self::FilePath, Self::CaFile, Self::ClientCertFile, Self::SshKeyPath];
}

/// This computer's own values. A field is only set when it differs from the connection's shared value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MachinePaths {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_cert_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_key_path: Option<String>,
}

impl MachinePaths {
    pub fn get(&self, field: PathField) -> Option<&String> {
        match field {
            PathField::FilePath => self.file_path.as_ref(),
            PathField::CaFile => self.ca_file.as_ref(),
            PathField::ClientCertFile => self.client_cert_file.as_ref(),
            PathField::SshKeyPath => self.ssh_key_path.as_ref(),
        }
    }

    pub fn get_mut(&mut self, field: PathField) -> &mut Option<String> {
        match field {
            PathField::FilePath => &mut self.file_path,
            PathField::CaFile => &mut self.ca_file,
            PathField::ClientCertFile => &mut self.client_cert_file,
            PathField::SshKeyPath => &mut self.ssh_key_path,
        }
    }

    pub fn is_empty(&self) -> bool {
        PathField::ALL.iter().all(|f| self.get(*f).is_none())
    }
}

impl ConnectionConfig {
    /// The shared value: what the connections file, the synced list and an export hold.
    pub fn shared_path(&self, field: PathField) -> &str {
        match field {
            PathField::FilePath => &self.file_path,
            PathField::CaFile => &self.ca_file,
            PathField::ClientCertFile => &self.client_cert_file,
            PathField::SshKeyPath => &self.ssh_key_path,
        }
    }

    /// The path on this computer: what connecting, the secret binding and the editor use.
    pub fn path(&self, field: PathField) -> &str {
        self.machine_paths.get(field).map(String::as_str).unwrap_or_else(|| self.shared_path(field))
    }

    /// Sets the path on this computer only. The connection's JSON doesn't change, so neither does `modified`.
    pub fn set_path(&mut self, field: PathField, value: String) {
        let own = if value == self.shared_path(field) { None } else { Some(value) };
        *self.machine_paths.get_mut(field) = own;
    }

    pub fn machine_paths(&self) -> &MachinePaths {
        &self.machine_paths
    }

    /// Takes this computer's paths from `paths.json` or from another copy of the connection, keeping only the ones
    /// that differ from the shared values.
    pub fn set_machine_paths(&mut self, paths: MachinePaths) {
        for field in PathField::ALL {
            let value = paths.get(field).cloned().unwrap_or_else(|| self.shared_path(field).to_string());
            self.set_path(field, value);
        }
    }

    /// This computer's four paths, every one filled in: what a newer copy from elsewhere must not change.
    pub fn pinned_paths(&self) -> MachinePaths {
        let mut paths = MachinePaths::default();
        for field in PathField::ALL {
            *paths.get_mut(field) = Some(self.path(field).to_string());
        }
        paths
    }
}
