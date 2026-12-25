//! Pure geometry of what part of the document is on screen. Everything vertical is measured in
//! terminal rows and everything horizontal in terminal columns, so images always land on cell
//! boundaries and never need to be resampled by the terminal.

use ratatui::layout::Rect;
use ratatui_image::FontSize;

pub const GAP_ROWS: u32 = 1;

const ZOOM_STEP: f32 = 1.1;
const MIN_WIDTH_FACTOR: f32 = 0.2;
const MAX_WIDTH_FACTOR: f32 = 5.0;

/// Size of a terminal cell in pixels
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
	pub width: u16,
	pub height: u16
}

impl From<FontSize> for Cell {
	fn from(FontSize { width, height }: FontSize) -> Self {
		Self { width, height }
	}
}

/// The part of the terminal available to show pages in
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Screen {
	pub cols: u16,
	pub rows: u16,
	pub cell: Cell
}

impl Screen {
	#[must_use]
	pub fn new(area: Rect, cell: Cell) -> Self {
		Self {
			cols: area.width.max(1),
			rows: area.height.max(1),
			cell
		}
	}

	fn px(self) -> (f32, f32) {
		(
			f32::from(self.cols) * f32::from(self.cell.width),
			f32::from(self.rows) * f32::from(self.cell.height)
		)
	}
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PageSize {
	pub w: f32,
	pub h: f32
}

impl PageSize {
	#[must_use]
	pub fn rotated(self) -> Self {
		Self {
			w: self.h,
			h: self.w
		}
	}
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Zoom {
	FitPage,
	/// 1.0 means the page is exactly as wide as the screen
	Width(f32)
}

impl Zoom {
	/// How much to scale `page` by to get its size in pixels
	#[must_use]
	pub fn scale(self, page: PageSize, screen: Screen) -> f32 {
		let (screen_w, screen_h) = screen.px();
		let fit_width = screen_w / page.w;
		match self {
			Self::FitPage => fit_width.min(screen_h / page.h),
			Self::Width(factor) => fit_width * factor
		}
	}
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
	Paged,
	Continuous
}

/// Screen-size-independent place in a document, so that it survives zooms, resizes and restarts
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
	pub page: usize,
	/// How far down the page the top of the screen is, as a fraction of the page's height
	pub y: f32,
	/// Same, but for the left side of the screen and the page's width
	pub x: f32
}

/// The visible part of one page
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Slice {
	pub page: usize,
	pub page_cols: u32,
	pub page_rows: u32,
	pub from_col: u32,
	pub from_row: u32,
	pub cols: u16,
	pub rows: u16,
	pub screen_x: u16,
	pub screen_y: u16
}

struct Anchor {
	page: usize,
	x_center: f32,
	/// `None` if we were at the very start of the page, which is where we then want to stay
	y_center: Option<f32>
}

pub struct Viewport {
	page: usize,
	row: u32,
	pan: u32,
	mode: Mode,
	zoom: Zoom,
	last_width_factor: f32,
	horizontal_lock: bool,
	quarter_turns: u8,
	screen: Screen,
	pages: Vec<PageSize>
}

impl Viewport {
	#[must_use]
	pub fn new(screen: Screen, mode: Mode, zoom: Zoom) -> Self {
		Self {
			page: 0,
			row: 0,
			pan: 0,
			mode,
			zoom,
			last_width_factor: if let Zoom::Width(factor) = zoom {
				factor
			} else {
				1.0
			},
			horizontal_lock: false,
			quarter_turns: 0,
			screen,
			pages: Vec::new()
		}
	}

	#[must_use]
	pub fn page(&self) -> usize {
		self.page
	}

	#[must_use]
	pub fn mode(&self) -> Mode {
		self.mode
	}

	#[must_use]
	pub fn zoom(&self) -> Zoom {
		self.zoom
	}

	#[must_use]
	pub fn screen(&self) -> Screen {
		self.screen
	}

	#[must_use]
	pub fn horizontal_lock(&self) -> bool {
		self.horizontal_lock
	}

	pub fn set_horizontal_lock(&mut self, locked: bool) {
		self.horizontal_lock = locked;
	}

	/// Position within the page; changes exactly when what's on screen changes by scrolling
	#[must_use]
	pub fn offset(&self) -> (usize, u32, u32) {
		(self.page, self.row, self.pan)
	}

	pub fn set_pages(&mut self, pages: Vec<PageSize>) {
		self.pages = pages;
		self.clamp();
	}

