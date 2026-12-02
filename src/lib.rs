pub mod agent;
pub mod config;
pub mod permissions;

mod conversation;
mod skills;

pub use conversation::take_terminal_exit_request;

use nsh_core::prelude::*;

pub const APP_ID: &str = "dev.yoke.agent";

#[native_module("yoke/native")]
fn native(registry: &mut Registry) {
    registry.class::<conversation::Conversation>();
}
