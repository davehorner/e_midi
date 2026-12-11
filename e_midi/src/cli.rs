use clap::{Parser, Subcommand};
use std::error::Error;

use crate::MidiPlayer;
// use reqwest::blocking as reqwest_blocking;

#[derive(Parser)]
#[command(name = env!("CARGO_PKG_NAME"))]
#[command(about = env!("CARGO_PKG_DESCRIPTION"))]
#[command(version = env!("CARGO_PKG_VERSION"))]
#[command(author = env!("CARGO_PKG_AUTHORS"))]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Loop the entire playlist continuously
    #[arg(long)]
    pub loop_playlist: bool,

    /// Loop individual songs
    #[arg(long)]
    pub loop_individual_songs: bool,
    /// Delay between songs in seconds
    #[arg(long, default_value = "0")]
    pub delay_between_songs: u32,

    /// Scan segment duration in seconds
    #[arg(long, default_value = "30")]
    pub scan_duration: u32,

    /// Start scan segments at random positions
    #[arg(long)]
    pub scan_random_start: bool,

    /// Use TUI mode with split panels (menu + playback info)
    #[arg(short = 't', long)]
    pub tui: bool,

    /// Add MIDI files to the dynamic playlist
    #[arg(long = "add-song")]
    pub add_songs: Vec<std::path::PathBuf>,

    /// Scan directories and add all MIDI files to the dynamic playlist
    #[arg(long = "scan-directory")]
    pub scan_directories: Vec<std::path::PathBuf>,

    /// Enable IPC event publishing for playback
    #[arg(long)]
    pub ipc: bool,

    /// Stop PCM/Pd playback after this many seconds
    #[arg(long, global = true, value_parser = positive_seconds)]
    pub duration: Option<f64>,

    /// Print JSON stereo output meters while PCM/Pd playback runs
    #[arg(long, global = true)]
    pub meters: bool,

    /// PCM/Pd output volume (0-100)
    #[arg(long, global = true, default_value = "40", value_parser = clap::value_parser!(u8).range(0..=100))]
    pub volume: u8,

    /// Mute PCM/Pd output without stopping its clock
    #[arg(long, global = true)]
    pub muted: bool,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Assign and play a .mid/.midi/.pd file with its relative companion files
    PlayFile { path: std::path::PathBuf },
    /// List all available songs
    List,

    /// Play a specific song
    Play {
        /// Song index to play
        song_index: usize,

        /// Track numbers to play (comma-separated, 0 for all tracks)
        #[arg(long, value_delimiter = ',')]
        tracks: Option<Vec<usize>>,

        /// Tempo in BPM
        #[arg(long)]
        tempo: Option<u32>,
    },

    /// Play all songs in sequence
    PlayAll,

    /// Play songs in random order
    PlayRandom,
    /// Scan mode - play portions of songs
    Scan {
        /// Scan mode: 1=sequential, 2=random positions, 3=progressive
        #[arg(long, default_value = "1")]
        mode: u32,

        /// Duration of each scan segment in seconds
        #[arg(long)]
        duration: Option<u32>,
    },
    /// List only dynamically loaded songs
    ListDynamic,

    /// Clear all dynamically loaded songs
    ClearDynamic,

    /// Run in interactive mode (default)
    Interactive,
}