	#[must_use]
	pub fn page_px(&self, page: usize) -> (f32, f32) {
		let Some(&size) = self.pages.get(page) else {
			return self.screen.px();
		};
		let size = if self.quarter_turns % 2 == 1 {
			size.rotated()
		} else {
			size
		};
		let scale = self.zoom.scale(size, self.screen);
		(size.w * scale, size.h * scale)
	}

	fn page_cells(&self, page: usize) -> (u32, u32) {
		// Without the tolerance, a page that's as wide as the screen could be rounded up to being
		// one column wider than it
		const TOLERANCE: f32 = 0.01;
		let (w, h) = self.page_px(page);
		let cells = |px: f32, cell: u16| ((px / f32::from(cell) - TOLERANCE).ceil() as u32).max(1);
		(
			cells(w, self.screen.cell.width),
			cells(h, self.screen.cell.height)
		)
	}

	fn cols(&self, page: usize) -> u32 {
		self.page_cells(page).0
	}

	fn rows(&self, page: usize) -> u32 {
		self.page_cells(page).1
	}

	fn last_page(&self) -> usize {
		self.pages.len().saturating_sub(1)
	}

	fn max_row_in_page(&self) -> u32 {
		self.rows(self.page)
			.saturating_sub(u32::from(self.screen.rows))
	}

	fn max_pan(&self) -> u32 {
		self.cols(self.page)
			.saturating_sub(u32::from(self.screen.cols))
	}

	#[must_use]
	pub fn can_pan(&self) -> bool {
		!self.horizontal_lock && self.max_pan() > 0
	}

	/// The furthest one can scroll. We allow the last page to be scrolled to the top of the screen
	/// even if it's short, so that every page can be jumped to.
	fn document_end(&self) -> (usize, u32) {
		let last = self.last_page();
		(
			last,
			self.rows(last).saturating_sub(self.screen.rows.into())
		)
	}

	fn clamp(&mut self) {
		if self.page > self.last_page() {
			self.page = self.last_page();
			self.row = 0;
		}
		match self.mode {
			Mode::Paged => self.row = self.row.min(self.max_row_in_page()),
			Mode::Continuous =>
				(self.page, self.row) = (self.page, self.row).min(self.document_end()),
		}
		self.pan = self.pan.min(self.max_pan());
	}

	fn move_continuously(&mut self, rows: i64) {
		if rows >= 0 {
			let mut row = u64::from(self.row) + rows.unsigned_abs();
			while self.page < self.last_page() {
				let span = u64::from(self.rows(self.page) + GAP_ROWS);
				if row < span {
					break;
				}
				row -= span;
				self.page += 1;
			}
			self.row = u32::try_from(row).unwrap_or(u32::MAX);
		} else {
			let mut left = rows.unsigned_abs();
			while left > u64::from(self.row) && self.page > 0 {
				left -= u64::from(self.row);
				self.page -= 1;
				self.row = self.rows(self.page) + GAP_ROWS;
			}
			self.row = self
				.row
				.saturating_sub(u32::try_from(left).unwrap_or(u32::MAX));
		}
	}

	/// Scroll, going over to the neighboring page when reaching the edge of the current one
	pub fn scroll(&mut self, rows: i64) {
		match self.mode {
			Mode::Continuous => self.move_continuously(rows),
			Mode::Paged if rows > 0 && self.row >= self.max_row_in_page() =>
				if self.page < self.last_page() {
					self.go_to_page(self.page + 1);
				},
			Mode::Paged if rows < 0 && self.row == 0 =>
				if self.page > 0 {
					self.page -= 1;
					self.row = self.max_row_in_page();
				},
			Mode::Paged => self.scroll_inside_page(rows)
		}
		self.clamp();
	}

	fn scroll_inside_page(&mut self, rows: i64) {
		let rows = i32::try_from(rows).unwrap_or(if rows < 0 { i32::MIN } else { i32::MAX });
		self.row = self.row.saturating_add_signed(rows);
	}

	/// Like [`Self::scroll`], but never flips pages in paged mode, since a trackpad's inertia would
	/// make one fly through half of the document
	pub fn scroll_with_wheel(&mut self, rows: i64) {
		match self.mode {
			Mode::Continuous => self.scroll(rows),
			Mode::Paged => {
				self.scroll_inside_page(rows);
				self.clamp();
			}
		}
	}

	pub fn pan(&mut self, cols: i32) {
		if self.can_pan() {
			self.pan = self.pan.saturating_add_signed(cols).min(self.max_pan());
		}
	}

