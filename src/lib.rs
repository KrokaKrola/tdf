use std::num::NonZeroUsize;

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(PartialEq)]
pub enum PrerenderLimit {
	All,
	Limited(NonZeroUsize)
}

pub mod converter;
pub mod input;
pub mod kitty;
pub mod outline;
pub mod renderer;
pub mod skip;
pub mod state;
pub mod tui;
pub mod view;
