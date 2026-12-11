//! Optional embedded Pd song catalog and automatic playback routing.
mod songs;
#[cfg(feature = "pd-web-assets")]
mod web_assets;
pub use pd_runtime::catalog::Catalog;
pub use songs::{
    Asset, Song, ASSETS, ASSET_HASH, EDITOR_ASSETS, EDITOR_EXAMPLES, EDITOR_MANIFEST, SONGS,
};
#[cfg(feature = "pd-web-assets")]
pub use web_assets::{web_assets, write_web_assets};
pub fn catalog() -> &'static Catalog {
    static EMBEDDED: Catalog = Catalog {
        songs: SONGS,
        assets: ASSETS,
        asset_hash: ASSET_HASH,
    };
    &EMBEDDED
}
pub const MIDI_SONGS: usize = crate::portable::SONGS.len();
/// Stable identities for additional .pd entry files embedded under puredata/.
pub const FILE_INDEX_BASE: usize = 1024;
pub fn file_index(filename: &str) -> Option<usize> {
    if let Some(i) = SONGS
        .iter()
        .position(|song| song.patch.eq_ignore_ascii_case(filename))
    {
        return Some(MIDI_SONGS + i);
    }
    ASSETS
        .iter()
        .position(|asset| {
            asset.name.eq_ignore_ascii_case(filename)
                && asset.name.to_ascii_lowercase().ends_with(".pd")
        })
        .map(|i| FILE_INDEX_BASE + i)
}
pub fn assigned_file(index: usize) -> Option<crate::portable::AssignedSong> {
    let asset = ASSETS.get(index.checked_sub(FILE_INDEX_BASE)?)?;
    if !asset.name.to_ascii_lowercase().ends_with(".pd") {
        return None;
    }
    crate::portable::AssignedSong::new(asset.name, asset.bytes).ok()
}
pub fn embedded_assignment_index(song: &crate::portable::AssignedSong) -> Option<usize> {
    if song.assets.iter().any(|(name, bytes)| {
        !ASSETS
            .iter()
            .any(|asset| asset.name == name && asset.bytes == bytes)
    }) {
        return None;
    }
    if let Some(index) = crate::portable::embedded_songs().iter().position(|entry| {
        entry.filename.eq_ignore_ascii_case(&song.filename) && entry.source_bytes() == song.bytes
    }) {
        return Some(index);
    }
    ASSETS
        .iter()
        .position(|asset| {
            asset.name.eq_ignore_ascii_case(&song.filename)
                && asset.bytes == song.bytes
                && asset.name.to_ascii_lowercase().ends_with(".pd")
        })
        .map(|i| FILE_INDEX_BASE + i)
}
pub fn song(index: usize) -> Option<&'static Song> {
    let entry = crate::portable::embedded_songs().get(index)?;
    if entry.format() != crate::portable::SongFormat::PureData {
        return None;
    }
    SONGS.iter().find(|song| song.patch == entry.filename)
}
#[cfg(not(target_family = "wasm"))]
pub(crate) fn assigned_engine(
    song: &crate::portable::AssignedSong,
    rate: u32,
) -> Result<Option<pd_runtime::native::Engine>, String> {
    if song.format().map_err(|e| e.to_string())? != crate::portable::SongFormat::PureData {
        return Ok(None);
    }
    let mut engine = if let Some(path) = STORAGE.get() {
        pd_runtime::native::Engine::new_in(rate, path)?
    } else {
        pd_runtime::native::Engine::new(rate)?
    };
    if let Some(path) = &song.path {
        engine.open_patch(path)?;
    } else {
        let patch = song.filename.as_str();
        let mut files = vec![(patch, song.bytes.as_slice())];
        if embedded_assignment_index(song).is_some() {
            files.extend(ASSETS.iter().map(|asset| (asset.name, asset.bytes)));
        }
        files.extend(
            song.assets
                .iter()
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice())),
        );
        engine.load_assets(patch, &files)?;
    }
    Ok(Some(engine))
}
#[cfg(not(target_family = "wasm"))]
static STORAGE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
/// Set app-private writable storage before creating any Pd players on Android.
#[cfg(not(target_family = "wasm"))]
pub fn set_storage_directory(path: std::path::PathBuf) -> Result<(), std::path::PathBuf> {
    STORAGE.set(path)
}
#[cfg(not(target_family = "wasm"))]
pub(crate) fn engine(
    index: usize,
    rate: u32,
) -> Result<Option<pd_runtime::native::Engine>, String> {
    let Some(song) = song(index) else {
        return Ok(None);
    };
    let mut engine = if let Some(path) = STORAGE.get() {
        pd_runtime::native::Engine::new_in(rate, path)?
    } else {
        pd_runtime::native::Engine::new(rate)?
    };
    let assets = catalog()
        .assets
        .iter()
        .map(|a| (a.name, a.bytes))
        .collect::<Vec<_>>();
    engine.load_assets(song.patch, &assets)?;
    Ok(Some(engine))
}