pub fn run_cli() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse();

    #[cfg(feature = "audio")]
    if run_audio_cli(&cli)? {
        return Ok(());
    }
    if matches!(cli.command, Some(Commands::PlayFile { .. }))
        || cli.duration.is_some()
        || cli.meters
        || cli.muted
        || cli.volume != 40
    {
        return Err("PCM/Pd playback requires --features audio,pd (or pd-cli); track/tempo, IPC and dynamic-playlist modes use the legacy MIDI CLI".into());
    }

    let mut player = MidiPlayer::new()?; // Apply CLI configuration
    {
        let config = player.get_config_mut();
        config.loop_playlist = cli.loop_playlist;
        config.loop_individual_songs = cli.loop_individual_songs;
        config.delay_between_songs_ms = cli.delay_between_songs * 1000;
        config.scan_segment_duration_ms = cli.scan_duration * 1000;
        config.scan_random_start = cli.scan_random_start;
    }
    player.init_ipc_publisher()?; // Initialize IPC publisher
                                  // Process global options to add songs/directories to dynamic playlist
    for path in &cli.add_songs {
        let path_str = path.to_string_lossy();
        // if path_str.starts_with("http://") || path_str.starts_with("https://") {
        //     // Download file from URL
        //     match reqwest_blocking::get(path_str.as_ref()) {
        //         Ok(mut resp) => {
        //             if resp.status().is_success() {
        //                 let mut buf = Vec::new();
        //                 if let Err(e) = resp.read_to_end(&mut buf) {
        //                     eprintln!("❌ Failed to read from {}: {}", path_str, e);
        //                     continue;
        //                 }
        //                 // Guess file type from URL
        //                 if path_str.ends_with(".mid") || path_str.ends_with(".midi") {
        //                     if let Err(e) = player.add_song_from_midi_data(&buf, Some(&path_str)) {
        //                         eprintln!("❌ Failed to add MIDI from {}: {}", path_str, e);
        //                     }
        //                 } else if path_str.ends_with(".xml") || path_str.ends_with(".musicxml") {
        //                     if let Err(e) = player.add_song_from_musicxml_data(&buf, Some(&path_str)) {
        //                         eprintln!("❌ Failed to add MusicXML from {}: {}", path_str, e);
        //                     }
        //                 } else {
        //                     eprintln!("❌ Unknown file type for URL: {}", path_str);
        //                 }
        //             } else {
        //                 eprintln!("❌ Failed to download {}: HTTP {}", path_str, resp.status());
        //             }
        //         }
        //         Err(e) => {
        //             eprintln!("❌ Failed to download {}: {}", path_str, e);
        //         }
        //     }
        // } else

        if path_str.ends_with(".mid") || path_str.ends_with(".midi") {
            if let Err(e) = player.add_song_from_file(path) {
                eprintln!("❌ Failed to add {}: {}", path.display(), e);
            }
        // } else if path_str.ends_with(".xml") || path_str.ends_with(".musicxml") {
        //     if let Err(e) = player.add_song_from_musicxml_file(path) {
        //         eprintln!("❌ Failed to add {}: {}", path.display(), e);
        //     }
        } else {
            eprintln!("❌ Unknown file type: {}", path.display());
        }
    }

    // for path in &cli.scan_directories {
    //     match player.scan_directory_with_musicxml(path) {
    //         Ok(count) => println!("✅ Added {} songs from {}", count, path.display()),
    //         Err(e) => eprintln!("❌ Failed to scan {}: {}", path.display(), e),
    //     }
    // }
    for path in &cli.scan_directories {
        match player.scan_directory(path) {
            Ok(count) => println!("✅ Added {} songs from {}", count, path.display()),
            Err(e) => eprintln!("❌ Failed to scan {}: {}", path.display(), e),
        }
    }

    match cli.command {
        Some(Commands::PlayFile { .. }) => {
            unreachable!("File playback is handled before opening a MIDI device")
        }
        Some(Commands::List) => {
            player.list_songs();
        }

        Some(Commands::Play {
            song_index,
            tracks,
            tempo,
        }) => {
            if song_index >= player.get_songs().len() {
                eprintln!(
                    "❌ Invalid song index {}. Use 'list' command to see available songs.",
                    song_index
                );
                std::process::exit(1);
            }

            let loop_individual = player.get_config().loop_individual_songs;
            let result: Result<(), Box<dyn Error>> = if loop_individual {
                // For looping, we need to handle it differently
                loop {
                    if cli.ipc {
                        player.play_song_with_ipc(song_index)?;
                    } else {
                        let continue_playing =
                            player.play_song(song_index, tracks.clone(), tempo)?;
                        if !continue_playing {
                            break;
                        }
                    }
                }
                Ok(())
            } else {
                if cli.ipc {
                    player.play_song_with_ipc(song_index)?;
                } else {
                    player.play_song(song_index, tracks, tempo)?;
                }
                Ok(())
            };

            result?;
        }

        Some(Commands::PlayAll) => {
            if cli.ipc {
                // Play all songs with IPC event publishing
                for i in 0..player.get_total_song_count() {
                    player.play_song_with_ipc(i)?;
                }
            } else {
                player.play_all_songs()?;
            }
        }

        Some(Commands::PlayRandom) => {
            player.play_random_song()?;
        }
        Some(Commands::Scan { mode, duration }) => {
            let scan_duration = duration.unwrap_or(cli.scan_duration);
            player.scan_mode_non_interactive(scan_duration, mode)?;
        }
        Some(Commands::ListDynamic) => {
            player.list_dynamic_songs();
        }

        Some(Commands::ClearDynamic) => {
            player.clear_dynamic_songs();
        }
        Some(Commands::Interactive) | None => {
            // Choose between TUI and CLI mode
            if cli.tui {
                player.run_tui_mode()?;
            } else {
                player.run_interactive()?;
            }
        }
    }

    Ok(())
}

fn positive_seconds(value: &str) -> Result<f64, String> {
    let seconds = value
        .parse::<f64>()
        .map_err(|_| "Duration must be a number".to_string())?;
    if seconds.is_finite() && seconds > 0. {
        Ok(seconds)
    } else {
        Err("Duration must be finite and greater than zero".into())
    }
}

