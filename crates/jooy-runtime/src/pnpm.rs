//! Per-volume content-addressable `pnpm-store` locator (`M1-T01b` / `TS-XPLAT-06`).
//!
//! Prevents NTFS cross-drive hardlink degradation on Windows (e.g., `JOOY_HOME` on `C:`
//! while the user's app workspace lives on `D:\Projects`).

use std::path::{Component, Path, PathBuf, Prefix};

/// Extracts an uppercase Windows volume / UNC prefix identifier if present (e.g., `Some("C")` or `Some("\\\\SERVER\\SHARE")`).
pub fn volume_identifier(path: &Path) -> Option<String> {
    for comp in path.components() {
        if let Component::Prefix(prefix_comp) = comp {
            return match prefix_comp.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                    Some((letter as char).to_ascii_uppercase().to_string())
                }
                other => Some(format!("{other:?}").to_ascii_uppercase()),
            };
        }
    }
    None
}

/// Computes the optimal `pnpm-store` directory for `target_app_dir` so package hardlinks
/// always reside on the same filesystem volume (`P1-2` / `TS-XPLAT-06`).
pub fn resolve_pnpm_store_dir(jooy_home: &Path, target_app_dir: &Path) -> PathBuf {
    let default_store = jooy_home.join("pnpm-store").join("v10");

    match (
        volume_identifier(jooy_home),
        volume_identifier(target_app_dir),
    ) {
        (Some(home_vol), Some(app_vol)) if home_vol != app_vol => {
            // Different Windows volume (e.g. C: vs D:): place store on the target drive root
            // `<Drive>:\.jooy-pnpm-store\v10` so pnpm hardlinks work natively at full speed.
            if app_vol.len() == 1 {
                PathBuf::from(format!("{app_vol}:\\.jooy-pnpm-store\\v10"))
            } else {
                target_app_dir
                    .parent()
                    .unwrap_or(target_app_dir)
                    .join(".jooy-pnpm-store")
                    .join("v10")
            }
        }
        _ => default_store,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_xplat_06_same_volume_uses_jooy_home_pnpm_store() {
        let home = Path::new("/Users/dev/.jooy");
        let app = Path::new("/Users/dev/jooy-apps/shop");
        assert_eq!(
            resolve_pnpm_store_dir(home, app),
            PathBuf::from("/Users/dev/.jooy/pnpm-store/v10")
        );
    }

    #[cfg(windows)]
    #[test]
    fn ts_xplat_06_windows_cross_drive_allocates_same_volume_pnpm_store() {
        let home = Path::new(r"C:\Users\alice\.jooy");
        let app_c = Path::new(r"c:\Users\alice\jooy-apps\demo");
        let app_d = Path::new(r"D:\Workspaces\aurora-shop");

        assert_eq!(
            resolve_pnpm_store_dir(home, app_c),
            PathBuf::from(r"C:\Users\alice\.jooy\pnpm-store\v10")
        );
        assert_eq!(
            resolve_pnpm_store_dir(home, app_d),
            PathBuf::from(r"D:\.jooy-pnpm-store\v10")
        );
    }
}
