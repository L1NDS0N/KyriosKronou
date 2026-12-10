//! Onde ficam os dados.
//!
//! Mesma regra do Electron (bug real): dados compartilhados entre GUI e serviço
//! vão em `%ProgramData%\KyriosChronos`, nunca em `%APPDATA%` — o serviço roda
//! como LocalSystem e enxerga outro `%APPDATA%`.

use std::path::PathBuf;

pub const APP_DIR: &str = "KyriosChronos";

pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("KYRIOS_DATA_DIR") {
        return PathBuf::from(dir);
    }
    #[cfg(windows)]
    {
        let base = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into());
        PathBuf::from(base).join(APP_DIR)
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".local/share"));
        base.join(APP_DIR)
    }
}

pub fn database_file() -> PathBuf {
    data_dir().join("kyrios.db")
}
