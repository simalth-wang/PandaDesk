//! PandaDesk 服务端：真实 X11 会话 + 场景/瓦片协议 + WebSocket 网关。

mod auth;
mod config;
mod browser;
mod display;
mod downloads;
mod env;
mod persist;
mod serve;
mod session;
mod setup_api;
pub mod setup_cli;
mod store;


pub use serve::serve;
pub use config::{config, Config};
pub use auth::hash_password;
pub use setup_cli::{InitOptions, doctor, init};
pub use setup_api::generate_selfsigned;
