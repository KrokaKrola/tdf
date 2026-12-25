//! Remembers where each document was last left off

use std::{
	fs, io,
	path::{Path, PathBuf}
};

use crate::view::{Mode, Place, Zoom};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SavedView {
	pub place: Place,
	pub mode: Mode,
	pub zoom: Zoom,
	pub horizontal_lock: bool
}

pub struct StateFile(PathBuf);

impl StateFile {
	/// `None` if we can't figure out where to store anything
	#[must_use]
	pub fn for_document(document: &Path) -> Option<Self> {
		let state_dir = std::env::var_os("XDG_STATE_HOME")
			.map(PathBuf::from)
			.filter(|dir| dir.is_absolute())
			.or_else(|| std::env::home_dir().map(|home| home.join(".local/state")))?;
		let hash = fnv1a(document.as_os_str().as_encoded_bytes());
		Some(Self(state_dir.join("tdf").join(format!("{hash:016x}"))))
	}

	#[must_use]
	pub fn load(&self) -> Option<SavedView> {
		parse(&fs::read_to_string(&self.0).ok()?)
	}

	pub fn save(&self, view: &SavedView) -> io::Result<()> {
		if let Some(dir) = self.0.parent() {
			fs::create_dir_all(dir)?;
		}
		// Rename so that dying halfway through a write can't leave us with a broken file
		let tmp = self.0.with_extension(std::process::id().to_string());
		fs::write(&tmp, serialize(view))?;
		fs::rename(&tmp, &self.0)
	}
}

// std's hashers aren't guaranteed to stay the same between rust versions
fn fnv1a(bytes: &[u8]) -> u64 {
	bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
		(hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
	})
}

fn serialize(view: &SavedView) -> String {
	let Place { page, y, x } = view.place;
	let mode = match view.mode {
		Mode::Paged => "paged",
		Mode::Continuous => "continuous"
	};
	let zoom = match view.zoom {
		Zoom::FitPage => "fit-page".to_owned(),
		Zoom::Width(factor) => factor.to_string()
	};
	format!("{page} {y} {x} {mode} {zoom} {}\n", view.horizontal_lock)
}

fn parse(contents: &str) -> Option<SavedView> {
	let fraction = |s: &str| s.parse().ok().filter(|f: &f32| (0.0..=2.0).contains(f));

	let mut fields = contents.split_whitespace();
	Some(SavedView {
		place: Place {
			page: fields.next()?.parse().ok()?,
			y: fraction(fields.next()?)?,
			x: fraction(fields.next()?)?
		},
		mode: match fields.next()? {
			"paged" => Mode::Paged,
			"continuous" => Mode::Continuous,
			_ => return None
		},
		zoom: match fields.next()? {
			"fit-page" => Zoom::FitPage,
			factor => Zoom::Width(
				factor
					.parse()
					.ok()
					.filter(|f: &f32| f.is_finite() && *f > 0.0)?
			)
		},
		horizontal_lock: fields.next()?.parse().ok()?
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn round_trips() {
		for (mode, zoom) in [
			(Mode::Paged, Zoom::FitPage),
			(Mode::Continuous, Zoom::Width(1.331))
		] {
			let view = SavedView {
				place: Place {
					page: 41,
					y: 0.123,
					x: 0.25
				},
				mode,
				zoom,
				horizontal_lock: true
			};
			assert_eq!(parse(&serialize(&view)), Some(view));
		}
	}

	#[test]
	fn garbage_is_ignored() {
		for garbage in ["", "1 2", "1 NaN 0 paged 1 true", "1 0 0 paged inf true"] {
			assert_eq!(parse(garbage), None, "{garbage:?}");
		}
	}
}
