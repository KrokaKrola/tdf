use std::{collections::VecDeque, future::poll_fn, io, pin::Pin, task::Poll, time::Duration};

use crossterm::event::{Event, EventStream, KeyModifiers};
use futures_util::{Stream as _, StreamExt as _};
use kittage::AsyncInputReader;

/// Terminal responses and user input arrive through the same stream. This tells them apart, so that
/// nothing the user does while we're waiting for a response gets lost.
#[derive(Default)]
pub struct InputStream {
	events: EventStream,
	arrived_while_waiting: VecDeque<Event>
}

impl InputStream {
	pub async fn next(&mut self) -> Option<io::Result<Event>> {
		match self.arrived_while_waiting.pop_front() {
			Some(ev) => Some(Ok(ev)),
			None => self.events.next().await
		}
	}

	/// Get an event only if there already is one.
	pub async fn next_if_ready(&mut self) -> Option<io::Result<Event>> {
		if let Some(ev) = self.arrived_while_waiting.pop_front() {
			return Some(Ok(ev));
		}
		// Not `now_or_never`: `EventStream` remembers the waker of the first pending poll, so
		// polling with a no-op waker would make us miss the next event.
		poll_fn(|cx| {
			Poll::Ready(match Pin::new(&mut self.events).poll_next(cx) {
				Poll::Ready(ev) => ev,
				Poll::Pending => None
			})
		})
		.await
	}
}

#[derive(Debug)]
pub enum ResponseErr {
	Timeout,
	Io(io::Error)
}

impl std::fmt::Display for ResponseErr {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Timeout => write!(f, "the terminal didn't respond in time"),
			Self::Io(e) => write!(f, "{e}")
		}
	}
}

impl std::error::Error for ResponseErr {}

impl AsyncInputReader for &mut InputStream {
	type Error = ResponseErr;

	// Responses look like `\x1b_G<...>\x1b\\`, which crossterm parses as alt+_, G, <...>, alt+\
	async fn read_esc_delimited_str_with_timeout(
		&mut self,
		buf: &mut String,
		timeout: Duration
	) -> Result<(), Self::Error> {
		tokio::time::timeout(timeout, async {
			let mut in_response = false;
			while let Some(ev) = self.events.next().await {
				let ev = ev.map_err(ResponseErr::Io)?;
				let typed = ev.as_key_event().and_then(|key| {
					let alt = key.modifiers.contains(KeyModifiers::ALT);
					key.code.as_char().map(|c| (c, alt))
				});

				match typed {
					Some((_, true)) if in_response => return Ok(()),
					Some((c, false)) if in_response => buf.push(c),
					Some(('_', true)) => {
						in_response = true;
						buf.push('_');
					}
					_ => self.arrived_while_waiting.push_back(ev)
				}
			}
			Ok(())
		})
		.await
		.unwrap_or(Err(ResponseErr::Timeout))
	}
}
