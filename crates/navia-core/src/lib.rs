//! Navia's shared core, everything beneath the interface.
//!
//! The GPUI and SwiftUI apps stay thin by using only this crate's plain types.

pub mod accounts;
pub mod album_heat;
pub mod apple_music;
pub mod artist_radio;
pub mod artwork;
pub mod audio;
pub mod audio_quality;
pub mod autoplay;
pub mod capabilities;
pub mod client;
pub mod connect;
pub mod covers;
pub mod dates;
pub mod deezer;
pub mod display;
pub mod downloads;
pub mod engine;
pub mod global_keys;
pub mod internet_radio;
pub mod error;
pub mod external;
pub mod lanyard;
pub mod library;
pub mod listen_along;
pub mod listenbrainz;
pub mod listen_channel;
pub mod lyrics;
mod pacer;
mod private_file;
pub mod quality;
pub mod play_queue;
pub mod playlist_import;
pub mod queue_order;
pub mod queue_sync;
pub mod recommend;
pub mod reporting;
pub mod session;
pub mod settings_transfer;
pub mod shares;
pub mod similar_artists;
pub mod smart_editor;
pub mod smart_rules;
pub mod smart_shuffle;
pub mod album_filters;
pub mod artist_filters;
pub mod song_filters;
pub mod songcache;
pub mod spotify_connect;
pub mod stations;
pub mod upcoming;
pub mod updates;

pub use error::{Error, Result};
