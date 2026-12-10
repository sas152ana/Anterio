pub mod address;
pub mod auth_store;
pub mod client;
pub mod crypto;
pub mod eos_credentials;
pub mod eos_ffi;
pub mod eos_service;
pub mod headless;
pub mod protocol;
pub mod server;
pub mod transport;

pub use auth_store::{PlayerAuthHistory, ServerPlayersDatabase, PLAYER_AUTH_HISTORY_PATH};
pub use client::{ConnectTarget, MultiplayerSession, NetClientEvent, RemotePlayerInterpolator};
pub use crypto::canonical_net_tex_key;
pub use eos_service::{format_room_code_display, EosHostOptions};
pub use protocol::{
    AuthFailureReason, ClientMsg, NetAppearance, NetEntity, PlayerRole, RemotePlayerInfo,
    RemotePlayerState, SceneToolCommand, ServerMsg, WorldSnapshotData, DEFAULT_MAX_PLAYERS,
    DEFAULT_SERVER_PORT,
};
pub use headless::run_headless_cli;
pub use server::{ServerHostConfig, ServerHostHandle};

#[cfg(target_os = "windows")]
mod win_timer {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(u_period: u32) -> u32;
        fn timeEndPeriod(u_period: u32) -> u32;
    }

    pub struct HighResTimerGuard;

    impl HighResTimerGuard {
        pub fn new() -> Self {
            unsafe {
                let _ = timeBeginPeriod(1);
            }
            Self
        }
    }

    impl Drop for HighResTimerGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = timeEndPeriod(1);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win_timer {
    pub struct HighResTimerGuard;

    impl HighResTimerGuard {
        pub fn new() -> Self {
            Self
        }
    }
}

pub use win_timer::HighResTimerGuard;