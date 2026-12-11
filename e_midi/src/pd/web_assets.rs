//! Host-facing embedded browser files. No asset executable is required.

/// Shared engine, loader and worklet files rooted at the application's URL.
/// Songs and default instruments go directly from embedded Rust bytes to JS.
pub fn web_assets() -> impl Iterator<Item = (String, &'static [u8])> {
    pd_runtime::web_assets::FILES
        .iter()
        .filter(|(name, _)| !name.starts_with("patches/"))
        .map(|(name, bytes)| (format!("pd-runtime/{name}"), *bytes))
}

/// Write the embedded files below a host-owned static asset directory.
pub fn write_web_assets(destination: impl AsRef<std::path::Path>) -> std::io::Result<()> {
    for (name, bytes) in web_assets() {
        let path = destination.as_ref().join(name);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn browser_static_assets_contain_one_engine_and_no_songs() {
        let files = super::web_assets().collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            files.len(),
            pd_runtime::web_assets::FILES
                .iter()
                .filter(|(name, _)| !name.starts_with("patches/"))
                .count()
        );
        assert_eq!(
            files
                .keys()
                .filter(|name| name.ends_with("pd-engine.wasm"))
                .count(),
            1
        );
        assert!(files["pd-runtime/engine/pd-engine.wasm"].starts_with(b"\0asm"));
        assert!(files
            .keys()
            .all(|name| !name.contains("/songs/") && !name.starts_with("pd-songs/")));
        assert!(files.keys().all(|name| !name.ends_with(".pd")));
    }
}
