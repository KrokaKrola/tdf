//! The document's table of contents, and the menu for jumping around with it

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use flume::Sender;
use mupdf::{DestinationKind, Document, Outline};
use ratatui::{
	Frame,
	layout::{Alignment, Constraint, Flex, Layout, Rect},
	style::{Color, Style},
	symbols::border,
	text::Line,
	widgets::{Block, Borders, Clear, Paragraph}
};

use crate::renderer::{RenderError, RenderInfo};

pub const LOADER_THREAD: &str = "outline-loader";

const MAX_MENU_WIDTH: u16 = 100;
const HALF_PAGE: usize = 10;

#[derive(Clone, PartialEq, Debug)]
pub struct Heading {
	pub title: String,
	pub depth: u16,
	pub page: usize,
	/// Distance from the top of the page, as a fraction of its height
	pub y: f32
}

/// The mupdf bindings panic when a heading leads to a broken destination, so we read the outline
/// from a separate thread to not take the whole viewer down with it.
pub fn load_in_background(path: &Path, sender: Sender<Result<RenderInfo, RenderError>>) {
	let path = path.to_owned();
	std::thread::spawn(move || {
		let loader = std::thread::Builder::new()
			.name(LOADER_THREAD.into())
			.spawn(move || load(&path));
		let headings = match loader.map(std::thread::JoinHandle::join) {
			Ok(Ok(Ok(headings))) => Ok(RenderInfo::Outline(headings)),
			Ok(Ok(Err(e))) => Err(RenderError::Outline(e.to_string())),
			Ok(Err(_panic)) => Err(RenderError::Outline("it's malformed".into())),
			Err(e) => Err(RenderError::Outline(e.to_string()))
		};
		// If this fails, the viewer was closed in the meantime
		_ = sender.send(headings);
	});
}

fn load(path: &Path) -> Result<Vec<Heading>, mupdf::error::Error> {
	#[cfg(windows)]
	let path = &*path.to_string_lossy();

	let doc = Document::open(path)?;
	let mut headings = Vec::new();
	flatten(&doc, &doc.outlines()?, 0, &mut headings);
	Ok(headings)
}

fn flatten(doc: &Document, outlines: &[Outline], depth: u16, headings: &mut Vec<Heading>) {
	for outline in outlines {
		let index = headings.len();
		flatten(doc, &outline.down, depth + 1, headings);

		let position = match outline.dest {
			Some(dest) => {
				let page = dest.loc.page_number as usize;
				Some((page, heading_y(doc, page, dest.kind)))
			}
			// Some headings only group others together, so they start where their first child does
			None => headings.get(index).map(|child| (child.page, child.y))
		};
		if let Some((page, y)) = position {
			let title = outline.title.replace(char::is_control, " ");
			headings.insert(index, Heading {
				title: title.trim().to_owned(),
				depth,
				page,
				y
			});
		}
	}
}

fn heading_y(doc: &Document, page: usize, kind: DestinationKind) -> f32 {
	let top = match kind {
		DestinationKind::XYZ { top, .. } => top,
		DestinationKind::FitH { top } | DestinationKind::FitBH { top } => Some(top),
		_ => None
	};
	top.and_then(|top| {
		let bounds = doc.load_page(page as i32).ok()?.bounds().ok()?;
		Some((top - bounds.y0) / (bounds.y1 - bounds.y0))
	})
	.filter(|y| (0.0..=1.0).contains(y))
	.unwrap_or(0.0)
}

pub enum MenuAction {
	Stay,
	Close,
	GoTo { page: usize, y: f32 }
}

pub struct OutlineMenu {
	headings: Vec<Heading>,
	/// Indices of `headings` which match the filter
	shown: Vec<usize>,
	/// Index in `shown`
	selected: usize,
	filter: String,
	typing_filter: bool
}

impl OutlineMenu {
	#[must_use]
	pub fn new(headings: Vec<Heading>, current: usize) -> Self {
		Self {
			shown: (0..headings.len()).collect(),
			selected: current,
			headings,
			filter: String::new(),
			typing_filter: false
		}
	}

	// Letters can't be merged with the arrows since they mustn't work while typing the filter
	#[expect(clippy::match_same_arms)]
	pub fn handle_key(&mut self, key: KeyEvent) -> MenuAction {
		if key.code == KeyCode::Enter {
			return self.selected_heading().map_or(MenuAction::Stay, |h| {
				MenuAction::GoTo { page: h.page, y: h.y }
			});
		}

		let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
		match key.code {
			KeyCode::Down => self.select_next(1),
			KeyCode::Up => self.select_prev(1),
			KeyCode::PageDown => self.select_next(HALF_PAGE),
			KeyCode::PageUp => self.select_prev(HALF_PAGE),
			KeyCode::Char('d') if ctrl => self.select_next(HALF_PAGE),
			KeyCode::Char('u') if ctrl => self.select_prev(HALF_PAGE),
			KeyCode::Esc if self.typing_filter || !self.filter.is_empty() => {
				self.typing_filter = false;
				self.set_filter(String::new());
			}
			KeyCode::Backspace if self.typing_filter => {
				let mut filter = self.filter.clone();
				filter.pop();
				self.set_filter(filter);
			}
			KeyCode::Char(c) if self.typing_filter => self.set_filter(format!("{}{c}", self.filter)),
			KeyCode::Char('j') => self.select_next(1),
			KeyCode::Char('k') => self.select_prev(1),
			KeyCode::Char('g') => self.selected = 0,
			KeyCode::Char('G') => self.select_next(usize::MAX),
			KeyCode::Char('/') => self.typing_filter = true,
			KeyCode::Esc | KeyCode::Char('q' | 't') => return MenuAction::Close,
			_ => ()
		}
		MenuAction::Stay
	}

