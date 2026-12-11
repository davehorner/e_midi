//! Embedded e_midi songs; not part of the core editor.
pub use pd_runtime::catalog::{Asset, Song};
pub const EDITOR_EXAMPLES: &str = include_str!("../../pd/editor/examples.json");
pub const EDITOR_MANIFEST: &str = include_str!("../../pd/editor/manifest.json");
pub const EDITOR_ASSETS: &[u8] = include_bytes!("../../pd/editor/assets.bin");
pub const ASSET_HASH: &str = "1df2ad19e0a9ca5a648840bdd4e5291a7450e58db2daa2159717c582977b9bc1";
pub static SONGS: &[Song] = &[
    Song {
        id: "fuego-salsa",
        title: "Fuego en la esquina",
        patch: "fuego-salsa.pd",
        timeline: include_bytes!("../../puredata/fuego-salsa-timeline.mid"),
        duration_seconds: 65.011,
    },
    Song {
        id: "brisa-bachata",
        title: "Brisa de medianoche",
        patch: "brisa-bachata.pd",
        timeline: include_bytes!("../../puredata/brisa-bachata-timeline.mid"),
        duration_seconds: 62.491,
    },
    Song {
        id: "entertainer-stage-rock",
        title: "The Entertainer II",
        patch: "entertainer-stage-rock.pd",
        timeline: include_bytes!("../../puredata/entertainer-stage-rock-timeline.mid"),
        duration_seconds: 127.658,
    },
    Song {
        id: "maple-stage-rock",
        title: "Maple Leaf Rag II",
        patch: "maple-stage-rock.pd",
        timeline: include_bytes!("../../puredata/maple-stage-rock-timeline.mid"),
        duration_seconds: 111.969,
    },
    Song {
        id: "winners-stage-rock",
        title: "The Easy Winners II",
        patch: "winners-stage-rock.pd",
        timeline: include_bytes!("../../puredata/winners-stage-rock-timeline.mid"),
        duration_seconds: 131.271,
    },
];
pub static ASSETS: &[Asset] = &[
    Asset {
        name: "arrangements.json",
        bytes: include_bytes!("../../puredata/arrangements.json"),
    },
    Asset {
        name: "bachata-percussion.pd",
        bytes: include_bytes!("../../puredata/bachata-percussion.pd"),
    },
    Asset {
        name: "bachata-requinto.pd",
        bytes: include_bytes!("../../puredata/bachata-requinto.pd"),
    },
    Asset {
        name: "bachata-segunda.pd",
        bytes: include_bytes!("../../puredata/bachata-segunda.pd"),
    },
    Asset {
        name: "bachata.json",
        bytes: include_bytes!("../../puredata/bachata.json"),
    },
    Asset {
        name: "brisa-bachata-score.txt",
        bytes: include_bytes!("../../puredata/brisa-bachata-score.txt"),
    },
    Asset {
        name: "brisa-bachata-timeline.mid",
        bytes: include_bytes!("../../puredata/brisa-bachata-timeline.mid"),
    },
    Asset {
        name: "brisa-bachata.pd",
        bytes: include_bytes!("../../puredata/brisa-bachata.pd"),
    },
    Asset {
        name: "clocked-tone.pd",
        bytes: include_bytes!("../../puredata/clocked-tone.pd"),
    },
    Asset {
        name: "entertainer-stage-rock-timeline.mid",
        bytes: include_bytes!("../../puredata/entertainer-stage-rock-timeline.mid"),
    },
    Asset {
        name: "entertainer-stage-rock.pd",
        bytes: include_bytes!("../../puredata/entertainer-stage-rock.pd"),
    },
    Asset {
        name: "entertainer-stage-score.txt",
        bytes: include_bytes!("../../puredata/entertainer-stage-score.txt"),
    },
    Asset {
        name: "fuego-salsa-score.txt",
        bytes: include_bytes!("../../puredata/fuego-salsa-score.txt"),
    },
    Asset {
        name: "fuego-salsa-timeline.mid",
        bytes: include_bytes!("../../puredata/fuego-salsa-timeline.mid"),
    },
    Asset {
        name: "fuego-salsa.pd",
        bytes: include_bytes!("../../puredata/fuego-salsa.pd"),
    },
    Asset {
        name: "manifest.json",
        bytes: include_bytes!("../../puredata/manifest.json"),
    },
    Asset {
        name: "maple-stage-rock-timeline.mid",
        bytes: include_bytes!("../../puredata/maple-stage-rock-timeline.mid"),
    },
    Asset {
        name: "maple-stage-rock.pd",
        bytes: include_bytes!("../../puredata/maple-stage-rock.pd"),
    },
    Asset {
        name: "maple-stage-score.txt",
        bytes: include_bytes!("../../puredata/maple-stage-score.txt"),
    },
    Asset {
        name: "README.md",
        bytes: include_bytes!("../../puredata/README.md"),
    },
    Asset {
        name: "rock-bass.pd",
        bytes: include_bytes!("../../puredata/rock-bass.pd"),
    },
    Asset {
        name: "rock-drums.pd",
        bytes: include_bytes!("../../puredata/rock-drums.pd"),
    },
    Asset {
        name: "rock-lead.pd",
        bytes: include_bytes!("../../puredata/rock-lead.pd"),
    },
    Asset {
        name: "rock-rhythm.pd",
        bytes: include_bytes!("../../puredata/rock-rhythm.pd"),
    },
    Asset {
        name: "salsa-bass.pd",
        bytes: include_bytes!("../../puredata/salsa-bass.pd"),
    },
    Asset {
        name: "salsa-brass.pd",
        bytes: include_bytes!("../../puredata/salsa-brass.pd"),
    },
    Asset {
        name: "salsa-percussion.pd",
        bytes: include_bytes!("../../puredata/salsa-percussion.pd"),
    },
    Asset {
        name: "salsa-piano.pd",
        bytes: include_bytes!("../../puredata/salsa-piano.pd"),
    },
    Asset {
        name: "salsa.json",
        bytes: include_bytes!("../../puredata/salsa.json"),
    },
    Asset {
        name: "sources/0-song-entertainer.mid",
        bytes: include_bytes!("../../puredata/sources/0-song-entertainer.mid"),
    },
    Asset {
        name: "sources/1-song-maple.mid",
        bytes: include_bytes!("../../puredata/sources/1-song-maple.mid"),
    },
    Asset {
        name: "sources/2-song-winners.mid",
        bytes: include_bytes!("../../puredata/sources/2-song-winners.mid"),
    },
    Asset {
        name: "sources/SOURCE_LICENSE.txt",
        bytes: include_bytes!("../../puredata/sources/SOURCE_LICENSE.txt"),
    },
    Asset {
        name: "sync-test/clocked-tone.pd",
        bytes: include_bytes!("../../puredata/sync-test/clocked-tone.pd"),
    },
    Asset {
        name: "sync-test/gain.wav",
        bytes: include_bytes!("../../puredata/sync-test/gain.wav"),
    },
    Asset {
        name: "sync-test/voice.pd",
        bytes: include_bytes!("../../puredata/sync-test/voice.pd"),
    },
    Asset {
        name: "winners-stage-rock-timeline.mid",
        bytes: include_bytes!("../../puredata/winners-stage-rock-timeline.mid"),
    },
    Asset {
        name: "winners-stage-rock.pd",
        bytes: include_bytes!("../../puredata/winners-stage-rock.pd"),
    },
    Asset {
        name: "winners-stage-score.txt",
        bytes: include_bytes!("../../puredata/winners-stage-score.txt"),
    },
];