	pub fn pan_to_left_edge(&mut self) {
		self.pan(i32::MIN);
	}

	pub fn pan_to_right_edge(&mut self) {
		self.pan(i32::MAX);
	}

	/// Always goes to the very start of the page
	pub fn go_to_page(&mut self, page: usize) {
		self.page = page.min(self.last_page());
		self.row = 0;
		self.clamp();
	}

	/// Start of the page in paged mode, start of the document otherwise
	pub fn go_to_start(&mut self) {
		self.go_to_page(match self.mode {
			Mode::Paged => self.page,
			Mode::Continuous => 0
		});
	}

	/// End of the page in paged mode, end of the document otherwise
	pub fn go_to_end(&mut self) {
		match self.mode {
			Mode::Paged => self.row = self.max_row_in_page(),
			Mode::Continuous => (self.page, self.row) = self.document_end()
		}
	}

	#[must_use]
	pub fn place(&self) -> Place {
		let (cols, rows) = self.page_cells(self.page);
		Place {
			page: self.page,
			y: self.row as f32 / rows as f32,
			x: self.pan as f32 / cols as f32
		}
	}

	pub fn go_to_place(&mut self, place: Place) {
		self.page = place.page.min(self.last_page());
		let (cols, rows) = self.page_cells(self.page);
		self.row = (place.y * rows as f32).round() as u32;
		self.pan = (place.x * cols as f32).round() as u32;
		self.clamp();
	}

	fn heading_row(&self, page: usize, y: f32) -> u32 {
		// If the page is rotated, headings are no longer above their text
		if self.quarter_turns == 0 {
			(y * self.rows(page) as f32) as u32
		} else {
			0
		}
	}

	/// Shows the heading which is at `y`, a fraction of the page's height, at the top of the screen
	pub fn go_to_heading(&mut self, page: usize, y: f32) {
		const MARGIN_ROWS: u32 = 1;
		self.page = page.min(self.last_page());
		self.row = self.heading_row(self.page, y).saturating_sub(MARGIN_ROWS);
		self.clamp();
	}

	#[must_use]
	pub fn has_reached_heading(&self, page: usize, y: f32) -> bool {
		const NEAR_TOP_ROWS: u32 = 3;
		(page, self.heading_row(page, y)) <= (self.page, self.row + NEAR_TOP_ROWS)
	}

	pub fn set_mode(&mut self, mode: Mode) {
		self.mode = mode;
		self.clamp();
	}

	pub fn set_zoom(&mut self, zoom: Zoom) {
		let zoom = match zoom {
			Zoom::FitPage => zoom,
			Zoom::Width(factor) => {
				let factor = factor.clamp(MIN_WIDTH_FACTOR, MAX_WIDTH_FACTOR);
				self.last_width_factor = factor;
				Zoom::Width(factor)
			}
		};
		self.keeping_center(|view| view.zoom = zoom);
	}

	pub fn toggle_fit_page(&mut self) {
		self.set_zoom(match self.zoom {
			Zoom::FitPage => Zoom::Width(self.last_width_factor),
			Zoom::Width(_) => Zoom::FitPage
		});
	}

	/// Current zoom relative to the width of the screen
	#[must_use]
	pub fn width_factor(&self) -> f32 {
		match self.zoom {
			Zoom::Width(factor) => factor,
			Zoom::FitPage => self.page_px(self.page).0 / self.screen.px().0
		}
	}

	pub fn zoom_by_steps(&mut self, steps: i32) {
		let old = self.width_factor();
		let new = old * ZOOM_STEP.powi(steps);
		let passes_full_width = (old < 0.99 && new > 1.0) || (old > 1.01 && new < 1.0);
		self.set_zoom(Zoom::Width(
			if passes_full_width || (new - 1.0).abs() < 0.01 {
				1.0
			} else {
				new
			}
		));
	}

	pub fn set_screen(&mut self, screen: Screen) {
		if screen != self.screen {
			self.keeping_center(|view| view.screen = screen);
		}
	}

	pub fn rotate(&mut self) {
		self.keeping_center(|view| view.quarter_turns = (view.quarter_turns + 1) % 4);
	}

	fn keeping_center(&mut self, change: impl FnOnce(&mut Self)) {
		let anchor = self.anchor();
		change(self);
		self.center_on(&anchor);
	}