	pub fn select_next(&mut self, by: usize) {
		self.selected = self
			.selected
			.saturating_add(by)
			.min(self.shown.len().saturating_sub(1));
	}

	pub fn select_prev(&mut self, by: usize) {
		self.selected = self.selected.saturating_sub(by);
	}

	fn selected_heading(&self) -> Option<&Heading> {
		self.shown.get(self.selected).map(|i| &self.headings[*i])
	}

	fn set_filter(&mut self, filter: String) {
		let selected_heading = self.shown.get(self.selected).copied();
		let needle = filter.to_lowercase();
		self.filter = filter;
		self.shown = (0..self.headings.len())
			.filter(|i| self.headings[*i].title.to_lowercase().contains(&needle))
			.collect();
		self.selected = selected_heading
			.and_then(|heading| self.shown.iter().position(|i| *i == heading))
			.unwrap_or(0);
	}

	pub fn render(&self, frame: &mut Frame<'_>) {
		frame.render_widget(Clear, frame.area());

		let [area] = Layout::horizontal([Constraint::Max(MAX_MENU_WIDTH)])
			.flex(Flex::Center)
			.areas(frame.area());

		let hint = if self.typing_filter || !self.filter.is_empty() {
			format!(" Filter: {} ", self.filter)
		} else {
			" enter: go to, /: filter, esc: close ".into()
		};
		let block = Block::new()
			.title("Contents")
			.title_bottom(hint)
			.borders(Borders::ALL)
			.border_set(border::ROUNDED)
			.border_style(Color::Blue);
		let list = block.inner(area);
		frame.render_widget(block, area);

		let height = usize::from(list.height);
		let first = self
			.selected
			.saturating_sub(height / 2)
			.min(self.shown.len().saturating_sub(height));

		for (y, index) in (list.y..list.bottom()).zip(first..self.shown.len()) {
			let row = Rect {
				y,
				height: 1,
				..list
			};
			let style = if index == self.selected {
				Style::new().fg(Color::Black).bg(Color::Cyan)
			} else {
				Style::new()
			};
			Self::render_row(frame, row, &self.headings[self.shown[index]], style);
		}
	}

	fn render_row(frame: &mut Frame<'_>, row: Rect, heading: &Heading, style: Style) {
		let page = format!(" {} ", heading.page + 1);
		let indent = " ".repeat(1 + 2 * usize::from(heading.depth));
		let [title_area, page_area] =
			Layout::horizontal([Constraint::Fill(1), Constraint::Length(page.len() as u16)])
				.areas(row);
		frame.render_widget(
			Paragraph::new(Line::from(vec![indent.into(), heading.title.as_str().into()]))
				.style(style),
			title_area
		);
		frame.render_widget(
			Paragraph::new(page).alignment(Alignment::Right).style(style),
			page_area
		);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn menu(current: usize) -> OutlineMenu {
		let headings = ["Intro", "Pointers", "Pointer Types", "Arrays"]
			.iter()
			.enumerate()
			.map(|(page, title)| Heading {
				title: (*title).into(),
				depth: 0,
				page,
				y: 0.0
			})
			.collect();
		OutlineMenu::new(headings, current)
	}

	fn press(menu: &mut OutlineMenu, keys: &str) {
		for c in keys.chars() {
			menu.handle_key(KeyCode::Char(c).into());
		}
	}

	fn selected(menu: &OutlineMenu) -> Option<&str> {
		menu.selected_heading().map(|h| h.title.as_str())
	}

	#[test]
	fn selection_stays_in_bounds() {
		let mut m = menu(1);
		press(&mut m, "kkk");
		assert_eq!(selected(&m), Some("Intro"));
		press(&mut m, "Gjjj");
		assert_eq!(selected(&m), Some("Arrays"));
	}

	#[test]
	fn filter_is_case_insensitive_and_keeps_selection() {
		let mut m = menu(2);
		press(&mut m, "/POINT");
		assert_eq!(m.shown, [1, 2]);
		assert_eq!(selected(&m), Some("Pointer Types"));
		m.handle_key(KeyCode::Esc.into());
		assert_eq!(m.shown.len(), 4);
		assert_eq!(selected(&m), Some("Pointer Types"));
		assert!(matches!(
			m.handle_key(KeyCode::Esc.into()),
			MenuAction::Close
		));
	}

	#[test]
	fn enter_without_matches_does_nothing() {
		let mut m = menu(0);
		press(&mut m, "/xyz");
		assert_eq!(selected(&m), None);
		assert!(matches!(
			m.handle_key(KeyCode::Enter.into()),
			MenuAction::Stay
		));
	}
}