#[cfg(feature = "audio")]
fn run_audio_cli(cli: &Cli) -> Result<bool, Box<dyn Error>> {
    use crate::portable::{embedded_songs, AssignedSong, SongFormat};
    use std::time::{Duration, Instant};
    // Leave the existing MIDI-device TUI, track/tempo and IPC modes intact.
    if cli.tui || cli.ipc || !cli.add_songs.is_empty() || !cli.scan_directories.is_empty() {
        return Ok(false);
    }
    let songs = embedded_songs();
    let mut assigned = vec![];
    match &cli.command {
        Some(Commands::List) => {
            for (index, song) in songs.iter().enumerate() {
                println!(
                    "{index}: {} [{}] {}",
                    song.title,
                    if song.format() == SongFormat::PureData {
                        "Pd"
                    } else {
                        "MIDI"
                    },
                    song.filename
                );
            }
            return Ok(true);
        }
        Some(Commands::PlayFile { path }) => assigned.push(AssignedSong::from_file(path)?),
        Some(Commands::Play {
            song_index,
            tracks,
            tempo,
        }) => {
            let song = songs
                .get(*song_index)
                .ok_or("Invalid song index; use list to see the embedded catalog")?;
            if tracks.is_some() || tempo.is_some() {
                if song.format() == SongFormat::PureData {
                    return Err("Pd CLI playback does not support --tracks or --tempo".into());
                }
                return Ok(false);
            }
            assigned.push(AssignedSong::new(song.filename, song.source_bytes())?);
        }
        Some(Commands::PlayAll) => {
            for song in songs {
                assigned.push(AssignedSong::new(song.filename, song.source_bytes())?);
            }
        }
        Some(Commands::PlayRandom) => {
            use rand::RngExt;
            let song = &songs[rand::rng().random_range(0..songs.len())];
            assigned.push(AssignedSong::new(song.filename, song.source_bytes())?);
        }
        _ => return Ok(false),
    }
    let start = Instant::now();
    let mut player = crate::audio::Player::default();
    player.change_volume(cli.volume as i16 - player.volume as i16);
    if cli.muted {
        player.mute();
    }
    loop {
        for song in &assigned {
            loop {
                println!(
                    "Playing {} through {}",
                    song.filename,
                    if song.format()? == SongFormat::PureData {
                        "Pure Data"
                    } else {
                        "PCM MIDI"
                    }
                );
                player.assign(song.clone())?;
                let mut report = Instant::now() - Duration::from_secs(1);
                while !crate::should_shutdown() {
                    std::thread::sleep(Duration::from_millis(25));
                    player.poll();
                    if player.status.starts_with("Audio:") {
                        player.pause();
                        return Err(player.status.clone().into());
                    }
                    if cli.meters && report.elapsed() >= Duration::from_millis(250) {
                        let levels = player.meters();
                        println!(
                            "EMIDI_AUDIO {}",
                            serde_json::json!({"filename":song.filename,"playing":player.playing,"position":player.position_seconds(),"volume":player.volume,"muted":player.muted,"rms":levels.rms,"peak":levels.peak,"status":player.status})
                        );
                        report = Instant::now();
                    }
                    if cli
                        .duration
                        .is_some_and(|limit| start.elapsed().as_secs_f64() >= limit)
                    {
                        player.pause();
                        println!("Playback stopped at requested duration");
                        return Ok(true);
                    }
                    if !player.playing {
                        break;
                    }
                }
                player.pause();
                if crate::should_shutdown() {
                    return Ok(true);
                }
                if !cli.loop_individual_songs {
                    break;
                }
            }
            std::thread::sleep(Duration::from_secs(cli.delay_between_songs as u64));
        }
        if !cli.loop_playlist {
            break;
        }
    }
    Ok(true)
}

pub fn print_help() {
    let _cli = Cli::parse_from(["e_midi", "--help"]);
}

// Helper function to validate song index
pub fn validate_song_index(player: &MidiPlayer, index: usize) -> Result<(), String> {
    if index >= player.get_songs().len() {
        Err(format!(
            "Invalid song index {}. Available songs: 0-{}",
            index,
            player.get_songs().len() - 1
        ))
    } else {
        Ok(())
    }
}

// Helper function to format song list for CLI output
pub fn format_song_list(player: &MidiPlayer) -> String {
    let mut output = String::new();
    output.push_str("Available Songs:\n");
    for (i, song) in player.get_songs().iter().enumerate() {
        output.push_str(&format!(
            "{}: {} ({} tracks, default tempo: {} BPM)\n",
            i,
            song.name,
            song.tracks.len(),
            song.default_tempo
        ));
    }
    output
}