	fn anchor(&self) -> Anchor {
		let cols = self.cols(self.page);
		let visible_cols = cols.min(self.screen.cols.into());
		let x_center = (self.pan as f32 + visible_cols as f32 / 2.0) / cols as f32;

		if self.row == 0 {
			return Anchor {
				page: self.page,
				x_center,
				y_center: None
			};
		}

		let mut page = self.page;
		let mut row = self.row + u32::from(self.screen.rows / 2);
		if self.mode == Mode::Continuous {
			while page < self.last_page() && row >= self.rows(page) + GAP_ROWS {
				row -= self.rows(page) + GAP_ROWS;
				page += 1;
			}
		}
		Anchor {
			page,
			x_center,
			y_center: Some((row as f32 / self.rows(page) as f32).min(1.0))
		}
	}

	fn center_on(&mut self, anchor: &Anchor) {
		self.page = anchor.page;
		self.row = 0;

		if let Some(y_center) = anchor.y_center {
			let half_screen = u32::from(self.screen.rows / 2);
			let center = (y_center * self.rows(self.page) as f32).round() as u32;
			match self.mode {
				Mode::Paged => self.row = center.saturating_sub(half_screen),
				Mode::Continuous => self.move_continuously(i64::from(center) - i64::from(half_screen))
			}
		}

		let cols = self.cols(self.page) as f32;
		self.pan = anchor
			.x_center
			.mul_add(cols, f32::from(self.screen.cols) / -2.0)
			.round()
			.max(0.0) as u32;
		self.clamp();
	}

