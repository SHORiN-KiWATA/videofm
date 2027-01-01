//! 后台：决定放什么，保存收藏和设置。

mod engine;
mod fm;
mod store;

pub use engine::{Backend, Engine, Handle};
pub use store::Store;