	#[must_use]
	pub fn visible(&self) -> Vec<Slice> {
		if self.pages.is_empty() {
			return Vec::new();
		}

		let screen_rows = u32::from(self.screen.rows);
		let screen_cols = u32::from(self.screen.cols);

		let mut slices = Vec::new();
		let mut page = self.page;
		let mut from_row = self.row;
		let mut screen_y = match self.mode {
			Mode::Paged => screen_rows.saturating_sub(self.rows(page)) / 2,
			Mode::Continuous => 0
		};

		while page < self.pages.len() && screen_y < screen_rows {
			let (page_cols, page_rows) = self.page_cells(page);
			let rows = page_rows
				.saturating_sub(from_row)
				.min(screen_rows - screen_y);
			let cols = page_cols.min(screen_cols);

			if rows > 0 {
				slices.push(Slice {
					page,
					page_cols,
					page_rows,
					from_col: self.pan.min(page_cols - cols),
					from_row,
					cols: cols as u16,
					rows: rows as u16,
					screen_x: ((screen_cols - cols) / 2) as u16,
					screen_y: screen_y as u16
				});
			}

			if self.mode == Mode::Paged {
				break;
			}

			screen_y += (page_rows + GAP_ROWS).saturating_sub(from_row);
			from_row = 0;
			page += 1;
		}

		slices
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const SCREEN: Screen = Screen {
		cols: 100,
		rows: 40,
		cell: Cell {
			width: 10,
			height: 20
		}
	};

	// at full width, each page is 100 columns by 100 rows
	fn view(mode: Mode, n_pages: usize) -> Viewport {
		let mut view = Viewport::new(SCREEN, mode, Zoom::Width(1.0));
		view.set_pages(vec![PageSize { w: 500.0, h: 1000.0 }; n_pages]);
		view
	}

	#[test]
	fn continuous_scroll_crosses_pages_both_ways() {
		let mut v = view(Mode::Continuous, 5);
		v.scroll(250);
		assert_eq!(v.offset(), (2, 48, 0));
		v.scroll(-150);
		assert_eq!(v.offset(), (0, 100, 0));
		v.scroll(-1000);
		assert_eq!(v.offset(), (0, 0, 0));
	}

	#[test]
	fn scrolling_row_by_row_equals_one_big_scroll() {
		let mut by_row = view(Mode::Continuous, 5);
		for n in 1..=460 {
			by_row.scroll(1);
			let mut at_once = view(Mode::Continuous, 5);
			at_once.scroll(n);
			assert_eq!(by_row.offset(), at_once.offset(), "after {n} rows");
		}
		for _ in 0..460 {
			by_row.scroll(-1);
		}
		assert_eq!(by_row.offset(), (0, 0, 0));
	}

	#[test]
	fn continuous_scroll_stops_at_document_end() {
		let mut v = view(Mode::Continuous, 3);
		v.scroll(100_000);
		assert_eq!(v.offset(), (2, 60, 0));
		v.go_to_start();
		v.go_to_end();
		assert_eq!(v.offset(), (2, 60, 0));
	}

	#[test]
	fn page_jumps_always_land_on_page_start() {
		for mode in [Mode::Paged, Mode::Continuous] {
			let mut v = view(mode, 5);
			v.scroll(30);
			v.go_to_page(v.page() + 1);
			assert_eq!(v.offset(), (1, 0, 0));
			v.scroll(30);
			v.go_to_page(v.page() - 1);
			assert_eq!(v.offset(), (0, 0, 0));
		}
	}

	#[test]
	fn short_last_page_can_be_jumped_to() {
		let mut v = view(Mode::Continuous, 3);
		v.set_zoom(Zoom::Width(0.2));
		v.go_to_page(2);
		assert_eq!(v.offset(), (2, 0, 0));
	}

	#[test]
	fn paged_scroll_flips_at_the_edges_only() {
		let mut v = view(Mode::Paged, 3);
		v.scroll(500);
		assert_eq!(v.offset(), (0, 60, 0));
		v.scroll(3);
		assert_eq!(v.offset(), (1, 0, 0));
		v.scroll(-3);
		assert_eq!(v.offset(), (0, 60, 0));
	}

	#[test]
	fn wheel_never_flips_in_paged_mode() {
		let mut v = view(Mode::Paged, 3);
		v.scroll_with_wheel(500);
		v.scroll_with_wheel(500);
		assert_eq!(v.offset(), (0, 60, 0));
	}

	#[test]
	fn horizontal_lock_freezes_pan_but_not_scroll() {
		let mut v = view(Mode::Continuous, 3);
		v.set_zoom(Zoom::Width(2.0));
		v.pan_to_left_edge();
		v.pan(30);
		v.set_horizontal_lock(true);
		v.pan(5);
		v.pan_to_right_edge();
		v.scroll(10);
		assert_eq!(v.offset(), (0, 10, 30));
	}

	#[test]
	fn zooming_there_and_back_keeps_the_place() {
		for mode in [Mode::Paged, Mode::Continuous] {
			let mut v = view(mode, 5);
			v.go_to_page(1);
			v.scroll(40);
			let (page, row, pan) = v.offset();
			v.zoom_by_steps(4);
			v.zoom_by_steps(-4);
			let (new_page, new_row, new_pan) = v.offset();
			assert_eq!((page, pan), (new_page, new_pan));
			assert!(row.abs_diff(new_row) <= 1, "{row} vs {new_row}");
		}
	}

	#[test]
	fn zooming_at_page_start_stays_there() {
		let mut v = view(Mode::Continuous, 5);
		v.go_to_page(3);
		v.zoom_by_steps(5);
		assert_eq!((v.offset().0, v.offset().1), (3, 0));
	}

	#[test]
	fn zoom_snaps_to_full_width() {
		let mut v = view(Mode::Continuous, 1);
		v.set_zoom(Zoom::Width(0.95));
		v.zoom_by_steps(1);
		assert_eq!(v.zoom(), Zoom::Width(1.0));
	}

	#[test]
	fn place_survives_different_screen() {
		let mut v = view(Mode::Continuous, 5);
		v.go_to_page(2);
		v.scroll(50);
		let place = v.place();

		let mut other = view(Mode::Continuous, 5);
		other.set_screen(Screen {
			cols: 200,
			..SCREEN
		});
		other.go_to_place(place);
		assert_eq!(other.offset(), (2, 100, 0));
	}

	#[test]
	fn heading_is_reached_right_after_jumping_to_it() {
		let mut v = view(Mode::Continuous, 5);
		v.go_to_heading(2, 0.5);
		assert_eq!(v.offset(), (2, 49, 0));
		assert!(v.has_reached_heading(2, 0.5));
		assert!(!v.has_reached_heading(2, 0.6));
		assert!(v.has_reached_heading(1, 0.9));
	}

	#[test]
	fn slices_tile_the_screen() {
		let mut v = view(Mode::Continuous, 5);
		v.scroll(80);
		let slices = v.visible();
		assert_eq!(slices.len(), 2);
		assert_eq!(
			(slices[0].from_row, slices[0].rows, slices[0].screen_y),
			(80, 20, 0)
		);
		assert_eq!(
			(slices[1].from_row, slices[1].rows, slices[1].screen_y),
			(0, 19, 21)
		);
	}

	#[test]
	fn fewer_pages_after_reload_is_fine() {
		let mut v = view(Mode::Continuous, 5);
		v.go_to_end();
		v.set_pages(vec![PageSize { w: 500.0, h: 1000.0 }; 2]);
		assert_eq!(v.offset(), (1, 0, 0));
	}
}
